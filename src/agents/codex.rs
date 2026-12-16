mod chain;
pub(crate) mod compressed;
mod metadata;
mod prompt;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::SystemTime;

use regex::Regex;

use super::common::format_mtime;
use super::common::mmap_file;
use super::common::strip_home;
use super::common::{visit_all_strings, visit_tool_call, visit_tool_output};
use super::entries::{RecordVisitor, SearchKind as K, TypedVisitor};
use super::{AgentPlugin, MemoryKind, MemorySource, Message, MessageRole};
use chain::*;
use metadata::{latest_thread_name, session_meta};

static RE_CODEX_SESSIONS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r".*/sessions/(\d+/\d+/\d+)/.*").unwrap());
static RE_CODEX_DATE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"rollout-(\d{4}-\d{2}-\d{2})T(\d{2})-(\d{2})").unwrap());
static RE_CODEX_ROLLOUT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^rollout-\d{4}-\d{2}-\d{2}T\d{2}-\d{2}-\d{2}-(.+)$").unwrap());

/// The nearest `sessions` or `archived_sessions` directory containing a
/// session file.
fn sessions_root(path: &Path) -> Option<&Path> {
    path.ancestors().find(|dir| {
        matches!(
            dir.file_name().and_then(|s| s.to_str()),
            Some("sessions" | "archived_sessions")
        )
    })
}

/// Codex home of a session file: the parent of its sessions root.
fn colocated_codex_home(path: &Path) -> Option<&Path> {
    sessions_root(path).and_then(|dir| dir.parent())
}

/// Visit the user and assistant messages of a rollout. Only `response_item`
/// lines that name a message role can hold one, so other lines are skipped
/// before JSON parsing. This matters when the title falls back to the first
/// prompt: sessions without a real user prompt are scanned to the end.
/// Returns `false` when `visit` stopped the iteration.
fn for_each_message(data: &[u8], visit: &mut dyn FnMut(Message) -> bool) -> bool {
    for_each_message_keyed(data, &mut |_, message| visit(message))
}

/// A visitor that also receives the id of the record a message came from
/// (`None` when the record has none), so messages from two sources can be
/// deduplicated.
type KeyedMessageVisitor<'a> = dyn FnMut(Option<&str>, Message) -> bool + 'a;

/// `for_each_message` with the record id of each message.
fn for_each_message_keyed(data: &[u8], visit: &mut KeyedMessageVisitor<'_>) -> bool {
    for line in data.split(|&b| b == b'\n') {
        if !may_hold_message(line) {
            continue;
        }
        let Ok(val) = serde_json::from_slice::<serde_json::Value>(line) else {
            continue;
        };
        if !visit_message_value_keyed(&val, visit) {
            return false;
        }
    }
    true
}

/// Visit the messages of a rollout fragment newest-first, so a windowed read
/// stops before decoding the records ahead of its window. Messages of one
/// line keep their order — the caller reverses them as a whole. Returns
/// `false` when `visit` stopped the iteration.
fn for_each_message_rev(data: &[u8], visit: &mut KeyedMessageVisitor<'_>) -> bool {
    let mut stop = data.len();
    while stop > 0 && data[stop - 1] == b'\n' {
        stop -= 1;
    }
    while stop > 0 {
        let start = memchr::memrchr(b'\n', &data[..stop]).map_or(0, |p| p + 1);
        let line = data[start..stop]
            .strip_suffix(b"\r")
            .unwrap_or(&data[start..stop]);
        if may_hold_message(line)
            && let Ok(val) = serde_json::from_slice::<serde_json::Value>(line)
        {
            let mut messages = Vec::new();
            visit_message_value_keyed(&val, &mut |id, message| {
                messages.push((id.map(str::to_string), message));
                true
            });
            for (id, message) in messages.into_iter().rev() {
                if !visit(id.as_deref(), message) {
                    return false;
                }
            }
        }
        if start == 0 {
            break;
        }
        stop = start - 1;
    }
    true
}

static RESPONSE_ITEM: LazyLock<memchr::memmem::Finder<'static>> =
    LazyLock::new(|| memchr::memmem::Finder::new(b"\"response_item\""));
static USER: LazyLock<memchr::memmem::Finder<'static>> =
    LazyLock::new(|| memchr::memmem::Finder::new(b"\"user\""));
static ASSISTANT: LazyLock<memchr::memmem::Finder<'static>> =
    LazyLock::new(|| memchr::memmem::Finder::new(b"\"assistant\""));

fn may_hold_message(line: &[u8]) -> bool {
    (RESPONSE_ITEM.find(line).is_some()
        && (USER.find(line).is_some() || ASSISTANT.find(line).is_some()))
        || memchr::memmem::find(line, br"\u").is_some()
}

