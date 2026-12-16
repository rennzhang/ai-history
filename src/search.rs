use std::borrow::Cow;
use std::path::Path;

use regex::Regex;
use regex::bytes::Regex as BytesRegex;

use crate::agents::AgentPlugin;
use crate::agents::{Message, MessageRole};
use crate::resolver::extract_match_context;

/// Full-text search: check if file matches (early exit).
/// NOTE: Pipeline now does mmap+search directly for better mmap sharing.
/// This function is kept for tests.
#[cfg(test)]
pub fn search_fulltext_matches(
    path: &Path,
    plugin: &dyn AgentPlugin,
    pattern: &BytesRegex,
) -> bool {
    match plugin.session_bytes(path) {
        Some(bytes) => pattern.is_match(&bytes),
        None => false,
    }
}

/// Prompt-only search through the plugin-provided user messages. Returns
/// the match context of the first matching prompt, or `None` when none
/// matches. `data` is the session file's content when already loaded.
pub fn search_prompts(
    path: &Path,
    plugin: &dyn AgentPlugin,
    pattern: &Regex,
    data: Option<&[u8]>,
) -> Option<String> {
    let mut found = None;
    let mut visit = |message: Message| {
        if message.role != MessageRole::User {
            return true;
        }
        match pattern.find(&message.text) {
            Some(m) => {
                found = Some(extract_match_context(&message.text, m.start(), m.end(), 30));
                false
            }
            None => true,
        }
    };
    match data {
        Some(data) => plugin.iter_messages_from_bytes(path, data, &mut visit),
        None => plugin.iter_messages(path, &mut visit),
    }
    found
}

/// Default full-text search through the plugin-provided search texts
/// (messages, tool calls and tool outputs). Returns the match context of
/// the first matching text, or `None` when none matches.
pub fn search_texts(
    path: &Path,
    plugin: &dyn AgentPlugin,
    pattern: &Regex,
    data: Option<&[u8]>,
) -> Option<String> {
    let mut found = None;
    // Empty values (e.g. the `content` of a tool-call-only turn) are
    // skipped: a pattern matching the empty string would otherwise stop
    // at them with an empty excerpt, which drops the session.
    let mut visit = |text: &str| match pattern.find(text).filter(|_| !text.is_empty()) {
        Some(m) => {
            found = Some(extract_match_context(text, m.start(), m.end(), 30));
            false
        }
        None => true,
    };
    match data {
        Some(data) => plugin.iter_search_texts_from_bytes(path, data, &mut visit),
        None => plugin.iter_search_texts(path, &mut visit),
    }
    found
}

/// Raw-bytes check that lets message search skip JSON parsing.
///
/// Built from literals that every match must contain: the query itself when
/// it is a literal, or the prefixes the regex engine extracts from it. A
/// message is a JSON string value, so every character of a match is either
/// stored verbatim — then the raw bytes contain one of the literals — or
/// written as an escape (`\"`, `\n`, `\u00e9`, ...). `may_match` therefore
/// returns `false` only when the raw bytes lack every literal and no escape
/// decodes to a character that a literal can match case-insensitively.
pub struct QueryPrefilter {
    needle: BytesRegex,
    /// Sorted characters that equal a query character under the same
    /// case-insensitive rules as the prompt regex.
    matching_chars: Vec<char>,
    /// Indexed by the byte after `\`: whether that short escape can decode to
    /// a query character. `u` is handled separately.
    short_escape: [bool; 256],
}

/// Position of the next needle match at or after the scan offset
/// (`usize::MAX` when there is none), recomputed only once the scan passes
/// it. Escapes are scanned only up to that position, so a search that stops
/// at an early hit does not scan the rest of the file, and a full scan still
/// reads every byte once.
struct HitCursor {
    needle: Option<usize>,
}

