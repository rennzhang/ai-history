//! Traverse the rollout segments of a single logical Codex thread.
use super::*;
use crate::agents::common::visit_jsonl_candidates;
use crate::agents::{CandidateLine, CandidateText};
use rayon::prelude::*;
use std::collections::HashSet;
use std::sync::{Arc, Mutex};

pub(super) static COMPACTED: LazyLock<memchr::memmem::Finder<'static>> =
    LazyLock::new(|| memchr::memmem::Finder::new(b"\"compacted\""));

/// Only the latest compaction contributes replacement history.
fn last_compaction(data: &[u8]) -> Option<serde_json::Value> {
    data.split(|&b| b == b'\n').rev().find_map(|line| {
        if COMPACTED.find(line).is_none() && memchr::memmem::find(line, br"\u").is_none() {
            return None;
        }
        let value = serde_json::from_slice::<serde_json::Value>(line).ok()?;
        (value.get("type")?.as_str()? == "compacted").then_some(value)
    })
}

/// Messages of a fragment of a rollout file (the candidate lines a search
/// prefilter selected). A fragment cannot see the rest of the chain, so a
/// `compacted` line stays a fallback for the prompts the whole session would
/// have taken from the files before this one.
pub(super) fn for_each_fragment_message(
    path: &Path,
    data: &[u8],
    visit: &mut dyn FnMut(Message) -> bool,
) {
    let snapshot = session_chain(path).broken_prefix;
    for line in data.split(|&b| b == b'\n') {
        if !may_hold_search_text(line) {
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
pub(super) fn for_each_fragment_search_text(
    path: &Path,
    data: &[u8],
    visit: &mut dyn FnMut(&str) -> bool,
) {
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
pub(super) fn is_whole_session(path: &Path, data: &[u8]) -> bool {
    fs::metadata(path).is_ok_and(|meta| meta.len() == data.len() as u64)
}

pub(super) fn rollout_stem(name: &str) -> Option<&str> {
    name.strip_suffix(".zst")
        .unwrap_or(name)
        .strip_suffix(".jsonl")
}

/// The id a rollout is known by in another file's `history_base.thread_id`:
/// the session id for the first file of a thread, the UUID appended to the
/// file name for one that continues it.
fn rollout_segment_id(file_name: &str) -> Option<String> {
    let stem = rollout_stem(file_name)?;
    let rest = RE_CODEX_ROLLOUT.captures(stem)?.get(1)?.as_str();
    Some(rest.rsplit('_').next().unwrap_or(rest).to_string())
}

/// Rollout files of one thread under a Codex home, keyed by segment id.
type SiblingIndex = HashMap<String, PathBuf>;

type SiblingCache = HashMap<(PathBuf, String), Arc<SiblingIndex>>;

static SIBLINGS: LazyLock<Mutex<SiblingCache>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// The rollout files of `session_id` under `home`, keyed by segment id. A
/// rolled thread keeps every file named after the session id, so one walk
/// of the sessions roots finds the whole chain.
fn sibling_rollouts(home: &Path, session_id: &str) -> Arc<SiblingIndex> {
    let key = (home.to_path_buf(), session_id.to_string());
    if let Some(index) = SIBLINGS.lock().unwrap_or_else(|e| e.into_inner()).get(&key) {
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
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            collect_rollouts(&path, session_id, index);
            continue;
        }
        if !kind.is_file() {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if !name.contains(session_id) {
            continue;
        }
        let Some(segment) = rollout_segment_id(&name) else {
            continue;
        };
        let Some(meta) = session_meta(&path) else {
            continue;
        };
        if meta.id.as_deref().is_some_and(|id| id != session_id) {
            continue;
        }
        if index
            .get(&segment)
            .is_none_or(|other| prefer_segment(&path, other))
        {
            index.insert(segment, path);
        }
    }
}

/// Match the collector's choice even when a plain file has only its header.
fn prefer_segment(candidate: &Path, current: &Path) -> bool {
    match (
        compressed::is_rollout(candidate),
        compressed::is_rollout(current),
    ) {
        (true, false) => compressed::prefer_packed(current, candidate),
        (false, true) => !compressed::prefer_packed(candidate, current),
        _ => {
            let modified = |path: &Path| fs::metadata(path).and_then(|m| m.modified()).ok();
            (modified(candidate), candidate) > (modified(current), current)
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
        return SessionChain {
            segments: vec![own],
            broken_prefix: false,
        };
    };
    if meta.history_base.is_none() {
        return SessionChain {
            segments: vec![own],
            broken_prefix: false,
        };
    }
    let (Some(home), Some(session_id)) = (colocated_codex_home(path), meta.id.clone()) else {
        return SessionChain {
            segments: vec![own],
            broken_prefix: true,
        };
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

pub(super) fn has_compressed_segment(path: &Path) -> bool {
    compressed::is_rollout(path)
        || session_chain(path)
            .segments
            .iter()
            .any(|(file, _)| compressed::is_rollout(file))
}

pub(super) fn segment_depth(path: &Path) -> usize {
    let chain = session_chain(path);
    chain.segments.len() - 1 + usize::from(chain.broken_prefix)
}

/// Each chunk ends on a JSONL boundary or the byte offset named by the
/// following segment. Only the already mapped newest segment can be reused.
fn visit_segment(
    path: &Path,
    limit: Option<u64>,
    preloaded: Option<&[u8]>,
    visit: &mut dyn FnMut(&[u8]) -> bool,
) -> bool {
    if let Some(bytes) = preloaded {
        return visit(bytes);
    }
    if compressed::is_rollout(path) {
        return compressed::visit_lines(path, limit, visit).unwrap_or_else(|error| {
            compressed::warn(&error);
            true
        });
    }
    let Some(data) = mmap_file(path) else {
        return true;
    };
    let end = limit.unwrap_or(u64::MAX).min(data.len() as u64) as usize;
    visit(&data[..end])
}

fn for_each_chain_bytes(
    chain: &SessionChain,
    own: Option<&[u8]>,
    visit: &mut dyn FnMut(&[u8]) -> bool,
) -> bool {
    let newest = chain.segments.len() - 1;
    for (index, (file, limit)) in chain.segments.iter().enumerate() {
        let preloaded = if index == newest { own } else { None };
        if !visit_segment(file, *limit, preloaded, visit) {
            return false;
        }
    }
    true
}

/// Only the newest compaction in the current segment contributes fallback
/// prompts. A compressed file can span many chunks.
fn compaction_fallback(chain: &SessionChain, own: Option<&[u8]>) -> Vec<(String, Message)> {
    let mut last = None;
    let (path, _) = chain
        .segments
        .last()
        .expect("a chain includes its own rollout");
    visit_segment(path, None, own, &mut |bytes| {
        if let Some(record) = last_compaction(bytes) {
            last = Some(record);
        }
        true
    });
    let Some(record) = last else {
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

/// Only retain keys from the snapshot. An arbitrarily long stream of
/// actual messages must not grow the fallback set.
fn for_each_fallback_prompt(
    chain: &SessionChain,
    own: Option<&[u8]>,
    visit: &mut dyn FnMut(Message) -> bool,
) -> bool {
    if !chain.broken_prefix {
        return true;
    }
    let prompts = compaction_fallback(chain, own);
    if prompts.is_empty() {
        return true;
    }
    let mut missing: HashSet<_> = prompts.iter().map(|(key, _)| key.clone()).collect();
    for_each_chain_bytes(chain, own, &mut |bytes| {
        for_each_message_keyed(bytes, &mut |id, message| {
            missing.remove(&message_key(id, &message));
            !missing.is_empty()
        })
    });
    prompts
        .into_iter()
        .all(|(key, message)| !missing.remove(&key) || visit(message))
}

/// Prompts of the chain's compaction fallback that its real records do not
/// already hold, in the order the snapshot lists them.
fn surviving_fallback_prompts(chain: &SessionChain, own: Option<&[u8]>) -> Vec<Message> {
    let mut prompts = Vec::new();
    for_each_fallback_prompt(chain, own, &mut |message| {
        prompts.push(message);
        true
    });
    prompts
}

/// Messages of a rollout as the logical session it carries: the records of
/// the rollout files it continues from (each cut where the next file took
/// over), then its own records. A compaction does not stand in for those
/// records — Codex keeps them in the file — so only the prompts a missing
/// ancestor file would have held are taken from it.
pub(super) fn for_each_session_message(
    path: &Path,
    data: Option<&[u8]>,
    visit: &mut dyn FnMut(Message) -> bool,
) {
    let chain = session_chain(path);
    if for_each_fallback_prompt(&chain, data, visit) {
        for_each_chain_bytes(&chain, data, &mut |bytes| for_each_message(bytes, visit));
    }
}

/// Messages of a rollout as the logical session it carries, newest first:
/// a windowed read stops as soon as it holds its window instead of reading
/// the files before it.
pub(super) fn for_each_session_message_rev(
    path: &Path,
    data: &[u8],
    visit: &mut dyn FnMut(Message) -> bool,
) {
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
            if chain.broken_prefix {
                held.insert(message_key(id, &message));
            }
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
    for (key, message) in compaction_fallback(&chain, Some(data)) {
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
pub(super) fn for_each_session_search_text(
    path: &Path,
    data: Option<&[u8]>,
    visit: &mut dyn FnMut(&str) -> bool,
) {
    let chain = session_chain(path);
    if !for_each_fallback_prompt(&chain, data, &mut |message| visit(&message.text)) {
        return;
    }
    for_each_chain_bytes(&chain, data, &mut |bytes| {
        visit_jsonl_candidates(bytes, may_hold_search_text, |val| {
            visit_search_value(val, &mut |_, text| visit(text))
        })
    });
}

/// An existence check is independent of traversal order. Resolve the exact
/// segment boundaries and deduplicate missing prompts before parallel reads.
/// Only the subsequent record pass computes positions, in source order.
pub(super) fn matches_candidates(
    path: &Path,
    candidate: &CandidateLine<'_>,
    matches: &CandidateText<'_>,
) -> bool {
    let chain = session_chain(path);
    if !for_each_fallback_prompt(&chain, None, &mut |message| {
        !matches(K::User, &message.text)
    }) {
        return true;
    }
    let matching_segment = |(file, limit): &(PathBuf, Option<u64>)| {
        !visit_segment(file, *limit, None, &mut |bytes| {
            visit_jsonl_candidates(bytes, candidate, |val| {
                visit_search_value(val, &mut |kind, text| !matches(kind, text))
            })
        })
    };
    if let [only] = chain.segments.as_slice() {
        return matching_segment(only);
    }
    chain.segments.par_iter().any(matching_segment)
}

/// Searchable records of a rollout as the logical session it carries.
pub(super) fn for_each_session_search_record(
    path: &Path,
    data: Option<&[u8]>,
    visit: &mut RecordVisitor<'_>,
) {
    let chain = session_chain(path);
    let prompts = surviving_fallback_prompts(&chain, data);
    if !prompts.is_empty()
        && !visit.record(|emit| prompts.iter().all(|message| emit(K::User, &message.text)))
    {
        return;
    }
    let mut segment = |bytes: &[u8]| {
        visit_jsonl_candidates(bytes, may_hold_search_text, |val| {
            visit.record(|emit| visit_search_value(val, emit))
        })
    };
    for_each_chain_bytes(&chain, data, &mut segment);
}
