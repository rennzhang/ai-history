//! OMP session provider.
//!
//! Sessions live at `~/.omp/agent/sessions/<cwd-encoded>/<timestamp>_<uuid>.jsonl`.
//! The first line is a mutable `title` record (omp rewrites it in place with a
//! padding field), the second a `session` record carrying the id, cwd and
//! creation timestamp. Conversation records are
//! `{"type":"message","message":{"role":...,"content":[...]}}` where the content
//! parts are `text`, `thinking`, `image`, `toolCall` (assistant) or `text`
//! (toolResult). Subagent transcripts are written to a sibling directory named
//! after the parent session file stem (`<stem>/<agent>.jsonl`).
//!
//! Every other record type (`model_change`, `title_change`, `thinking_level_change`,
//! `custom`, `custom_message`, `session_init`, `compaction`, `model_usage`,
//! `credential_pin`, `ttsr_injection`, ...) holds no conversation body and is
//! skipped. Note that omp records the model in `model_change`; this fork's
//! field set (v0.6.0) has no `model` output, so the value is not surfaced.
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use memchr::memmem;

use super::common::{
    for_each_jsonl_value, for_each_jsonl_value_bytes, is_safe_cli_id, mmap_file, visit_tool_call,
};
use super::entries::{RecordVisitor, SearchKind as K, TypedVisitor};
use super::{AgentPlugin, Message};

pub static PLUGIN: OmpPlugin = OmpPlugin;

pub struct OmpPlugin;

/// Metadata records read from the head of a session file.
#[derive(Default)]
struct SessionMeta {
    id: Option<String>,
    cwd: Option<String>,
    title: Option<String>,
}

/// Whether a raw line is a record of the given `type`. Checked before parsing
/// so that large message lines (base64 images, tool outputs) are never
/// deserialized while looking for metadata.
fn line_has_type(line: &[u8], compact: &[u8], spaced: &[u8]) -> bool {
    memmem::find(line, compact).is_some() || memmem::find(line, spaced).is_some()
}

/// Read the leading metadata records of a session. The `title` and `session`
/// records sit at the head of the file, so the scan stops as soon as the
/// session id is known.
fn read_meta(data: &[u8]) -> SessionMeta {
    let mut meta = SessionMeta::default();
    for line in data.split(|&b| b == b'\n') {
        if line.len() < 16 {
            continue;
        }
        let is_session = line_has_type(line, b"\"type\":\"session\"", b"\"type\": \"session\"");
        let is_title = line_has_type(line, b"\"type\":\"title\"", b"\"type\": \"title\"");
        if !is_session && !is_title {
            continue;
        }
        let Ok(val) = serde_json::from_slice::<serde_json::Value>(line) else {
            continue;
        };
        let nonempty = |key: &str| {
            val.get(key)
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        };
        if is_title && meta.title.is_none() {
            meta.title = nonempty("title");
        }
        if is_session {
            if meta.id.is_none() {
                meta.id = nonempty("id");
            }
            if meta.cwd.is_none() {
                meta.cwd = nonempty("cwd");
            }
            // Some omp versions record the title on the session record too.
            if meta.title.is_none() {
                meta.title = nonempty("title");
            }
            if meta.id.is_some() {
                break;
            }
        }
    }
    meta
}

/// Directory of the parent session when `path` is a subagent transcript
/// (`<parent stem>/<agent>.jsonl` next to `<parent stem>.jsonl`).
fn subagent_parent(path: &Path) -> Option<&Path> {
    let dir = path.parent()?;
    let mut sibling = dir.as_os_str().to_owned();
    sibling.push(".jsonl");
    PathBuf::from(sibling).is_file().then_some(dir)
}

/// The `uuid` half of a session file stem (`<timestamp>_<uuid>`).
fn stem_id(path: &Path) -> Option<String> {
    let stem = path.file_stem()?.to_str()?;
    let id = stem.rsplit_once('_').map_or(stem, |(_, id)| id);
    is_safe_cli_id(id).then(|| id.to_string())
}