impl QueryPrefilter {
    /// `None` when the query gives no literal to look for, e.g. `.*`.
    pub fn new(query: &str) -> Option<Self> {
        if query.is_empty() {
            return None;
        }
        if !query.chars().any(is_regex_meta) {
            return Self::from_literals(&[query.to_string()]);
        }
        Self::from_literals(&regex_prefixes(query)?)
    }

    fn from_literals(literals: &[String]) -> Option<Self> {
        if literals.is_empty() || literals.iter().any(|l| l.is_empty()) {
            return None;
        }
        let escaped: Vec<String> = literals.iter().map(|l| regex::escape(l)).collect();
        let needle = BytesRegex::new(&format!("(?iu){}", escaped.join("|"))).ok()?;
        let mut query_chars: Vec<char> = literals.iter().flat_map(|l| l.chars()).collect();
        query_chars.sort_unstable();
        query_chars.dedup();
        let alternatives: Vec<String> = query_chars
            .iter()
            .map(|c| regex::escape(c.encode_utf8(&mut [0; 4])))
            .collect();
        let query_char = BytesRegex::new(&format!("(?iu)^(?:{})$", alternatives.join("|"))).ok()?;
        // Other characters can only match through case folding, and a
        // character without case mappings folds only to itself.
        let mut matching_chars = query_chars.clone();
        if query_chars.iter().any(|&c| has_case_mapping(c)) {
            matching_chars.extend(
                (0..CASED_LIMIT)
                    .filter_map(char::from_u32)
                    .filter(|&c| has_case_mapping(c))
                    .filter(|c| query_char.is_match(c.encode_utf8(&mut [0; 4]).as_bytes())),
            );
        }
        matching_chars.sort_unstable();
        matching_chars.dedup();
        let mut prefilter = Self {
            needle,
            matching_chars,
            short_escape: [false; 256],
        };
        for (escape, decoded) in [
            (b'"', '"'),
            (b'\\', '\\'),
            (b'/', '/'),
            (b'b', '\u{8}'),
            (b'f', '\u{c}'),
            (b'n', '\n'),
            (b'r', '\r'),
            (b't', '\t'),
        ] {
            prefilter.short_escape[escape as usize] = prefilter.is_query_char(decoded);
        }
        Some(prefilter)
    }

    fn is_query_char(&self, c: char) -> bool {
        self.matching_chars.binary_search(&c).is_ok()
    }

    pub fn may_match(&self, raw: &[u8]) -> bool {
        self.needle.is_match(raw) || self.next_escape(raw, 0, raw.len()).is_some()
    }

