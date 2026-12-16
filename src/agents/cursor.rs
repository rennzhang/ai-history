use super::entries::{RecordVisitor, SearchKind as K, TypedVisitor};
use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};

use regex::Regex;

use super::AgentPlugin;
use super::Message;
use super::common::first_text_part;
use super::common::for_each_jsonl_value_bytes;
use super::common::is_safe_cli_id;
use super::common::mmap_file;
use super::common::tagged_user_body;
use super::common::{visit_text_parts, visit_tool_call};
use super::{MemoryKind, MemorySource};

/// Visit the message of one transcript line; `false` stops the iteration.
fn visit_message_value(val: &serde_json::Value, visit: &mut dyn FnMut(Message) -> bool) -> bool {
    match val.get("role").and_then(|v| v.as_str()) {
        Some("user") => {
            if let Some(raw) = val.get("message").and_then(first_text_part)
                && let Some(text) = cursor_user_body(raw)
            {
                return visit(Message::user(text.to_string()));
            }
        }
        Some("assistant") => {
            if let Some(text) = val.get("message").and_then(first_text_part) {
                return visit(Message::assistant(text.to_string()));
            }
        }
        _ => {}
    }
    true
}

/// Parent chat id of a subagent transcript
/// (`agent-transcripts/<parent id>/subagents/<id>.jsonl`).
fn subagent_parent(path: &Path) -> Option<&str> {
    let dir = path.parent()?;
    if dir.file_name()? != "subagents" {
        return None;
    }
    let parent = dir.parent()?;
    if parent.parent()?.file_name()? != "agent-transcripts" {
        return None;
    }
    parent.file_name()?.to_str()
}

static RE_CURSOR_PROJECTS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r".*/projects/([^/]+)/.*").unwrap());

static DECODE_CACHE: LazyLock<Mutex<HashMap<String, Option<String>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Child names per directory, shared by every decode in this process so that
/// common ancestors (`/`, the home directory, ...) are listed only once.
/// `None` records a directory that could not be listed.
type DirListing = Option<Arc<Vec<OsString>>>;
static LISTING_CACHE: LazyLock<Mutex<HashMap<PathBuf, DirListing>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Decode Cursor's dash-encoded directory name to an actual filesystem path.
/// e.g. "Users-you-src-github-com-org-repo" -> "/Users/you/src/github.com/org/repo"
/// Results are cached per encoded string.
fn decode_cursor_path(encoded: &str) -> Option<String> {
    if let Ok(cache) = DECODE_CACHE.lock()
        && let Some(result) = cache.get(encoded)
    {
        return result.clone();
    }
    let result = decode_cursor_path_inner(Path::new("/"), encoded);
    if let Ok(mut cache) = DECODE_CACHE.lock() {
        cache.insert(encoded.to_string(), result.clone());
    }
    result
}

/// Encode one path component the way Cursor does: every run of characters
/// other than ASCII letters and digits becomes a single `-`, and leading or
/// trailing dashes are dropped (so `.claude` → `claude`, `pce_flutter` →
/// `pce-flutter`, `日本語` → ``).
fn encode_cursor_component(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    out
}

/// Resolve `encoded` against the directories that exist under `root`.
///
/// The encoding is lossy (`/`, `.`, `_` and `-` all become `-`), so the path
/// is rebuilt by walking the filesystem: at each level, a child directory
/// whose encoded name is a dash-bounded prefix of the remaining string is
/// descended into, backtracking on dead ends. The longest match is tried
/// first, so when both `foo-bar` and `foo/bar` exist as complete matches,
/// `foo-bar` wins; the encoding cannot tell them apart.
///
/// When the directory no longer exists (e.g. a removed worktree), the deepest
/// existing ancestor is kept and the undecodable rest is appended as a single
/// component so that the project name stays readable. When not even the first
/// component exists (a tree from another machine), every `-` is read as `/`.
fn decode_cursor_path_inner(root: &Path, encoded: &str) -> Option<String> {
    let encoded = encoded.trim_matches('-');
    if encoded.is_empty() {
        return None;
    }
    let mut best = (0, root.to_path_buf());
    // Names that encode to nothing can hide a large subtree, so they are
    // only entered when the ordinary walk finds nothing.
    for zero_width in [false, true] {
        let mut walk = Walk {
            total: encoded.len(),
            best,
            seen: HashMap::new(),
            budget: MAX_DECODE_VISITS,
            zero_width,
        };
        if let Some(found) = walk.descend(root, encoded, 0) {
            // Resolve symlinks (e.g. `/home/user` → `/data/home/user`) so the
            // result matches the canonicalized cwd filter.
            let found = std::fs::canonicalize(&found).unwrap_or(found);
            return Some(found.to_string_lossy().into_owned());
        }
        best = walk.best;
    }
    let (consumed, dir) = best;
    if consumed == 0 {
        return Some(
            root.join(encoded.replace('-', "/"))
                .to_string_lossy()
                .into_owned(),
        );
    }
    let dir = std::fs::canonicalize(&dir).unwrap_or(dir);
    let rest = encoded[consumed..].trim_start_matches('-');
    Some(dir.join(rest).to_string_lossy().into_owned())
}