/// JSON object order is arbitrary. A long payload may precede the record
/// type, and a context prefix can be followed by a real request.
fn may_hold_search_text(line: &[u8]) -> bool {
    RESPONSE_ITEM.find(line).is_some()
        || chain::COMPACTED.find(line).is_some()
        || memchr::memmem::find(line, br"\u").is_some()
}

/// Search texts of one rollout line: its messages, the name and input of a
/// `*_call` item, or the output of a `*_call_output` item.
fn visit_search_value(val: &serde_json::Value, visit: &mut TypedVisitor<'_>) -> bool {
    if val.get("type").and_then(|v| v.as_str()) != Some("response_item") {
        return true;
    }
    match val.get("payload") {
        Some(payload) => visit_search_payload(payload, visit),
        None => true,
    }
}

/// Search texts of one `response_item` payload.
fn visit_search_payload(payload: &serde_json::Value, visit: &mut TypedVisitor<'_>) -> bool {
    if !visit_payload_message(payload, &mut |message| {
        visit(K::from_role(message.role), &message.text)
    }) {
        return false;
    }
    let kind = payload.get("type").and_then(|v| v.as_str()).unwrap_or("");
    if kind.ends_with("_call") {
        visit_tool_call(payload.get("name"), None, &mut |text| {
            visit(K::ToolInput, text)
        }) && ["arguments", "input", "action"].iter().all(|key| {
            payload
                .get(key)
                .is_none_or(|v| visit_all_strings(v, &mut |text| visit(K::ToolInput, text)))
        })
    } else if kind.ends_with("_call_output") {
        payload
            .get("output")
            .is_none_or(|v| visit_tool_output(v, &mut |text| visit(K::ToolOutput, text)))
    } else {
        true
    }
}

/// Search texts of the prompts a `compacted` record carries.
fn visit_compaction_prompt_texts(
    val: &serde_json::Value,
    visit: &mut dyn FnMut(&str) -> bool,
) -> bool {
    visit_compaction_prompts(val, &mut |message| visit(&message.text))
}

/// Visit the messages of one rollout line; `false` stops the iteration.
fn visit_message_value(val: &serde_json::Value, visit: &mut dyn FnMut(Message) -> bool) -> bool {
    visit_message_value_keyed(val, &mut |_, message| visit(message))
}

/// `visit_message_value` with the id of the record, for deduplication.
fn visit_message_value_keyed(val: &serde_json::Value, visit: &mut KeyedMessageVisitor<'_>) -> bool {
    if val.get("type").and_then(|v| v.as_str()) != Some("response_item") {
        return true;
    }
    let ts = val.get("timestamp").and_then(|v| v.as_str());
    match val.get("payload") {
        Some(payload) => visit_payload_message_keyed(payload, ts, visit),
        None => true,
    }
}

/// Visit the messages of one message payload
/// (`{"type":"message","role":…,"content":[…]}`), as it appears both in a
/// `response_item` and in a compaction's `replacement_history`. Only
/// `input_text` / `text` (user) and `output_text` (assistant) parts are
/// message bodies. Strip host context before visiting a user request.
/// `ts` is the timestamp of the
/// record the payload came from; a compaction's replacement history carries
/// none, so its messages stay undated. `false` stops the iteration.
fn visit_payload_message(
    payload: &serde_json::Value,
    visit: &mut dyn FnMut(Message) -> bool,
) -> bool {
    visit_payload_message_keyed(payload, None, &mut |_, message| visit(message))
}

/// `visit_payload_message` with the id of the record, for deduplication.
fn visit_payload_message_keyed(
    payload: &serde_json::Value,
    ts: Option<&str>,
    visit: &mut KeyedMessageVisitor<'_>,
) -> bool {
    let id = payload.get("id").and_then(|v| v.as_str());
    let Some(contents) = payload.get("content").and_then(|v| v.as_array()) else {
        return true;
    };
    match payload.get("role").and_then(|v| v.as_str()) {
        Some("user") => {
            for item in contents {
                let is_user_text = matches!(
                    item.get("type").and_then(|v| v.as_str()),
                    Some("input_text" | "text")
                );
                if !is_user_text {
                    continue;
                }
                if let Some(text) = item
                    .get("text")
                    .and_then(|v| v.as_str())
                    .and_then(prompt::body)
                    && !visit(id, Message::user(text.to_string()).with_ts(ts))
                {
                    return false;
                }
            }
        }
        Some("assistant") => {
            for item in contents {
                if item.get("type").and_then(|v| v.as_str()) == Some("output_text")
                    && let Some(text) = item.get("text").and_then(|v| v.as_str())
                    && !visit(id, Message::assistant(text.to_string()).with_ts(ts))
                {
                    return false;
                }
            }
        }
        _ => {}
    }
    true
}

