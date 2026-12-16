//! Rollout headers and per-home thread names.
use super::{colocated_codex_home, compressed};
use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::SystemTime;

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
    if let Some((cached_stamp, index)) = cache.get(index_path)
        && *cached_stamp == stamp
    {
        return index.clone();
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
        if let (Some(id), Some(name)) = (id, name)
            && !name.is_empty()
        {
            names.insert(id.to_string(), name.to_string());
        }
    }
    names
}

/// Latest thread name of `session_id`: from the index next to the session
/// file, then from the configured Codex base (`CODEX_HOME` or `~/.codex`).
pub(super) fn latest_thread_name(path: &Path, session_id: &str) -> Option<String> {
    static CONFIGURED_BASE: LazyLock<Option<PathBuf>> =
        LazyLock::new(|| crate::config::resolve_agent_base("codex"));
    latest_thread_name_in(path, session_id, CONFIGURED_BASE.as_deref())
}

pub(super) fn latest_thread_name_in(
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

/// The `history_base` of a rollout: the thread id of the rollout file this
/// one continues from, and the byte prefix of that file it carries forward.
#[derive(Clone)]
pub(super) struct HistoryBase {
    pub(super) thread_id: String,
    pub(super) end_byte_offset: Option<u64>,
}

/// The `session_meta` fields ai-history reads from the first line of a rollout.
/// Each string field is `None` unless it is a JSON string.
#[derive(Clone)]
pub(super) struct SessionMeta {
    pub(super) id: Option<String>,
    pub(super) cwd: Option<String>,
    /// Set when the file continues an earlier rollout of the same thread
    /// (Codex rolls a long session into a new file, recording where it
    /// picked up in `history_base`).
    pub(super) history_base: Option<HistoryBase>,
    /// `source` names a subagent (a thread another thread spawned, or a
    /// review run on its behalf).
    pub(super) subagent: bool,
    /// The spawning thread, when the source records it.
    pub(super) parent_id: Option<String>,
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
pub(super) fn session_meta(path: &Path) -> Option<SessionMeta> {
    let stamp = fs::metadata(path)
        .ok()
        .map(|m| (m.len(), m.modified().ok()));
    if let Some((cached_stamp, meta)) = SESSION_METAS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(path)
        && *cached_stamp == stamp
    {
        return meta.clone();
    }
    let meta = read_session_meta(path);
    SESSION_METAS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(path.to_path_buf(), (stamp, meta.clone()));
    meta
}

fn read_session_meta(path: &Path) -> Option<SessionMeta> {
    let line = if compressed::is_rollout(path) {
        compressed::first_line(path)
            .inspect_err(compressed::warn)
            .ok()?
    } else {
        let mut line = Vec::new();
        BufReader::new(fs::File::open(path).ok()?)
            .read_until(b'\n', &mut line)
            .ok()?;
        line
    };
    let val = serde_json::from_slice::<serde_json::Value>(&line).ok()?;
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