    /// The JSONL lines of `raw` that may hold a matching prompt, each
    /// followed by `\n`; `None` when no line can. Returns `raw` itself when
    /// most of it is needed anyway.
    pub fn candidate_lines<'a>(&self, raw: &'a [u8]) -> Option<Cow<'a, [u8]>> {
        let mut cursor = HitCursor { needle: None };
        let mut ranges = Vec::new();
        let mut total = 0;
        let mut from = 0;
        while let Some(at) = self.next_hit(raw, from, &mut cursor) {
            let start = memchr::memrchr(b'\n', &raw[..at]).map_or(0, |i| i + 1);
            let end = memchr::memchr(b'\n', &raw[at..]).map_or(raw.len(), |i| at + i);
            ranges.push(start..end);
            total += end - start + 1;
            if total * 2 > raw.len() {
                return Some(Cow::Borrowed(raw));
            }
            from = end + 1;
        }
        if ranges.is_empty() {
            return None;
        }
        let mut lines = Vec::with_capacity(total);
        for range in ranges {
            lines.extend_from_slice(&raw[range]);
            lines.push(b'\n');
        }
        Some(Cow::Owned(lines))
    }

    /// Visit the JSONL lines of `raw` (without the trailing `\n`) that
    /// `keep` accepts and that may hold a match, in order, until `visit`
    /// returns `false`. `keep` runs first, so lines it rejects are never
    /// searched for the literals.
    pub fn for_each_candidate_line(
        &self,
        raw: &[u8],
        keep: impl Fn(&[u8]) -> bool,
        mut visit: impl FnMut(&[u8]) -> bool,
    ) {
        let mut start = 0;
        while start < raw.len() {
            let end = memchr::memchr(b'\n', &raw[start..]).map_or(raw.len(), |i| start + i);
            let line = &raw[start..end];
            if keep(line) && self.may_match(line) && !visit(line) {
                return;
            }
            start = end + 1;
        }
    }

    /// Offset of the first needle match or relevant escape at or after
    /// `from`, which must be the start of a line.
    fn next_hit(&self, raw: &[u8], from: usize, cursor: &mut HitCursor) -> Option<usize> {
        if from >= raw.len() {
            return None;
        }
        if cursor.needle.is_none_or(|at| at < from) {
            cursor.needle = Some(
                self.needle
                    .find_at(raw, from)
                    .map_or(usize::MAX, |m| m.start()),
            );
        }
        let needle = cursor.needle?;
        let at = self.next_escape(raw, from, needle).unwrap_or(needle);
        (at != usize::MAX).then_some(at)
    }

    /// Offset of the first escape in `from..limit` that may decode to a
    /// query character. `from` must not point into the middle of an escape.
    fn next_escape(&self, raw: &[u8], from: usize, limit: usize) -> Option<usize> {
        let limit = limit.min(raw.len());
        let mut i = from;
        while let Some(pos) = raw
            .get(i..limit)
            .and_then(|rest| memchr::memchr(b'\\', rest))
        {
            let at = i + pos;
            let Some(&kind) = raw.get(at + 1) else {
                return Some(at);
            };
            let (len, relevant) = if kind == b'u' {
                let cp = raw.get(at + 2..at + 6).and_then(hex4);
                // Surrogate halves and malformed escapes are not decoded:
                // assume they may produce a query character.
                match cp.and_then(char::from_u32) {
                    Some(c) => (6, self.is_query_char(c)),
                    None => (2, true),
                }
            } else {
                (2, self.short_escape[kind as usize])
            };
            if relevant {
                return Some(at);
            }
            i = at + len;
        }
        None
    }
}

/// Per-line check applied before a candidate JSONL line is parsed: the query
/// regex run over the line with its JSON escapes decoded. A search text is
/// one JSON string value, so its decoded content appears contiguously in the
/// decoded line, and a match in it is a match in the line. Only built for
/// queries without anchors or other look-around assertions, whose matches
/// may depend on where the text starts and ends.
pub struct LineCheck {
    pattern: BytesRegex,
}

impl LineCheck {
    pub fn new(query: &str) -> Option<Self> {
        let hir = regex_syntax::parse(&format!("(?i){query}")).ok()?;
        if !hir.properties().look_set().is_empty() {
            return None;
        }
        let pattern = BytesRegex::new(&format!("(?iu){query}")).ok()?;
        Some(Self { pattern })
    }

    pub fn may_match(&self, line: &[u8]) -> bool {
        if memchr::memchr(b'\\', line).is_none() {
            return self.pattern.is_match(line);
        }
        thread_local! {
            static DECODED: std::cell::RefCell<Vec<u8>> = const { std::cell::RefCell::new(Vec::new()) };
        }
        DECODED.with_borrow_mut(|decoded| {
            decode_json_escapes(line, decoded);
            self.pattern.is_match(decoded)
        })
    }
}