/// Visit the prompts of a `compacted` record's replacement history. Codex
/// keeps the user side of the conversation it replaced there; the assistant
/// replies it dropped stay in the rollout's own records.
fn visit_compaction_prompts(
    val: &serde_json::Value,
    visit: &mut dyn FnMut(Message) -> bool,
) -> bool {
    visit_compaction_messages_keyed(val, &mut |_, message| {
        message.role != MessageRole::User || visit(message)
    })
}

/// Visit the messages of a `compacted` record's replacement history, the
/// conversation Codex keeps in place of everything before the compaction,
/// with the id of each record.
fn visit_compaction_messages_keyed(
    val: &serde_json::Value,
    visit: &mut KeyedMessageVisitor<'_>,
) -> bool {
    val.pointer("/payload/replacement_history")
        .and_then(|v| v.as_array())
        .is_none_or(|entries| {
            entries
                .iter()
                .all(|entry| visit_payload_message_keyed(entry, None, visit))
        })
}

/// Deduplication key of a message: the id of the record it came from, or —
/// for a record without one — its role and normalised text.
fn message_key(id: Option<&str>, message: &Message) -> String {
    match id.filter(|id| !id.is_empty()) {
        Some(id) => id.to_string(),
        None => {
            let role = match message.role {
                MessageRole::User => "user",
                MessageRole::Assistant => "assistant",
            };
            format!("{}\u{1}{}", role, normalize_message_text(&message.text))
        }
    }
}

/// Text with runs of whitespace collapsed, so a copy of a message that was
/// re-serialised compares equal to the original.
fn normalize_message_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for word in text.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    out
}

pub static PLUGIN: CodexPlugin = CodexPlugin;

pub struct CodexPlugin;