/// Guard against runaway recursion through components that consume no input
/// (names without ASCII alphanumerics). Ordinary components always consume
/// input, so their depth is bounded by the slug length.
const MAX_ZERO_WIDTH_DEPTH: usize = 256;
/// Upper bound on directories entered per decode.
const MAX_DECODE_VISITS: usize = 10_000;
/// Tokens probed per level when a directory cannot be listed (640 names).
const MAX_PROBE_TOKENS: usize = 4;

struct Walk {
    total: usize,
    /// Deepest existing directory reached: (bytes of input consumed, path).
    best: (usize, PathBuf),
    /// (directory identity, remaining length) states already explored, with
    /// the fewest zero-width components they were entered through.
    seen: HashMap<(DirId, usize), usize>,
    budget: usize,
    /// Whether names without ASCII alphanumerics may be entered.
    zero_width: bool,
}

#[cfg(unix)]
type DirId = (u64, u64);
#[cfg(not(unix))]
type DirId = PathBuf;

#[cfg(unix)]
fn dir_id(_path: &Path, meta: &std::fs::Metadata) -> Option<DirId> {
    use std::os::unix::fs::MetadataExt;
    Some((meta.dev(), meta.ino()))
}

#[cfg(not(unix))]
fn dir_id(path: &Path, _meta: &std::fs::Metadata) -> Option<DirId> {
    std::fs::canonicalize(path).ok()
}

fn list_dir(dir: &Path) -> DirListing {
    if let Ok(cache) = LISTING_CACHE.lock()
        && let Some(listing) = cache.get(dir)
    {
        return listing.clone();
    }
    let listing = std::fs::read_dir(dir)
        .ok()
        .map(|entries| Arc::new(entries.flatten().map(|e| e.file_name()).collect()));
    if let Ok(mut cache) = LISTING_CACHE.lock() {
        cache.insert(dir.to_path_buf(), listing.clone());
    }
    listing
}

/// Candidate names for a directory that can be searched but not listed
/// (mode `--x`): the next few tokens joined by every combination of the
/// separators Cursor folds into `-`, with and without a leading or trailing
/// separator (which the encoding trims). Only single `.`, `_` or `-`
/// separators are tried; runs such as `__tests__` or other symbols are not.
fn probe_names(rest: &str) -> Vec<OsString> {
    let tokens: Vec<&str> = rest.split('-').take(MAX_PROBE_TOKENS).collect();
    let mut names = Vec::new();
    let mut prefixes = vec![tokens[0].to_string()];
    for (i, token) in tokens.iter().enumerate() {
        if i > 0 {
            prefixes = prefixes
                .iter()
                .flat_map(|p| ["-", "_", "."].map(|sep| format!("{p}{sep}{token}")))
                .collect();
        }
        for name in &prefixes {
            for lead in ["", ".", "_", "-"] {
                for trail in ["", ".", "_", "-"] {
                    names.push(OsString::from(format!("{lead}{name}{trail}")));
                }
            }
        }
    }
    names
}