/// Conversation messages of one record. Only user and assistant `text` parts
/// are body text; thinking, image, tool-call and tool-result parts are not.
fn visit_message_value(val: &serde_json::Value, visit: &mut dyn FnMut(Message) -> bool) -> bool {
    if val.get("type").and_then(|v| v.as_str()) != Some("message") {
        return true;
    }
    let Some(msg) = val.get("message") else {
        return true;
    };
    let role = msg.get("role").and_then(|v| v.as_str());
    let Some(parts) = msg.get("content").and_then(|v| v.as_array()) else {
        return true;
    };
    for part in parts {
        if part.get("type").and_then(|v| v.as_str()) != Some("text") {
            continue;
        }
        let Some(text) = part
            .get("text")
            .and_then(|v| v.as_str())
            .filter(|t| !t.is_empty())
        else {
            continue;
        };
        let message = match role {
            Some("user") => Message::user(text.to_string()),
            Some("assistant") => Message::assistant(text.to_string()),
            _ => continue,
        };
        let message = message.with_ts(val.get("timestamp").and_then(|v| v.as_str()));
        if !visit(message) {
            return false;
        }
    }
    true
}

/// Search texts of one record: message bodies, assistant tool-call inputs and
/// tool-result outputs.
fn visit_search_record(val: &serde_json::Value, visit: &mut TypedVisitor<'_>) -> bool {
    if val.get("type").and_then(|v| v.as_str()) != Some("message") {
        return true;
    }
    let Some(msg) = val.get("message") else {
        return true;
    };
    let role = msg.get("role").and_then(|v| v.as_str()).unwrap_or("");
    let Some(parts) = msg.get("content").and_then(|v| v.as_array()) else {
        return true;
    };
    parts
        .iter()
        .all(|part| match part.get("type").and_then(|v| v.as_str()) {
            Some("text") => {
                let text = part.get("text").and_then(|v| v.as_str());
                match role {
                    "user" => text.is_none_or(|t| visit(K::User, t)),
                    "assistant" => text.is_none_or(|t| visit(K::Assistant, t)),
                    "toolResult" => text.is_none_or(|t| visit(K::ToolOutput, t)),
                    _ => true,
                }
            }
            Some("toolCall") => {
                visit_tool_call(part.get("name"), part.get("arguments"), &mut |text| {
                    visit(K::ToolInput, text)
                })
            }
            _ => true,
        })
}