impl AgentPlugin for CodexPlugin {
    fn id(&self) -> &'static str {
        "codex"
    }

    fn description(&self) -> &'static str {
        "Codex CLI (OpenAI)"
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

    /// A rollout that continues a thread (`history_base`) is read together
    /// with its ancestors, so the single-file prefilters cannot stand in for
    /// it: the ancestor segments are not in this file's bytes.
    fn search_spans_files(&self, path: &Path) -> bool {
        session_meta(path).is_some_and(|meta| meta.history_base.is_some())
    }

    fn can_detect_running(&self) -> bool {
        // Needs the kernel lock table (`/proc/locks`).
        cfg!(target_os = "linux")
    }

    fn can_memory(&self) -> bool {
        true
    }

    fn global_memory_sources(&self, home: &Path) -> Vec<MemorySource> {
        let base =
            crate::config::resolve_agent_base(self.id()).unwrap_or_else(|| home.join(".codex"));
        vec![
            MemorySource::new(&base, "AGENTS.md", MemoryKind::Instruction),
            MemorySource::new(&base, "AGENTS.override.md", MemoryKind::Instruction),
            MemorySource::new(&base, "memories/**/*.md", MemoryKind::Memory),
            MemorySource::new(&base, "skills/*/SKILL.md", MemoryKind::Skill),
        ]
    }

    fn project_memory_sources(&self, dir: &Path) -> Vec<MemorySource> {
        vec![MemorySource::new(
            dir,
            "AGENTS.override.md",
            MemoryKind::Instruction,
        )]
    }

    fn project_desc(&self) -> &'static str {
        "basename of cwd (raw: home-relative path of cwd)"
    }

    fn glob_patterns(&self) -> &'static [&'static str] {
        &[
            ".codex/sessions/**/*.jsonl",
            ".codex/sessions/**/*.jsonl.zst",
            ".codex/archived_sessions/**/*.jsonl",
            ".codex/archived_sessions/**/*.jsonl.zst",
        ]
    }

    fn path_markers(&self) -> &'static [&'static str] {
        &["/.codex/"]
    }

    fn is_compressed(&self, path: &Path) -> bool {
        compressed::is_rollout(path)
    }

    fn has_compressed_segment(&self, path: &Path) -> bool {
        has_compressed_segment(path)
    }

    fn segment_depth(&self, path: &Path) -> usize {
        segment_depth(path)
    }

    fn session_mtime(&self, path: &Path) -> Option<SystemTime> {
        if compressed::is_rollout(path) {
            session_meta(path)?;
        }
        fs::metadata(path).and_then(|m| m.modified()).ok()
    }

    fn iter_messages(&self, path: &Path, visit: &mut dyn FnMut(Message) -> bool) {
        for_each_session_message(path, None, visit);
    }

    fn for_each_message_backwards(
        &self,
        path: &Path,
        visit: &mut dyn FnMut(Message) -> bool,
    ) -> bool {
        if has_compressed_segment(path) {
            return false;
        }
        if let Some(data) = mmap_file(path) {
            for_each_session_message_rev(path, &data, visit);
        }
        true
    }

    fn iter_messages_from_bytes(
        &self,
        path: &Path,
        data: &[u8],
        visit: &mut dyn FnMut(Message) -> bool,
    ) {
        if is_whole_session(path, data) {
            for_each_session_message(path, Some(data), visit);
        } else {
            for_each_fragment_message(path, data, visit);
        }
    }

    fn candidate_reader(&self) -> Option<super::CandidateReader> {
        Some(matches_candidates)
    }

    fn iter_search_records(&self, path: &Path, visit: &mut RecordVisitor<'_>) {
        for_each_session_search_record(path, None, visit);
    }

    fn iter_search_texts(&self, path: &Path, visit: &mut dyn FnMut(&str) -> bool) {
        for_each_session_search_text(path, None, visit);
    }

    fn iter_search_texts_from_bytes(
        &self,
        path: &Path,
        data: &[u8],
        visit: &mut dyn FnMut(&str) -> bool,
    ) {
        if is_whole_session(path, data) {
            for_each_session_search_text(path, Some(data), visit);
        } else {
            for_each_fragment_search_text(path, data, visit);
        }
    }

    fn line_may_hold_search_texts(&self, line: &[u8]) -> bool {
        may_hold_search_text(line)
    }

    fn resolve_project(&self, path: &Path, home: &Path) -> Option<String> {
        if let Some(cwd) = self.resolve_cwd(path, home) {
            Some(strip_home(&cwd, home))
        } else {
            RE_CODEX_SESSIONS
                .captures(&path.to_string_lossy())
                .map(|caps| caps[1].to_string())
                .or_else(|| Some("?".to_string()))
        }
    }

    fn resolve_date(&self, path: &Path, mtime: SystemTime) -> Option<String> {
        RE_CODEX_DATE
            .captures(&path.to_string_lossy())
            .map(|caps| format!("{} {}:{}", &caps[1], &caps[2], &caps[3]))
            .or_else(|| Some(format_mtime(mtime)))
    }

    fn resolve_cwd(&self, path: &Path, _home: &Path) -> Option<String> {
        session_meta(path)?.cwd.filter(|s| !s.is_empty())
    }

    fn resolve_title(&self, path: &Path, _home: &Path) -> Option<String> {
        let session_id = session_meta(path)?.id?;
        latest_thread_name(path, &session_id)
    }

    fn is_archived(&self, path: &Path) -> bool {
        sessions_root(path).and_then(|dir| dir.file_name()) == Some("archived_sessions".as_ref())
    }

    fn is_subagent(&self, path: &Path) -> bool {
        session_meta(path).is_some_and(|meta| meta.subagent)
    }

    fn parent_session_id(&self, path: &Path) -> Option<String> {
        session_meta(path)?.parent_id
    }

    // `codex resume <id>` also finds archived sessions, so they keep their id.
    fn resolve_resume_id(&self, path: &Path, _home: &Path) -> Option<String> {
        // A first line that is not JSON (empty or partly written file) has
        // no resumable id; only a readable line without one falls back to
        // the file name.
        if let Some(id) = session_meta(path)?.id.filter(|id| !id.is_empty()) {
            return Some(id);
        }

        let stem = rollout_stem(path.file_name()?.to_str()?)?;
        RE_CODEX_ROLLOUT
            .captures(stem)
            .map(|caps| caps[1].to_string())
    }

    fn resume_args(&self, path: &Path, home: &Path) -> Option<Vec<String>> {
        let id = self.resolve_resume_id(path, home)?;
        Some(vec!["codex".to_string(), "resume".to_string(), id])
    }

    fn running_sessions(&self) -> Vec<(String, Option<u32>)> {
        crate::config::resolve_agent_base("codex")
            .map(|base| {
                running_in(
                    &base.join("thread-writer-locks"),
                    &super::common::file_lock_holders(),
                )
            })
            .unwrap_or_default()
    }
}

/// Running sessions from `thread-writer-locks/<thread id>.lock`. Codex keeps
/// an exclusive `flock` on a thread's lock file while a process (the TUI's
/// app-server or `codex exec`) is writing to it; the files themselves stay
/// behind afterwards. The kernel lock table is read instead of probing the
/// lock, so `ai-history` never contends with Codex for it. The reported pid is the
/// lock holder, which for the TUI is the Codex app-server.
fn running_in(
    lock_dir: &Path,
    holders: &HashMap<(u64, u64, u64), u32>,
) -> Vec<(String, Option<u32>)> {
    if holders.is_empty() {
        return Vec::new();
    }
    let Ok(entries) = fs::read_dir(lock_dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let id = path
                .file_name()?
                .to_str()?
                .strip_suffix(".lock")
                .filter(|id| !id.is_empty() && !id.starts_with('.'))?
                .to_string();
            let pid = *holders.get(&super::common::file_lock_key(&path)?)?;
            Some((id, Some(pid)))
        })
        .collect()
}