impl Walk {
    fn descend(&mut self, dir: &Path, rest: &str, zero_width_depth: usize) -> Option<PathBuf> {
        if zero_width_depth >= MAX_ZERO_WIDTH_DEPTH || self.budget == 0 {
            return None;
        }
        self.budget -= 1;
        let names = list_dir(dir).unwrap_or_else(|| Arc::new(probe_names(rest)));
        let mut candidates: Vec<(String, PathBuf, Option<DirId>)> = names
            .iter()
            .filter_map(|name| {
                let enc = encode_cursor_component(&name.to_string_lossy());
                // A name without ASCII alphanumerics (`日本語`, `_`) leaves no
                // trace in the encoding: it consumes nothing.
                let matches = (enc.is_empty() && self.zero_width)
                    || (!enc.is_empty()
                        && rest.starts_with(&enc)
                        && matches!(rest.as_bytes().get(enc.len()), None | Some(b'-')));
                if !matches {
                    return None;
                }
                // `metadata` follows symlinks, so `/home/user` → `/data/home/user`
                // counts. Continue from the resolved path so that chains of
                // symlinks never pile up (and hit the kernel's loop limit).
                let path = dir.join(name);
                let meta = std::fs::metadata(&path).ok().filter(|m| m.is_dir())?;
                let path = std::fs::canonicalize(&path).unwrap_or(path);
                let id = dir_id(&path, &meta);
                Some((enc, path, id))
            })
            .collect();
        // Longest match first (fewest components), zero-width names last;
        // ties broken by path for deterministic output.
        candidates.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then_with(|| a.1.cmp(&b.1)));
        for (enc, path, id) in candidates {
            let remaining = rest[enc.len()..].trim_start_matches('-');
            if remaining.is_empty() && !enc.is_empty() {
                return Some(path);
            }
            let zero_width_depth = zero_width_depth + usize::from(enc.is_empty());
            // A state explored before has failed (success returns at once),
            // unless the zero-width depth limit cut that attempt shorter.
            if let Some(id) = id {
                let seen = self.seen.entry((id, remaining.len())).or_insert(usize::MAX);
                if *seen <= zero_width_depth {
                    continue;
                }
                *seen = zero_width_depth;
            }
            let consumed = self.total - remaining.len();
            if consumed > self.best.0 {
                self.best = (consumed, path.clone());
            }
            if let Some(found) = self.descend(&path, remaining, zero_width_depth) {
                return Some(found);
            }
        }
        None
    }
}

pub static PLUGIN: CursorPlugin = CursorPlugin;

pub struct CursorPlugin;

/// Cursor transcripts wrap real user text in `<user_query>…</user_query>`; strip for title / prompts.
fn cursor_user_body(raw: &str) -> Option<&str> {
    tagged_user_body(raw, "user_query")
}