impl AgentPlugin for OmpPlugin {
    fn id(&self) -> &'static str {
        "omp"
    }

    fn description(&self) -> &'static str {
        "OMP (Oh My Pi)"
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

    fn project_desc(&self) -> &'static str {
        "basename of cwd (raw: cwd-encoded session directory name)"
    }

    fn glob_patterns(&self) -> &'static [&'static str] {
        &[".omp/agent/sessions/*/*.jsonl"]
    }

    fn subagent_glob_patterns(&self) -> &'static [&'static str] {
        &[".omp/agent/sessions/*/*/*.jsonl"]
    }

    fn path_markers(&self) -> &'static [&'static str] {
        &["/.omp/"]
    }

    fn is_subagent(&self, path: &Path) -> bool {
        subagent_parent(path).is_some()
    }

    fn parent_session_id(&self, path: &Path) -> Option<String> {
        let parent = subagent_parent(path)?;
        let stem = parent.file_name()?.to_str()?;
        let id = stem.rsplit_once('_').map_or(stem, |(_, id)| id);
        is_safe_cli_id(id).then(|| id.to_string())
    }

    fn iter_messages(&self, path: &Path, visit: &mut dyn FnMut(Message) -> bool) {
        for_each_jsonl_value(path, |val| visit_message_value(val, visit));
    }

    fn iter_messages_from_bytes(
        &self,
        _path: &Path,
        data: &[u8],
        visit: &mut dyn FnMut(Message) -> bool,
    ) {
        for_each_jsonl_value_bytes(data, |val| visit_message_value(val, visit));
    }

    fn candidate_reader(&self) -> Option<super::CandidateReader> {
        Some(|path, candidate, matches| {
            mmap_file(path).is_some_and(|data| {
                !super::common::visit_jsonl_candidates(&data, candidate, |val| {
                    visit_search_record(val, &mut |kind, text| !matches(kind, text))
                })
            })
        })
    }

    fn iter_search_records(&self, path: &Path, visit: &mut RecordVisitor<'_>) {
        for_each_jsonl_value(path, |val| {
            visit.record(|emit| visit_search_record(val, emit))
        });
    }

    fn iter_search_texts(&self, path: &Path, visit: &mut dyn FnMut(&str) -> bool) {
        for_each_jsonl_value(path, |val| {
            visit_search_record(val, &mut |_, text| visit(text))
        });
    }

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

    /// Only `message` records hold search texts.
    fn line_may_hold_search_texts(&self, line: &[u8]) -> bool {
        // JSON allows whitespace around `:`; a `type` value with an escape
        // cannot be read here, so its line is kept.
        static RECORD_TYPE: LazyLock<regex::bytes::Regex> = LazyLock::new(|| {
            regex::bytes::Regex::new(r#""type"\s*:\s*"(?:message"|[^"]*\\)"#).unwrap()
        });
        RECORD_TYPE.is_match(line)
    }

    fn resolve_cwd(&self, path: &Path, home: &Path) -> Option<String> {
        self.resolve_cwd_from_mmap(path, home, &mmap_file(path)?)
    }

    fn resolve_cwd_from_mmap(&self, _path: &Path, _home: &Path, mmap: &[u8]) -> Option<String> {
        read_meta(mmap).cwd
    }

    fn resolve_project(&self, path: &Path, _home: &Path) -> Option<String> {
        Some(path.parent()?.file_name()?.to_string_lossy().into_owned())
    }

    fn resolve_title(&self, path: &Path, home: &Path) -> Option<String> {
        self.resolve_title_from_mmap(path, home, &mmap_file(path)?)
    }

    fn resolve_title_from_mmap(&self, _path: &Path, _home: &Path, mmap: &[u8]) -> Option<String> {
        read_meta(mmap).title
    }

    fn session_id(&self, path: &Path, _home: &Path) -> Option<String> {
        let recorded = mmap_file(path).and_then(|data| read_meta(&data).id);
        recorded.or_else(|| stem_id(path))
    }

    /// `omp --resume` cannot open a subagent transcript.
    fn resolve_resume_id(&self, path: &Path, home: &Path) -> Option<String> {
        if subagent_parent(path).is_some() {
            return None;
        }
        self.session_id(path, home)
    }

    fn resume_args(&self, path: &Path, home: &Path) -> Option<Vec<String>> {
        let id = self.resolve_resume_id(path, home)?;
        Some(vec!["omp".to_string(), "--resume".to_string(), id])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture_path(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(name)
    }

    fn fixture_bytes() -> Vec<u8> {
        std::fs::read(fixture_path("omp_session.jsonl")).unwrap()
    }

    #[test]
    fn reads_id_cwd_and_title_from_the_head_records() {
        let meta = read_meta(&fixture_bytes());
        assert_eq!(
            meta.id.as_deref(),
            Some("0a1b2c3d-4e5f-6789-abcd-ef0123456789")
        );
        assert_eq!(meta.cwd.as_deref(), Some("/Users/example/src/api-server"));
        assert_eq!(meta.title.as_deref(), Some("Fix OAuth token refresh"));
    }

    #[test]
    fn messages_are_user_and_assistant_text_only() {
        let data = fixture_bytes();
        let mut msgs = Vec::new();
        PLUGIN.iter_messages_from_bytes(Path::new("x"), &data, &mut |m| {
            msgs.push(m);
            true
        });
        let roles: Vec<_> = msgs.iter().map(|m| (m.role, m.text.as_str())).collect();
        assert_eq!(
            roles,
            vec![
                (
                    super::super::MessageRole::User,
                    "the token refresh fails on restart"
                ),
                (
                    super::super::MessageRole::Assistant,
                    "I'll look at the refresh path."
                ),
                (
                    super::super::MessageRole::Assistant,
                    "The clock skew check was inverted."
                ),
            ]
        );
    }

    #[test]
    fn search_records_cover_prompts_responses_tools_and_results() {
        let data = fixture_bytes();
        let mut kinds = Vec::new();
        for_each_jsonl_value_bytes(&data, |val| {
            visit_search_record(val, &mut |kind, text| {
                kinds.push((kind, text.to_string()));
                true
            });
            true
        });
        assert_eq!(
            kinds,
            vec![
                (K::User, "the token refresh fails on restart".to_string()),
                (K::Assistant, "I'll look at the refresh path.".to_string()),
                (K::ToolInput, "read".to_string()),
                (K::ToolInput, "Reading refresh path".to_string()),
                (
                    K::ToolInput,
                    "/Users/example/src/api-server/src/auth/refresh.rs".to_string()
                ),
                (
                    K::ToolOutput,
                    "the refresh window is computed with a stale timestamp".to_string()
                ),
                (
                    K::Assistant,
                    "The clock skew check was inverted.".to_string()
                ),
            ]
        );
    }

    #[test]
    fn timeline_records_are_ignored() {
        let data = fixture_bytes();
        let mut count = 0;
        PLUGIN.iter_search_texts_from_bytes(Path::new("x"), &data, &mut |_| {
            count += 1;
            true
        });
        assert_eq!(count, 7);
    }

    #[test]
    fn subagent_transcripts_have_a_parent_and_no_resume() {
        let tmp = tempfile::tempdir().unwrap();
        let sessions = tmp.path().join(".omp/agent/sessions/--Users-example-src--");
        std::fs::create_dir_all(&sessions).unwrap();
        let parent = sessions.join("2026-10-08T08-35-28-052Z_0a1b2c3d-4e5f.jsonl");
        std::fs::write(&parent, fixture_bytes()).unwrap();
        let child_dir = sessions.join("2026-10-08T08-35-28-052Z_0a1b2c3d-4e5f");
        std::fs::create_dir_all(&child_dir).unwrap();
        let child = child_dir.join("Explore.jsonl");
        std::fs::write(&child, fixture_bytes()).unwrap();

        assert!(!PLUGIN.is_subagent(&parent));
        assert!(PLUGIN.is_subagent(&child));
        assert_eq!(
            PLUGIN.parent_session_id(&child).as_deref(),
            Some("0a1b2c3d-4e5f")
        );
        assert_eq!(PLUGIN.resume_args(&child, tmp.path()), None);
        assert_eq!(
            PLUGIN.resume_args(&parent, tmp.path()),
            Some(vec![
                "omp".to_string(),
                "--resume".to_string(),
                "0a1b2c3d-4e5f-6789-abcd-ef0123456789".to_string()
            ])
        );
    }

    #[test]
    fn project_raw_is_the_encoded_directory_name() {
        let path = Path::new("/h/.omp/agent/sessions/--Users-example-src--/s.jsonl");
        assert_eq!(
            PLUGIN.resolve_project(path, Path::new("/h")).as_deref(),
            Some("--Users-example-src--")
        );
    }

    #[test]
    fn line_prefilter_keeps_message_lines_only() {
        let data = fixture_bytes();
        let mut kept = 0;
        for line in data.split(|&b| b == b'\n') {
            if !line.is_empty() && PLUGIN.line_may_hold_search_texts(line) {
                kept += 1;
            }
        }
        assert_eq!(kept, 4);
    }
}
