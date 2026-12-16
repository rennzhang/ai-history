//! Bounded, in-memory streaming of Codex JSONL across concatenated Zstd frames.
use std::cell::Cell;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::Path;
use std::sync::{Condvar, Mutex};

use zstd::stream::read::Decoder;

const WINDOW_LOG_MAX: u32 = 24; // 16 MiB decoder window
const MAX_HEADER: u64 = 16 << 20;
const MAX_LINE: u64 = 64 << 20;
const MAX_STREAM: u64 = 64 << 30;
const MAX_RAW_REGEX: u64 = 128 << 20;

pub(super) fn is_rollout(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|s| s.as_encoded_bytes().ends_with(b".jsonl.zst"))
}

/// Prefer the plain file unless it is still waiting for its first
/// conversation record and the compressed copy has one.
pub(crate) fn prefer_packed(plain: &Path, packed: &Path) -> bool {
    let has_content = |line: &[u8]| {
        if !super::may_hold_search_text(line) {
            return false;
        }
        serde_json::from_slice::<serde_json::Value>(line).is_ok_and(|record| {
            // Host instructions and environment metadata are response items
            // too. Count only records that can contribute visible content.
            match record["type"].as_str() {
                Some("compacted") => !super::visit_compaction_prompts(&record, &mut |_| false),
                _ => !super::visit_search_value(&record, &mut |_, text| text.trim().is_empty()),
            }
        })
    };
    if super::mmap_file(plain).is_some_and(|data| data.split(|b| *b == b'\n').any(has_content)) {
        return false;
    }
    match visit_lines(packed, None, &mut |line| !has_content(line)) {
        Ok(complete) => !complete,
        Err(error) => {
            warn(&error);
            false
        }
    }
}

// Rayon can run many simultaneous searches. Don't allocate one large window
// and line buffer for every core. No permit is held while resolving ancestors.
static ACTIVE: Mutex<usize> = Mutex::new(0);
static AVAILABLE: Condvar = Condvar::new();

// Streaming records use one slot. Header reads and whole-file regexes
// retain their four-reader cap even when a query can use eight decoders.
struct Permit(usize);

impl Permit {
    fn acquire(slots: usize) -> Self {
        let n = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
        let mut n = AVAILABLE
            .wait_while(n, |n| *n + slots > 8)
            .unwrap_or_else(|e| e.into_inner());
        *n += slots;
        Self(slots)
    }
}

impl Drop for Permit {
    fn drop(&mut self) {
        *ACTIVE.lock().unwrap_or_else(|e| e.into_inner()) -= self.0;
        AVAILABLE.notify_all();
    }
}

