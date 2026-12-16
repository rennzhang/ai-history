use super::entries::{RecordVisitor, SearchKind as K, TypedVisitor};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::SystemTime;

use regex::Regex;

use super::AgentPlugin;
use super::Message;
use super::MessageRole;
use super::common::format_mtime;
use super::common::mmap_file;
use super::common::strip_home;
use super::common::{visit_all_strings, visit_tool_call, visit_tool_output};
use super::{MemoryKind, MemorySource};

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

type TitleIndex = HashMap<String, String>;

/// Size and mtime of an index file; `None` when it does not exist.
type IndexStamp = Option<(u64, Option<SystemTime>)>;

/// Parsed `session_index.jsonl` files, keyed by path. Every listed session
/// needs a title, so an index is re-read only when its size or mtime
/// changes (e.g. a rename while `ai-history list -i` waits for a selection).
type TitleIndexCache = HashMap<PathBuf, (IndexStamp, Arc<TitleIndex>)>;

static TITLE_INDEXES: LazyLock<Mutex<TitleIndexCache>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn title_index(index_path: &Path) -> Arc<TitleIndex> {
    let stamp = fs::metadata(index_path)
        .ok()
        .map(|m| (m.len(), m.modified().ok()));
    let mut cache = TITLE_INDEXES.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((cached_stamp, index)) = cache.get(index_path) {
        if *cached_stamp == stamp {
            return index.clone();
        }
    }
    let index = Arc::new(read_title_index(index_path));
    cache.insert(index_path.to_path_buf(), (stamp, index.clone()));
    index
}

/// Map each session id to its latest `thread_name`. Codex appends a new
/// line on every rename, so later lines win.
fn read_title_index(index_path: &Path) -> TitleIndex {
    let mut names = TitleIndex::new();
    let Ok(index_file) = fs::File::open(index_path) else {
        return names;
    };
    for line in BufReader::new(index_file).lines() {
        let Ok(line) = line else { break };
        let Ok(val) = serde_json::from_str::<serde_json::Value>(&line) else {
            continue;
        };
        let id = val.get("id").and_then(|v| v.as_str());
        let name = val.get("thread_name").and_then(|v| v.as_str());
        if let (Some(id), Some(name)) = (id, name) {
            if !name.is_empty() {
                names.insert(id.to_string(), name.to_string());
            }
        }
    }
    names
}

/// Latest thread name of `session_id`: from the index next to the session
/// file, then from the configured Codex base (`CODEX_HOME` or `~/.codex`).
fn latest_thread_name(path: &Path, session_id: &str) -> Option<String> {
    static CONFIGURED_BASE: LazyLock<Option<PathBuf>> =
        LazyLock::new(|| crate::config::resolve_agent_base("codex"));
    latest_thread_name_in(path, session_id, CONFIGURED_BASE.as_deref())
}