/// `raw` with its JSON string escapes decoded into `out`. Malformed escapes
/// are copied as they are; unpaired surrogates become U+FFFD.
fn decode_json_escapes(raw: &[u8], out: &mut Vec<u8>) {
    out.clear();
    let mut i = 0;
    while let Some(pos) = memchr::memchr(b'\\', &raw[i..]) {
        let at = i + pos;
        out.extend_from_slice(&raw[i..at]);
        let Some(&kind) = raw.get(at + 1) else {
            out.push(b'\\');
            return;
        };
        if kind != b'u' {
            out.push(match kind {
                b'n' => b'\n',
                b't' => b'\t',
                b'r' => b'\r',
                b'b' => 0x08,
                b'f' => 0x0c,
                other => other,
            });
            i = at + 2;
            continue;
        }
        let Some(unit) = raw.get(at + 2..at + 6).and_then(hex4) else {
            out.extend_from_slice(&raw[at..at + 2]);
            i = at + 2;
            continue;
        };
        i = at + 6;
        let low = if (0xD800..0xDC00).contains(&unit) && raw.get(i..i + 2) == Some(b"\\u") {
            raw.get(i + 2..i + 6)
                .and_then(hex4)
                .filter(|low| (0xDC00..0xE000).contains(low))
        } else {
            None
        };
        let code = match low {
            Some(low) => {
                i += 6;
                0x10000 + ((unit - 0xD800) << 10) + (low - 0xDC00)
            }
            None => unit,
        };
        let c = char::from_u32(code).unwrap_or(char::REPLACEMENT_CHARACTER);
        out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
    }
    out.extend_from_slice(&raw[i..]);
}

/// Literals one of which starts every match of `query`, extracted from the
/// pattern under the same `(?i)` flag as the search (class intersections
/// and inline flags can depend on it), then compared case-insensitively.
/// `None` when the set is unbounded or a match may start with an empty
/// literal.
fn regex_prefixes(query: &str) -> Option<Vec<String>> {
    use regex_syntax::hir::literal::{ExtractKind, Extractor};
    let hir = regex_syntax::parse(&format!("(?i){query}")).ok()?;
    let mut extractor = Extractor::new();
    extractor.kind(ExtractKind::Prefix);
    let seq = extractor.extract(&hir);
    let literals: Vec<String> = seq
        .literals()?
        .iter()
        .map(|lit| {
            let text = std::str::from_utf8(lit.as_bytes()).ok()?;
            (!text.is_empty()).then(|| text.to_string())
        })
        .collect::<Option<_>>()?;
    Some(dedup_case_variants(literals))
}

/// Drop literals that a kept literal already matches case-insensitively:
/// the `(?i)` parse spells out every case variant (`redis`, `Redis`, ...),
/// and the case-insensitive needle needs only one of them.
fn dedup_case_variants(literals: Vec<String>) -> Vec<String> {
    let mut kept: Vec<(String, Option<BytesRegex>)> = Vec::new();
    for literal in literals {
        let covered = kept.iter().any(|(_, re)| {
            re.as_ref()
                .is_some_and(|re| re.is_match(literal.as_bytes()))
        });
        if !covered {
            let re = BytesRegex::new(&format!("(?iu)^{}$", regex::escape(&literal))).ok();
            kept.push((literal, re));
        }
    }
    kept.into_iter().map(|(literal, _)| literal).collect()
}

/// Every character with a case mapping is below this code point (checked in
/// the tests).
const CASED_LIMIT: u32 = 0x20000;

fn hex4(digits: &[u8]) -> Option<u32> {
    digits.iter().try_fold(0, |value, &digit| {
        Some(value * 16 + char::from(digit).to_digit(16)?)
    })
}

/// Whether `c` has an upper- or lowercase mapping, i.e. may case-fold to or
/// from another character. Checked against the regex engine in the tests.
fn has_case_mapping(c: char) -> bool {
    fn only(mut mapped: impl Iterator<Item = char>, c: char) -> bool {
        mapped.next() == Some(c) && mapped.next().is_none()
    }
    !(only(c.to_lowercase(), c) && only(c.to_uppercase(), c))
}

/// Characters that make a query a regex rather than a literal. `#`, `&`,
/// `-` and `~` are literal outside character classes and the `x` flag.
fn is_regex_meta(c: char) -> bool {
    matches!(
        c,
        '\\' | '.' | '+' | '*' | '?' | '(' | ')' | '|' | '[' | ']' | '{' | '}' | '^' | '$'
    )
}

#[cfg(test)]
mod tests;