fn open(path: &Path) -> io::Result<impl Read> {
    let mut decoder = Decoder::new(File::open(path)?)?;
    decoder.window_log_max(WINDOW_LOG_MAX)?;
    Ok(decoder)
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn read_line(reader: &mut impl BufRead, line: &mut Vec<u8>, limit: u64) -> io::Result<usize> {
    line.clear();
    let read = reader.take(limit + 1).read_until(b'\n', line)?;
    if read as u64 > limit {
        return Err(invalid("Codex JSONL record exceeds the decoding limit"));
    }
    Ok(read)
}

pub(super) fn first_line(path: &Path) -> io::Result<Vec<u8>> {
    let _permit = Permit::acquire(2);
    let mut line = Vec::new();
    read_line(&mut BufReader::new(open(path)?), &mut line, MAX_HEADER)?;
    Ok(line)
}

/// The offset in history_base counts decoded bytes, including original line
/// endings. The decoder can cross a frame boundary in the middle of a character.
pub(super) fn visit_lines(
    path: &Path,
    prefix: Option<u64>,
    visit: &mut dyn FnMut(&[u8]) -> bool,
) -> io::Result<bool> {
    let _permit = Permit::acquire(1);
    let limit = prefix.unwrap_or(u64::MAX).min(MAX_STREAM + 1);
    // One full Zstd block. Most records can be borrowed directly, including
    // their line ending. Only records split across blocks need a copy.
    let mut reader = BufReader::with_capacity(128 << 10, open(path)?.take(limit));
    let mut line = Vec::new();
    let mut total = 0;
    loop {
        let block = reader.fill_buf()?;
        if block.is_empty() {
            return Ok(true);
        }
        let (record, consumed) = if let Some(end) = memchr::memchr(b'\n', block) {
            (&block[..=end], end + 1)
        } else {
            read_line(&mut reader, &mut line, MAX_LINE)?;
            (line.as_slice(), 0)
        };
        total += record.len() as u64;
        if total > MAX_STREAM {
            return Err(invalid("Codex rollout exceeds the decoding limit"));
        }
        if !visit(record) {
            return Ok(false);
        }
        reader.consume(consumed);
        if line.capacity() > 1 << 20 {
            line = Vec::new();
        }
    }
}

pub(crate) fn write_raw(path: &Path, output: &mut dyn Write) -> io::Result<()> {
    let _permit = Permit::acquire(2);
    let mut decoder = open(path)?;
    io::copy(&mut decoder.by_ref().take(MAX_STREAM), output)?;
    if decoder.read(&mut [0])? != 0 {
        return Err(invalid("Codex rollout exceeds the decoding limit"));
    }
    Ok(())
}

/// Anchors and matches across newlines need one contiguous haystack.
pub(crate) fn match_raw(path: &Path, re: &regex::bytes::Regex) -> io::Result<Option<String>> {
    let mut found = None;
    let mut check = |bytes: &[u8]| {
        found = re
            .find(bytes)
            .map(|m| crate::resolver::extract_context_from_bytes(bytes, m.start(), m.end(), 30));
        found.is_none()
    };
    if raw_matches_lie_within_lines(re.as_str()) {
        visit_lines(path, None, &mut check)?;
    } else {
        let _permit = Permit::acquire(2);
        let mut bytes = Vec::new();
        let mut decoder = open(path)?;
        decoder
            .by_ref()
            .take(MAX_RAW_REGEX)
            .read_to_end(&mut bytes)?;
        if decoder.read(&mut [0])? != 0 {
            return Err(invalid(
                "multiline raw search exceeds 128 MiB of decoded text",
            ));
        }
        check(&bytes);
    }
    Ok(found)
}

// Agent visitors can stop early but have no error return. A selected read
// must surface a decoder failure before printing a partial transcript. Scope
// the first error to this synchronous read; parallel scans warn independently.
thread_local! {
    static READ_STATUS: Cell<Option<Result<(), String>>> = const { Cell::new(None) };
}

pub(crate) fn checked_read<T>(read: impl FnOnce() -> T) -> Result<T, String> {
    let previous = READ_STATUS.replace(Some(Ok(())));
    let value = read();
    READ_STATUS
        .replace(previous)
        .expect("active read")
        .map(|()| value)
}

pub(crate) fn warn(error: &io::Error) {
    let message = format!("Incomplete compressed Codex session: {error}");
    match READ_STATUS.take() {
        Some(status) => READ_STATUS.set(Some(status.and(Err(message)))),
        None => eprintln!("warning: {message}"),
    }
}

/// Bound the messages kept for formatting independently of the much larger
/// stream limit. Include per-message overhead, even for empty messages.
pub(crate) fn within_budget(retained: usize) -> bool {
    if retained > 128 << 20 {
        warn(&invalid(
            "selected messages exceed 128 MiB; request a smaller window",
        ));
        return false;
    }
    true
}

// A line boundary must never act as the start or end of the whole file.
// Inspect the compiled pattern's syntax, including its case/Unicode flags.
fn raw_matches_lie_within_lines(pattern: &str) -> bool {
    use regex_syntax::hir::{Class, Hir, HirKind};

    fn within_line(expr: &Hir) -> bool {
        match expr.kind() {
            HirKind::Look(_) => false,
            HirKind::Literal(literal) => !literal.0.contains(&b'\n'),
            HirKind::Class(Class::Unicode(class)) => class
                .ranges()
                .iter()
                .all(|r| !(r.start()..=r.end()).contains(&'\n')),
            HirKind::Class(Class::Bytes(class)) => class
                .ranges()
                .iter()
                .all(|r| !(r.start()..=r.end()).contains(&b'\n')),
            _ => expr.kind().subs().iter().all(within_line),
        }
    }

    regex_syntax::ParserBuilder::new()
        .utf8(false)
        .build()
        .parse(pattern)
        .is_ok_and(|expr| within_line(&expr))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn only_independent_raw_matches_can_stream_line_by_line() {
        assert!(raw_matches_lie_within_lines("(?iu)needle.*suffix"));
        assert!(!raw_matches_lie_within_lines("(?iu)^needle"));
        assert!(!raw_matches_lie_within_lines(r"(?iu)a\s+b"));
        assert!(!raw_matches_lie_within_lines(r"(?s)a.*b"));
    }

    #[test]
    fn checks_retained_size_only_for_the_selected_read() {
        let over = checked_read(|| within_budget((128 << 20) + 1));
        assert!(over.unwrap_err().contains("128 MiB"));
        assert!(checked_read(|| within_budget(128 << 20)).unwrap());
    }

    #[test]
    fn bounds_record_before_allocating_the_rest() {
        let mut input = Cursor::new(b"abc\nunbounded");
        let mut line = Vec::new();
        assert_eq!(read_line(&mut input, &mut line, 4).unwrap(), 4);
        assert!(read_line(&mut input, &mut line, 4).is_err());
        assert_eq!(input.position(), 9);
    }
}