fn latest_thread_name_in(
    path: &Path,
    session_id: &str,
    configured: Option<&Path>,
) -> Option<String> {
    let mut homes = colocated_codex_home(path)
        .into_iter()
        .chain(configured)
        .collect::<Vec<_>>();
    homes.dedup();
    homes.iter().find_map(|home| {
        title_index(&home.join("session_index.jsonl"))
            .get(session_id)
            .cloned()
    })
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
        if RESPONSE_ITEM.find(line).is_none()
            || (USER.find(line).is_none() && ASSISTANT.find(line).is_none())
        {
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
        let line = data[start..stop].strip_suffix(b"\r").unwrap_or(&data[start..stop]);
        if RESPONSE_ITEM.find(line).is_some()
            && (USER.find(line).is_some() || ASSISTANT.find(line).is_some())
        {
            if let Ok(val) = serde_json::from_slice::<serde_json::Value>(line) {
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

/// Visit the search texts of a rollout: messages, tool calls and tool
/// outputs, all of which live in `response_item` lines. A `compacted`
/// record's replacement history is not read here: the caller decides
/// whether that base or the file's own records stand for the conversation.
/// Returns `false` when `visit` stopped the iteration.
fn for_each_search_text(data: &[u8], visit: &mut dyn FnMut(&str) -> bool) -> bool {
    for line in data.split(|&b| b == b'\n') {
        if !may_hold_search_text(line) {
            continue;
        }
        let Ok(val) = serde_json::from_slice::<serde_json::Value>(line) else {
            continue;
        };
        if !visit_search_value(&val, &mut |_, text| visit(text)) {
            return false;
        }
    }
    true
}

/// Cheap check that rules out lines without search texts before JSON
/// parsing: lines other than `response_item`, developer instructions,
/// encrypted reasoning, and user messages whose every text is injected
/// context (starting with `<` or `# `, which `visit_message_value` skips).
/// Keys are compared in their serialized form; inside a JSON string these
/// quotes would be escaped, so a match is always a real key. The line and
/// payload types are looked up in the line's head only (rollouts write
/// `timestamp`, `type`, then `payload` with its `type` and `role` first);
/// when the head does not identify the line, it is kept.
fn may_hold_search_text(line: &[u8]) -> bool {
    use regex::bytes::Regex as BytesRegex;
    // JSON allows whitespace around `:`; `\s` also covers it inside the
    // `{` of `payload`.
    static TYPE_VALUE: LazyLock<BytesRegex> =
        LazyLock::new(|| BytesRegex::new(r#""type"\s*:\s*"([^"]*)""#).unwrap());
    // Roles are matched only in the payload's own message header (`type`,
    // then scalar fields such as `id`, then `role`), not in nested data.
    static SKIPPED_PAYLOAD: LazyLock<BytesRegex> = LazyLock::new(|| {
        BytesRegex::new(concat!(
            r#""payload"\s*:\s*\{\s*"type"\s*:\s*"message"\s*,[^{}\[\]]*"role"\s*:\s*"developer""#,
            r#"|"payload"\s*:\s*\{\s*"type"\s*:\s*"reasoning""#,
        ))
        .unwrap()
    });
    static USER_ROLE: LazyLock<BytesRegex> = LazyLock::new(|| {
        BytesRegex::new(
            r#""payload"\s*:\s*\{\s*"type"\s*:\s*"message"\s*,[^{}\[\]]*"role"\s*:\s*"user""#,
        )
        .unwrap()
    });
    static TEXT_VALUE: LazyLock<BytesRegex> =
        LazyLock::new(|| BytesRegex::new(r#""text"\s*:\s*""#).unwrap());
    const HEAD: usize = 512;
    let head = &line[..line.len().min(HEAD)];
    // Every `type` value in the head is read, not just the first one: the keys
    // of a line may be serialized in any order, and nested content carries
    // types of its own (a `message` whose `content` comes before the payload's
    // `type` would otherwise look like an `input_text` line and be dropped —
    // a cheap check must never drop a line that holds search text).
    let mut kinds: Vec<&[u8]> = Vec::with_capacity(4);
    let mut identified_line = false;
    for caps in TYPE_VALUE.captures_iter(head) {
        let Some(kind) = caps.get(1) else { continue };
        // a type written with escapes cannot be read here: keep the line
        if kind.as_bytes().contains(&b'\\') {
            return true;
        }
        identified_line = true;
        kinds.push(kind.as_bytes());
    }
    if !identified_line {
        return true;
    }
    // A compaction stores the conversation it replaced, so its own line can
    // hold matching user prompts even though it is not a response_item.
    if kinds.contains(&b"compacted".as_slice()) {
        return true;
    }
    if !kinds.contains(&b"response_item".as_slice()) {
        return false;
    }
    if SKIPPED_PAYLOAD.is_match(head) {
        return false;
    }
    if !USER_ROLE.is_match(head) {
        return true;
    }
    TEXT_VALUE.find_iter(line).any(|m| {
        let text = &line[m.end()..];
        !(text.starts_with(b"<") || text.starts_with(b"# "))
    })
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
fn visit_compaction_prompt_texts(val: &serde_json::Value, visit: &mut dyn FnMut(&str) -> bool) -> bool {
    visit_compaction_prompts(val, &mut |message| visit(&message.text))
}

/// Visit the messages of one rollout line; `false` stops the iteration.
fn visit_message_value(val: &serde_json::Value, visit: &mut dyn FnMut(Message) -> bool) -> bool {
    visit_message_value_keyed(val, &mut |_, message| visit(message))
}

/// `visit_message_value` with the id of the record, for deduplication.
fn visit_message_value_keyed(
    val: &serde_json::Value,
    visit: &mut KeyedMessageVisitor<'_>,
) -> bool {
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
/// message bodies; media parts and tool results are not. Injected context
/// (text starting with `<` or `# `) is skipped. `ts` is the timestamp of the
/// record the payload came from; a compaction's replacement history carries
/// none, so its messages stay undated. `false` stops the iteration.
fn visit_payload_message(payload: &serde_json::Value, visit: &mut dyn FnMut(Message) -> bool) -> bool {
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
                if is_user_text {
                    if let Some(text) = item.get("text").and_then(|v| v.as_str()) {
                        if !text.starts_with('<')
                            && !text.starts_with("# ")
                            && !visit(id, Message::user(text.to_string()).with_ts(ts))
                        {
                            return false;
                        }
                    }
                }
            }
        }
        Some("assistant") => {
            for item in contents {
                if item.get("type").and_then(|v| v.as_str()) == Some("output_text") {
                    if let Some(text) = item.get("text").and_then(|v| v.as_str()) {
                        if !visit(id, Message::assistant(text.to_string()).with_ts(ts)) {
                            return false;
                        }
                    }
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

/// The `history_base` of a rollout: the thread id of the rollout file this
/// one continues from, and the byte prefix of that file it carries forward.
#[derive(Clone)]
struct HistoryBase {
    thread_id: String,
    end_byte_offset: Option<u64>,
}

/// The `session_meta` fields ai-history reads from the first line of a rollout.
/// Each string field is `None` unless it is a JSON string.
#[derive(Clone)]
struct SessionMeta {
    id: Option<String>,
    cwd: Option<String>,
    /// Set when the file continues an earlier rollout of the same thread
    /// (Codex rolls a long session into a new file, recording where it
    /// picked up in `history_base`).
    history_base: Option<HistoryBase>,
    /// `source` names a subagent (a thread another thread spawned, or a
    /// review run on its behalf).
    subagent: bool,
    /// The spawning thread, when the source records it.
    parent_id: Option<String>,
}

/// Size and mtime of the cached file, and its metadata (`None` when the
/// first line is not JSON).
type CachedMeta = (IndexStamp, Option<SessionMeta>);

static SESSION_METAS: LazyLock<Mutex<HashMap<PathBuf, CachedMeta>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Session metadata from the first line, or `None` when that line cannot be
/// read as JSON. The collector checks for subagents and listing resolves
/// the id, cwd and title separately, possibly on other threads, so each
/// file's line is parsed once and re-read when its size or mtime changes.
fn session_meta(path: &Path) -> Option<SessionMeta> {
    let stamp = fs::metadata(path)
        .ok()
        .map(|m| (m.len(), m.modified().ok()));
    if let Some((cached_stamp, meta)) = SESSION_METAS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(path)
    {
        if *cached_stamp == stamp {
            return meta.clone();
        }
    }
    let meta = read_session_meta(path);
    SESSION_METAS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(path.to_path_buf(), (stamp, meta.clone()));
    meta
}

fn read_session_meta(path: &Path) -> Option<SessionMeta> {
    let file = fs::File::open(path).ok()?;
    let mut line = String::new();
    BufReader::new(file).read_line(&mut line).ok()?;
    let val = serde_json::from_str::<serde_json::Value>(&line).ok()?;
    let field = |pointer| {
        val.pointer(pointer)
            .and_then(|v| v.as_str())
            .map(str::to_string)
    };
    let subagent = val.pointer("/payload/source/subagent").is_some();
    Some(SessionMeta {
        id: field("/payload/id"),
        cwd: field("/payload/cwd"),
        history_base: field("/payload/history_base/thread_id").map(|thread_id| HistoryBase {
            thread_id,
            end_byte_offset: val
                .pointer("/payload/history_base/end_byte_offset")
                .and_then(|v| v.as_u64()),
        }),
        subagent,
        parent_id: field("/payload/source/subagent/thread_spawn/parent_thread_id")
            .filter(|id| !id.is_empty()),
    })
}

static COMPACTED: LazyLock<memchr::memmem::Finder<'static>> =
    LazyLock::new(|| memchr::memmem::Finder::new(b"\"compacted\""));

/// The last `compacted` record of `data`, with the offset just past its
/// line. Codex replaces everything before a compaction with the
/// `replacement_history` it stores, so only the last one still applies.
fn last_compaction(data: &[u8]) -> Option<(serde_json::Value, usize)> {
    let mut found = None;
    let mut from = 0;
    while let Some(offset) = COMPACTED.find(&data[from..]) {
        let hit = from + offset;
        let start = memchr::memrchr(b'\n', &data[..hit]).map_or(0, |p| p + 1);
        let end = memchr::memchr(b'\n', &data[hit..]).map_or(data.len(), |p| hit + p + 1);
        if let Ok(val) = serde_json::from_slice::<serde_json::Value>(&data[start..end]) {
            if val.get("type").and_then(|v| v.as_str()) == Some("compacted") {
                found = Some((val, end));
            }
        }
        from = end.max(hit + 1);
    }
    found
}

/// Messages of a fragment of a rollout file (the candidate lines a search
/// prefilter selected). A fragment cannot see the rest of the chain, so a
/// `compacted` line stays a fallback for the prompts the whole session would
/// have taken from the files before this one.
fn for_each_fragment_message(
    path: &Path,
    data: &[u8],
    visit: &mut dyn FnMut(Message) -> bool,
) {
    let snapshot = session_chain(path).broken_prefix;
    for line in data.split(|&b| b == b'\n') {
        if line.len() < 2
            || (RESPONSE_ITEM.find(line).is_none() && COMPACTED.find(line).is_none())
        {
            continue;
        }
        let Ok(val) = serde_json::from_slice::<serde_json::Value>(line) else {
            continue;
        };
        if val.get("type").and_then(|v| v.as_str()) == Some("compacted") {
            if snapshot && !visit_compaction_prompts(&val, visit) {
                return;
            }
        } else if !visit_message_value(&val, visit) {
            return;
        }
    }
}

/// Search texts of a fragment of a rollout file: each line contributes its
/// own content, including the prompts a `compacted` line carries when the
/// chain's oldest links are missing.
fn for_each_fragment_search_text(path: &Path, data: &[u8], visit: &mut dyn FnMut(&str) -> bool) {
    let snapshot = session_chain(path).broken_prefix;
    for line in data.split(|&b| b == b'\n') {
        if !may_hold_search_text(line) {
            continue;
        }
        let Ok(val) = serde_json::from_slice::<serde_json::Value>(line) else {
            continue;
        };
        let visited = if val.get("type").and_then(|v| v.as_str()) == Some("compacted") {
            !snapshot || visit_compaction_prompt_texts(&val, visit)
        } else {
            visit_search_value(&val, &mut |_, text| visit(text))
        };
        if !visited {
            return;
        }
    }
}

/// Whether `data` is the whole session file, rather than the fragment of one
/// that a search prefilter hands to `iter_search_texts_from_bytes` /
/// `iter_messages_from_bytes`.
fn is_whole_session(path: &Path, data: &[u8]) -> bool {
    fs::metadata(path).is_ok_and(|meta| meta.len() == data.len() as u64)
}

/// The id a rollout is known by in another file's `history_base.thread_id`:
/// the session id for the first file of a thread, the UUID appended to the
/// file name for one that continues it.
fn rollout_segment_id(file_name: &str) -> Option<String> {
    let stem = file_name.strip_suffix(".jsonl")?;
    let rest = RE_CODEX_ROLLOUT.captures(stem)?.get(1)?.as_str();
    Some(rest.rsplit('_').next().unwrap_or(rest).to_string())
}

/// Rollout files of one thread under a Codex home, keyed by segment id.
type SiblingIndex = HashMap<String, PathBuf>;

static SIBLINGS: LazyLock<Mutex<HashMap<(PathBuf, String), Arc<SiblingIndex>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// The rollout files of `session_id` under `home`, keyed by segment id. A
/// rolled thread keeps every file named after the session id, so one walk
/// of the sessions roots finds the whole chain.
fn sibling_rollouts(home: &Path, session_id: &str) -> Arc<SiblingIndex> {
    let key = (home.to_path_buf(), session_id.to_string());
    if let Some(index) = SIBLINGS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&key)
    {
        return index.clone();
    }
    let mut index = SiblingIndex::new();
    for dir in ["sessions", "archived_sessions"] {
        collect_rollouts(&home.join(dir), session_id, &mut index);
    }
    let index = Arc::new(index);
    SIBLINGS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(key, index.clone());
    index
}

fn collect_rollouts(dir: &Path, session_id: &str, index: &mut SiblingIndex) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_rollouts(&path, session_id, index);
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if !name.contains(session_id) {
            continue;
        }
        if let Some(segment) = rollout_segment_id(&name) {
            index.entry(segment).or_insert(path);
        }
    }
}

/// One logical session: the rollout files a thread was rolled into, oldest
/// first, and whether the oldest link of that chain is missing.
struct SessionChain {
    /// Rollout files oldest first, each with the byte prefix of it that the
    /// next file of the chain carries forward (`None` = the whole file).
    segments: Vec<(PathBuf, Option<u64>)>,
    /// Set when a `history_base` names a rollout file that cannot be
    /// resolved, so the records that file held survive only in the
    /// `replacement_history` of a compaction.
    broken_prefix: bool,
}

/// The rollout files this file continues from, oldest first, then the file
/// itself. A file whose thread was never rolled is a chain of one.
fn session_chain(path: &Path) -> SessionChain {
    let own = (path.to_path_buf(), None);
    let Some(meta) = session_meta(path) else {
        return SessionChain { segments: vec![own], broken_prefix: false };
    };
    if meta.history_base.is_none() {
        return SessionChain { segments: vec![own], broken_prefix: false };
    }
    let (Some(home), Some(session_id)) = (colocated_codex_home(path), meta.id.clone()) else {
        return SessionChain { segments: vec![own], broken_prefix: true };
    };
    let siblings = sibling_rollouts(home, &session_id);
    let mut seen: HashSet<PathBuf> = HashSet::new();
    seen.insert(path.to_path_buf());
    let mut current = path.to_path_buf();
    let mut broken = false;
    let mut ancestors: Vec<(PathBuf, Option<u64>)> = Vec::new();
    while let Some(base) = session_meta(&current).and_then(|meta| meta.history_base) {
        let Some(parent) = siblings.get(&base.thread_id) else {
            broken = true;
            break;
        };
        if !seen.insert(parent.clone()) {
            break;
        }
        ancestors.push((parent.clone(), base.end_byte_offset));
        current = parent.clone();
    }
    ancestors.reverse();
    ancestors.push(own);
    SessionChain {
        segments: ancestors,
        broken_prefix: broken,
    }
}

/// Visit the bytes of every rollout file of `chain`, oldest first, truncated
/// to the prefix the next file of the chain carries forward so the records it
/// re-emits are not counted twice. `own` is the already-mapped content of the
/// newest file, so it is not mapped a second time. Returns `false` when
/// `visit` stopped the iteration.
fn for_each_chain_bytes(
    chain: &SessionChain,
    own: &[u8],
    visit: &mut dyn FnMut(&[u8]) -> bool,
) -> bool {
    let newest = chain.segments.len().saturating_sub(1);
    for (index, (file, limit)) in chain.segments.iter().enumerate() {
        if index == newest {
            return visit(own);
        }
        let Some(data) = mmap_file(file) else {
            continue;
        };
        let data = match limit {
            Some(limit) => &data[..(*limit as usize).min(data.len())],
            None => &data[..],
        };
        if !visit(data) {
            return false;
        }
    }
    true
}

/// The prompts of the last compaction of `data`, each with the
/// deduplication key of its record: what Codex keeps in place of the records
/// that came before that compaction.
fn compaction_fallback(data: &[u8]) -> Vec<(String, Message)> {
    let Some((record, _)) = last_compaction(data) else {
        return Vec::new();
    };
    let mut prompts = Vec::new();
    visit_compaction_messages_keyed(&record, &mut |id, message| {
        if message.role == MessageRole::User {
            prompts.push((message_key(id, &message), message));
        }
        true
    });
    prompts
}

/// The deduplication keys of the messages the real records of the chain
/// hold: the compaction fallback may only fill what they do not.
fn real_message_keys(chain: &SessionChain, own: &[u8]) -> HashSet<String> {
    let mut keys: HashSet<String> = HashSet::new();
    for_each_chain_bytes(chain, own, &mut |bytes| {
        for_each_message_keyed(bytes, &mut |id, message| {
            keys.insert(message_key(id, &message));
            true
        })
    });
    keys
}

/// Visit the prompts of the chain's compaction fallback that its real
/// records do not already hold. A chain with all of its oldest links
/// present has no fallback: its records are the conversation.
fn for_each_fallback_prompt(
    chain: &SessionChain,
    own: &[u8],
    visit: &mut dyn FnMut(&Message) -> bool,
) -> bool {
    if !chain.broken_prefix {
        return true;
    }
    let prompts = compaction_fallback(own);
    if prompts.is_empty() {
        return true;
    }
    let held = real_message_keys(chain, own);
    let mut emitted: HashSet<String> = HashSet::new();
    for (key, message) in prompts {
        if held.contains(&key) || !emitted.insert(key) {
            continue;
        }
        if !visit(&message) {
            return false;
        }
    }
    true
}

/// Prompts of the chain's compaction fallback that its real records do not
/// already hold, in the order the snapshot lists them.
fn surviving_fallback_prompts(chain: &SessionChain, own: &[u8]) -> Vec<Message> {
    if !chain.broken_prefix {
        return Vec::new();
    }
    let prompts = compaction_fallback(own);
    if prompts.is_empty() {
        return Vec::new();
    }
    // A prompt the real records still hold is not repeated from the
    // snapshot.
    let mut held: HashSet<String> = HashSet::new();
    for (_, message) in &prompts {
        held.insert(message.text.clone());
    }
    for_each_chain_bytes(chain, own, &mut |bytes| {
        for_each_search_text(bytes, &mut |text| {
            held.remove(text);
            true
        })
    });
    let mut emitted: HashSet<String> = HashSet::new();
    prompts
        .into_iter()
        .filter(|(_, message)| held.contains(&message.text) && emitted.insert(message.text.clone()))
        .map(|(_, message)| message)
        .collect()
}

/// Messages of a rollout as the logical session it carries: the records of
/// the rollout files it continues from (each cut where the next file took
/// over), then its own records. A compaction does not stand in for those
/// records — Codex keeps them in the file — so only the prompts a missing
/// ancestor file would have held are taken from it.
fn for_each_session_message(path: &Path, data: &[u8], visit: &mut dyn FnMut(Message) -> bool) {
    let chain = session_chain(path);
    if for_each_fallback_prompt(&chain, data, &mut |message| visit(message.clone())) {
        for_each_chain_bytes(&chain, data, &mut |bytes| for_each_message(bytes, visit));
    }
}

/// Messages of a rollout as the logical session it carries, newest first:
/// a windowed read stops as soon as it holds its window instead of reading
/// the files before it.
fn for_each_session_message_rev(path: &Path, data: &[u8], visit: &mut dyn FnMut(Message) -> bool) {
    let chain = session_chain(path);
    let newest = chain.segments.len().saturating_sub(1);
    let mut held: HashSet<String> = HashSet::new();
    for (index, (file, limit)) in chain.segments.iter().enumerate().rev() {
        let mapped;
        let bytes: &[u8] = if index == newest {
            data
        } else {
            let Some(data) = mmap_file(file) else {
                continue;
            };
            mapped = data;
            match limit {
                Some(limit) => &mapped[..(*limit as usize).min(mapped.len())],
                None => &mapped[..],
            }
        };
        let complete = for_each_message_rev(bytes, &mut |id, message| {
            held.insert(message_key(id, &message));
            visit(message)
        });
        if !complete {
            return;
        }
    }
    // The fallback sits at the front of the session, so it comes last here.
    if !chain.broken_prefix {
        return;
    }
    let mut emitted: HashSet<String> = HashSet::new();
    let mut keep: Vec<Message> = Vec::new();
    for (key, message) in compaction_fallback(data) {
        if held.contains(&key) || !emitted.insert(key) {
            continue;
        }
        keep.push(message);
    }
    for message in keep.into_iter().rev() {
        if !visit(message) {
            return;
        }
    }
}

/// Search texts of a rollout as the logical session it carries.
fn for_each_session_search_text(path: &Path, data: &[u8], visit: &mut dyn FnMut(&str) -> bool) {
    let chain = session_chain(path);
    for message in surviving_fallback_prompts(&chain, data) {
        if !visit(&message.text) {
            return;
        }
    }
    for_each_chain_bytes(&chain, data, &mut |bytes| for_each_search_text(bytes, visit));
}

/// Searchable records of a rollout as the logical session it carries.
fn for_each_session_search_record(path: &Path, data: &[u8], visit: &mut RecordVisitor<'_>) {
    let chain = session_chain(path);
    let prompts = surviving_fallback_prompts(&chain, data);
    if !prompts.is_empty()
        && !visit.record(|emit| prompts.iter().all(|message| emit(K::User, &message.text)))
    {
        return;
    }
    let mut segment = |bytes: &[u8]| {
        super::common::for_each_jsonl_value_bytes(bytes, |val| {
            visit.record(|emit| visit_search_value(val, emit))
        })
    };
    for_each_chain_bytes(&chain, data, &mut segment);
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
            ".codex/archived_sessions/**/*.jsonl",
        ]
    }

    fn path_markers(&self) -> &'static [&'static str] {
        &["/.codex/"]
    }

    fn iter_messages(&self, path: &Path, visit: &mut dyn FnMut(Message) -> bool) {
        if let Some(data) = mmap_file(path) {
            for_each_session_message(path, &data, visit);
        }
    }

    fn for_each_message_backwards(
        &self,
        path: &Path,
        visit: &mut dyn FnMut(Message) -> bool,
    ) -> bool {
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
            for_each_session_message(path, data, visit);
        } else {
            for_each_fragment_message(path, data, visit);
        }
    }

    fn iter_search_records(&self, path: &Path, visit: &mut RecordVisitor<'_>) {
        if let Some(data) = mmap_file(path) {
            for_each_session_search_record(path, &data, visit);
        }
    }

    fn iter_search_texts(&self, path: &Path, visit: &mut dyn FnMut(&str) -> bool) {
        if let Some(mmap) = mmap_file(path) {
            for_each_session_search_text(path, &mmap, visit);
        }
    }

    fn iter_search_texts_from_bytes(
        &self,
        path: &Path,
        data: &[u8],
        visit: &mut dyn FnMut(&str) -> bool,
    ) {
        if is_whole_session(path, data) {
            for_each_session_search_text(path, data, visit);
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

        let stem = path.file_stem()?.to_string_lossy();
        RE_CODEX_ROLLOUT
            .captures(&stem)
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

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "01900004-0000-7000-8000-000000000004";

    fn write_session(codex_home: &Path, subdir: &str) -> PathBuf {
        let dir = codex_home.join(subdir).join("2026/09/27");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("rollout-2026-09-27T10-00-00-{ID}.jsonl"));
        let meta =
            format!(r#"{{"type":"session_meta","payload":{{"id":"{ID}","cwd":"/tmp/proj"}}}}"#);
        fs::write(&path, format!("{meta}\n")).unwrap();
        path
    }

    fn write_index(codex_home: &Path, lines: &[(&str, &str)]) {
        let body: String = lines
            .iter()
            .map(|(id, name)| format!(r#"{{"id":"{id}","thread_name":"{name}"}}"#) + "\n")
            .collect();
        fs::write(codex_home.join("session_index.jsonl"), body).unwrap();
    }

    #[test]
    fn title_uses_latest_rename() {
        let tmp = tempfile::tempdir().unwrap();
        let session = write_session(tmp.path(), "sessions");
        write_index(
            tmp.path(),
            &[
                (ID, "first name"),
                ("other-id", "unrelated"),
                (ID, "renamed"),
                ("other-id", "unrelated again"),
            ],
        );
        assert_eq!(
            PLUGIN.resolve_title(&session, Path::new("/nonexistent")),
            Some("renamed".to_string())
        );
    }

    #[test]
    fn title_reads_index_next_to_custom_codex_home() {
        // A CODEX_HOME-style directory that is not `~/.codex`.
        let tmp = tempfile::tempdir().unwrap();
        let codex_home = tmp.path().join("my-codex");
        let session = write_session(&codex_home, "archived_sessions");
        write_index(&codex_home, &[(ID, "archived title")]);
        assert_eq!(
            PLUGIN.resolve_title(&session, tmp.path()),
            Some("archived title".to_string())
        );
    }

    #[test]
    fn title_falls_back_when_colocated_index_is_missing() {
        // e.g. an `extra_patterns` archive of session files without an index
        let tmp = tempfile::tempdir().unwrap();
        let session = write_session(&tmp.path().join("archive"), "sessions");
        let configured = tmp.path().join("codex-home");
        fs::create_dir_all(&configured).unwrap();
        write_index(&configured, &[(ID, "from configured base")]);
        assert_eq!(
            latest_thread_name_in(&session, ID, Some(&configured)),
            Some("from configured base".to_string())
        );
    }

    #[test]
    fn title_reflects_a_rename_after_the_index_was_cached() {
        let tmp = tempfile::tempdir().unwrap();
        let session = write_session(tmp.path(), "sessions");
        write_index(tmp.path(), &[(ID, "before")]);
        let home = Path::new("/nonexistent");
        assert_eq!(
            PLUGIN.resolve_title(&session, home),
            Some("before".to_string())
        );
        write_index(tmp.path(), &[(ID, "before"), (ID, "after rename")]);
        assert_eq!(
            PLUGIN.resolve_title(&session, home),
            Some("after rename".to_string())
        );
    }

    #[test]
    fn title_ignores_lines_that_only_mention_the_id() {
        let tmp = tempfile::tempdir().unwrap();
        let session = write_session(tmp.path(), "sessions");
        write_index(tmp.path(), &[(ID, "real"), ("other-id", ID)]);
        assert_eq!(
            PLUGIN.resolve_title(&session, Path::new("/nonexistent")),
            Some("real".to_string())
        );
    }

    #[test]
    fn archived_sessions_keep_their_resume_id() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let active = write_session(&home.join(".codex"), "sessions");
        let archived = write_session(&home.join(".codex"), "archived_sessions");
        assert!(!PLUGIN.is_archived(&active));
        assert!(PLUGIN.is_archived(&archived));
        assert_eq!(
            PLUGIN.resolve_resume_id(&archived, home).as_deref(),
            Some(ID)
        );
        assert_eq!(
            PLUGIN.resume_args(&archived, home),
            Some(vec![
                "codex".to_string(),
                "resume".to_string(),
                ID.to_string()
            ])
        );
    }

    #[cfg(unix)]
    #[test]
    fn running_in_maps_held_lock_files_to_threads() {
        let dir = tempfile::tempdir().unwrap();
        let held = dir.path().join("0199-held.lock");
        let free = dir.path().join("0199-free.lock");
        let coord = dir.path().join(".coordination.lock");
        for p in [&held, &free, &coord] {
            fs::write(p, "").unwrap();
        }
        let mut holders = HashMap::new();
        holders.insert(super::super::common::file_lock_key(&held).unwrap(), 4242);
        holders.insert(super::super::common::file_lock_key(&coord).unwrap(), 4243);
        assert_eq!(
            running_in(dir.path(), &holders),
            vec![("0199-held".to_string(), Some(4242))]
        );
        assert!(running_in(dir.path(), &HashMap::new()).is_empty());
    }

    const ROLLOUT: &str = concat!(
        r#"{"type":"session_meta","payload":{"id":"x","cwd":"/tmp/p","base_instructions":{"text":"user assistant"}}}"#,
        "\n",
        r#"{"type":"event_msg","payload":{"type":"user_message","message":"not a response item"}}"#,
        "\n",
        r#"{"type":"response_item","payload":{"type":"message","role":"developer","content":[{"type":"input_text","text":"rules"}]}}"#,
        "\n",
        r#"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"<environment_context>"}]}}"#,
        "\n",
        r##"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"# AGENTS.md instructions"}]}}"##,
        "\n",
        r#"{"type": "response_item", "payload": {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "fix the bug"}]}}"#,
        "\n",
        r#"{"type":"response_item","payload":{"type":"function_call","name":"shell","arguments":"{\"role\":\"user\"}"}}"#,
        "\n",
        r#"{"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"done"}]}}"#,
        "\n",
    );

    fn collect(visit_all: impl FnOnce(&mut dyn FnMut(Message) -> bool)) -> Vec<Message> {
        let mut messages = Vec::new();
        visit_all(&mut |m| {
            messages.push(m);
            true
        });
        messages
    }

    #[test]
    fn messages_skip_non_message_lines_and_injected_prompts() {
        let messages = collect(|visit| {
            for_each_message(ROLLOUT.as_bytes(), visit);
        });
        assert_eq!(
            messages,
            vec![
                Message::user("fix the bug".to_string()),
                Message::assistant("done".to_string()),
            ]
        );
    }

    #[test]
    fn messages_from_file_and_bytes_agree() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("rollout.jsonl");
        fs::write(&path, ROLLOUT).unwrap();
        let from_file = collect(|visit| PLUGIN.iter_messages(&path, visit));
        let from_bytes =
            collect(|visit| PLUGIN.iter_messages_from_bytes(&path, ROLLOUT.as_bytes(), visit));
        assert_eq!(from_file, from_bytes);
        assert_eq!(from_file.len(), 2);
    }

    #[test]
    fn session_meta_is_reread_when_the_file_changes() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("rollout.jsonl");
        fs::write(&path, ROLLOUT).unwrap();
        assert_eq!(
            PLUGIN.resolve_cwd(&path, tmp.path()).as_deref(),
            Some("/tmp/p")
        );
        assert_eq!(
            PLUGIN.resolve_resume_id(&path, tmp.path()).as_deref(),
            Some("x")
        );

        fs::write(
            &path,
            r#"{"type":"session_meta","payload":{"id":"y","cwd":"/tmp/q"}}"#.to_string() + "\n",
        )
        .unwrap();
        let later = SystemTime::now() + std::time::Duration::from_secs(60);
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(later)
            .unwrap();
        assert_eq!(
            PLUGIN.resolve_cwd(&path, tmp.path()).as_deref(),
            Some("/tmp/q")
        );
        assert_eq!(
            PLUGIN.resolve_resume_id(&path, tmp.path()).as_deref(),
            Some("y")
        );
    }

    #[test]
    fn session_meta_is_reread_when_only_the_size_changes() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("rollout.jsonl");
        let fixed = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_800_000_000);
        let write = |body: &str| {
            fs::write(&path, body).unwrap();
            fs::File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(fixed)
                .unwrap();
        };
        write("{\"payload\":{\"id\":\"a\"}}\n");
        assert_eq!(
            PLUGIN.resolve_resume_id(&path, tmp.path()).as_deref(),
            Some("a")
        );
        write("{\"payload\":{\"id\":\"longer\"}}\n");
        assert_eq!(
            PLUGIN.resolve_resume_id(&path, tmp.path()).as_deref(),
            Some("longer")
        );
    }

    #[test]
    fn fields_are_read_independently_like_json_pointers() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp
            .path()
            .join(format!("rollout-2026-09-27T10-00-00-{ID}.jsonl"));
        fs::write(&path, "{\"payload\":{\"id\":123,\"cwd\":\"/tmp/p\"}}\n").unwrap();
        assert_eq!(
            PLUGIN.resolve_cwd(&path, tmp.path()).as_deref(),
            Some("/tmp/p")
        );
        // A readable line without a string id falls back to the file name.
        assert_eq!(
            PLUGIN.resolve_resume_id(&path, tmp.path()).as_deref(),
            Some(ID)
        );

        fs::write(
            &path,
            "{\"payload\":{\"id\":\"real\",\"cwd\":1,\"cwd\":\"/tmp/q\"}}\n",
        )
        .unwrap();
        let later = SystemTime::now() + std::time::Duration::from_secs(120);
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(later)
            .unwrap();
        assert_eq!(
            PLUGIN.resolve_resume_id(&path, tmp.path()).as_deref(),
            Some("real")
        );
        assert_eq!(
            PLUGIN.resolve_cwd(&path, tmp.path()).as_deref(),
            Some("/tmp/q")
        );
    }

    #[test]
    fn unreadable_first_line_has_no_resume_id() {
        let tmp = tempfile::tempdir().unwrap();
        for body in ["", "{broken\n"] {
            let path = tmp
                .path()
                .join(format!("rollout-2026-09-27T10-00-00-{ID}.jsonl"));
            fs::write(&path, body).unwrap();
            let later = SystemTime::now() + std::time::Duration::from_secs(body.len() as u64 + 1);
            fs::File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(later)
                .unwrap();
            assert_eq!(PLUGIN.resolve_resume_id(&path, tmp.path()), None);
            assert_eq!(PLUGIN.resolve_cwd(&path, tmp.path()), None);
        }
    }
}