impl AgentPlugin for CursorPlugin {
    fn id(&self) -> &'static str {
        "cursor"
    }

    fn description(&self) -> &'static str {
        "Cursor Agent"
    }

    fn can_resume(&self) -> bool {
        true
    }
    fn prompts_in_session_json(&self) -> bool {
        true
    }
    fn prompts_per_jsonl_line(&self) -> bool {
        true
    }
    fn search_texts_in_session_json(&self) -> bool {
        true
    }
    fn search_texts_per_jsonl_line(&self) -> bool {
        true
    }

    fn can_memory(&self) -> bool {
        true
    }

    /// User rules live in `$HOME/.cursor/rules` even when `CURSOR_DATA_DIR`
    /// moves the session data.
    fn global_memory_sources(&self, home: &Path) -> Vec<MemorySource> {
        vec![MemorySource::new(
            &home.join(".cursor/rules"),
            "**/*.mdc",
            MemoryKind::Rule,
        )]
    }

    fn project_memory_sources(&self, dir: &Path) -> Vec<MemorySource> {
        vec![
            MemorySource::new(dir, ".cursorrules", MemoryKind::Instruction),
            MemorySource::new(dir, ".cursor/rules/**/*.mdc", MemoryKind::Rule),
        ]
    }

    fn project_desc(&self) -> &'static str {
        "basename of cwd (raw: cwd path encoded in session dir name)"
    }

    fn glob_patterns(&self) -> &'static [&'static str] {
        &[
            ".cursor/projects/*/agent-transcripts/*.jsonl",
            ".cursor/projects/*/agent-transcripts/*/*.jsonl",
        ]
    }

    fn subagent_glob_patterns(&self) -> &'static [&'static str] {
        &[".cursor/projects/*/agent-transcripts/*/subagents/*.jsonl"]
    }

    fn parent_session_id(&self, path: &Path) -> Option<String> {
        subagent_parent(path).map(str::to_string)
    }

    fn path_markers(&self) -> &'static [&'static str] {
        &["/.cursor/"]
    }

    fn iter_messages(&self, path: &Path, visit: &mut dyn FnMut(Message) -> bool) {
        if let Some(mmap) = mmap_file(path) {
            self.iter_messages_from_bytes(path, &mmap, visit);
        }
    }

    fn iter_messages_from_bytes(
        &self,
        _path: &Path,
        data: &[u8],
        visit: &mut dyn FnMut(Message) -> bool,
    ) {
        for_each_jsonl_value_bytes(data, |val| visit_message_value(val, visit));
    }

    fn iter_search_records(&self, path: &Path, visit: &mut RecordVisitor<'_>) {
        if let Some(data) = self.session_bytes(path) {
            for_each_jsonl_value_bytes(&data, |val| {
                visit.record(|emit| visit_search_record(val, emit))
            });
        }
    }

    fn iter_search_texts(&self, path: &Path, visit: &mut dyn FnMut(&str) -> bool) {
        if let Some(mmap) = mmap_file(path) {
            self.iter_search_texts_from_bytes(path, &mmap, visit);
        }
    }

    /// Messages plus `tool_use` names and inputs. Transcripts do not record
    /// tool results.
    fn iter_search_texts_from_bytes(
        &self,
        _path: &Path,
        data: &[u8],
        visit: &mut dyn FnMut(&str) -> bool,
    ) {
        for_each_jsonl_value_bytes(data, |val| {
            visit_search_record(val, &mut |_, text| visit(text))
        });
    }

    fn resolve_cwd(&self, path: &Path, _home: &Path) -> Option<String> {
        let path_str = path.to_string_lossy();
        let caps = RE_CURSOR_PROJECTS.captures(&path_str)?;
        decode_cursor_path(&caps[1])
    }

    fn resolve_project(&self, path: &Path, _home: &Path) -> Option<String> {
        let path_str = path.to_string_lossy();
        RE_CURSOR_PROJECTS
            .captures(&path_str)
            .and_then(|caps| decode_cursor_path(&caps[1]))
            .or_else(|| Some("?".to_string()))
    }

    // Subagent transcripts are not resumable chats of their own.
    fn resolve_resume_id(&self, path: &Path, home: &Path) -> Option<String> {
        if subagent_parent(path).is_some() {
            return None;
        }
        self.session_id(path, home)
    }

    fn session_id(&self, path: &Path, _home: &Path) -> Option<String> {
        path.file_stem()
            .map(|stem| stem.to_string_lossy().to_string())
            .filter(|id| is_safe_cli_id(id))
    }

    fn resume_args(&self, path: &Path, home: &Path) -> Option<Vec<String>> {
        let id = self.resolve_resume_id(path, home)?;
        Some(vec!["cursor-agent".to_string(), "--resume".to_string(), id])
    }
}

fn visit_search_record(val: &serde_json::Value, visit: &mut TypedVisitor<'_>) -> bool {
    // every text part, not only the first as in `visit_message_value`
    let texts_ok = match (val.get("role").and_then(|v| v.as_str()), val.get("message")) {
        (Some("user"), Some(message)) => visit_text_parts(message, &mut |raw| {
            cursor_user_body(raw).is_none_or(|text| visit(K::User, text))
        }),
        (Some("assistant"), Some(message)) => {
            visit_text_parts(message, &mut |text| visit(K::Assistant, text))
        }
        _ => true,
    };
    texts_ok
        && val
            .pointer("/message/content")
            .and_then(|v| v.as_array())
            .is_none_or(|items| {
                items.iter().all(|item| {
                    item.get("type").and_then(|v| v.as_str()) != Some("tool_use")
                        || visit_tool_call(item.get("name"), item.get("input"), &mut |text| {
                            visit(K::ToolInput, text)
                        })
                })
            })
}

#[cfg(test)]
mod tests;
