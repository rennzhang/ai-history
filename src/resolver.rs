use std::collections::BTreeMap;
use std::path::Path;
use std::path::PathBuf;
use std::time::SystemTime;

use regex::Regex;
use regex::bytes::Regex as BytesRegex;

use crate::agents::AgentPlugin;
use crate::agents::common::format_mtime;
use crate::cli::{Field, SearchMode};

mod messages;
use messages::read_message_fields;

fn default_project(path: &Path) -> String {
    path.parent()
        .and_then(|p| p.file_name())
        .map(|f| f.to_string_lossy().to_string())
        .unwrap_or_else(|| "?".to_string())
}

fn project_name(value: &str) -> String {
    let trimmed = value.trim_end_matches('/');
    if trimmed.is_empty() {
        return "?".to_string();
    }

    PathBuf::from(trimmed)
        .file_name()
        .map(|f| f.to_string_lossy().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| trimmed.to_string())
}

fn resolve_project_fallback(path: &Path, plugin: &dyn AgentPlugin, home: &Path) -> String {
    plugin
        .resolve_project(path, home)
        .map(|value| project_name(&value))
        .unwrap_or_else(|| default_project(path))
}

fn resolve_date(path: &Path, plugin: &dyn AgentPlugin, mtime: SystemTime) -> String {
    plugin
        .resolve_date(path, mtime)
        .unwrap_or_else(|| format_mtime(mtime))
}

fn resolve_created(path: &Path, plugin: &dyn AgentPlugin, mtime: SystemTime) -> String {
    plugin
        .session_created(path)
        .map(format_mtime)
        .unwrap_or_else(|| format_mtime(mtime))
}

fn truncate_chars(s: &str, limit: usize) -> String {
    if limit == 0 || s.chars().count() <= limit {
        return s.to_string();
    }
    let truncated: String = s.chars().take(limit).collect();
    format!("{}..", truncated)
}

fn resolve_size(path: &Path, plugin: &dyn AgentPlugin) -> u64 {
    plugin.session_size(path).unwrap_or(0)
}

pub fn shell_quote(value: &str) -> String {
    if value.is_empty() {
        return "''".to_string();
    }

    let escaped = value.replace('\'', "'\"'\"'");
    format!("'{}'", escaped)
}

fn resolve_resume_command(
    path: &Path,
    plugin: &dyn AgentPlugin,
    home: &Path,
    cwd: &Option<String>,
) -> String {
    let Some(args) = plugin.resume_args(path, home) else {
        return String::new();
    };
    // Plugins pass the session id as a separate third argument, except
    // Copilot which binds it directly to --resume=. Quoting protects the
    // shell, but the agent's own option parser still sees a leading dash.
    if args.is_empty()
        || matches!(args.as_slice(), [_, _, id] if !crate::agents::common::is_safe_cli_id(id))
    {
        return String::new();
    }

    let command = args
        .iter()
        .map(|arg| shell_quote(arg))
        .collect::<Vec<_>>()
        .join(" ");

    match cwd {
        Some(cwd) => format!("cd {} && {}", shell_quote(cwd), command),
        None => command,
    }
}

/// Resolve Matched field. In Raw mode, searches the raw file via mmap;
/// otherwise iterates the search texts (user messages only in Prompt mode).
fn resolve_matched(
    path: &Path,
    plugin: &dyn AgentPlugin,
    opts: &ResolveOpts,
    preloaded_mmap: Option<&[u8]>,
) -> String {
    match opts.search_mode {
        SearchMode::Raw => {
            let Some(bytes_re) = &opts.bytes_query_re else {
                return String::new();
            };
            resolve_matched_mmap(
                path,
                plugin,
                bytes_re,
                preloaded_mmap,
                opts.literal_needle.as_deref(),
            )
        }
        SearchMode::Text | SearchMode::Prompt => {
            let Some(re) = &opts.query_re else {
                return String::new();
            };
            let found = if opts.search_mode == SearchMode::Prompt {
                crate::search::search_prompts(path, plugin, re, None)
            } else {
                crate::search::search_texts(path, plugin, re, None)
            };
            found.unwrap_or_default()
        }
    }
}

/// Fast path: search raw file bytes via mmap.
/// Uses bytes::Regex to find match position, then converts only the
/// surrounding ~200 bytes to UTF-8 for context extraction.
fn resolve_matched_mmap(
    path: &Path,
    plugin: &dyn AgentPlugin,
    bytes_re: &BytesRegex,
    preloaded: Option<&[u8]>,
    literal_needle: Option<&[u8]>,
) -> String {
    let mmap_holder;
    let data: &[u8] = if let Some(d) = preloaded {
        d
    } else {
        mmap_holder = plugin.session_bytes(path);
        match &mmap_holder {
            Some(m) => m,
            None => return plugin.match_stream(path, bytes_re).unwrap_or_default(),
        }
    };
    // Fast literal path: use memchr SIMD instead of regex
    if let Some(needle) = literal_needle {
        return extract_matches_literal_bytes(data, needle);
    }
    // Regex path: find match in raw bytes, then extract context from surrounding slice
    if let Some(mat) = bytes_re.find(data) {
        extract_context_from_bytes(data, mat.start(), mat.end(), 30)
    } else {
        String::new()
    }
}

/// Extract match context using fast case-insensitive byte search.
/// Works directly on raw bytes — no full-file UTF-8 conversion needed.
fn extract_matches_literal_bytes(data: &[u8], needle_lower: &[u8]) -> String {
    if needle_lower.is_empty() {
        return String::new();
    }
    let first_lower = needle_lower[0];
    let first_upper = first_lower.to_ascii_uppercase();
    let has_case = first_lower != first_upper;

    let mut start = 0;
    loop {
        if start + needle_lower.len() > data.len() {
            return String::new();
        }
        let found = if has_case {
            memchr::memchr2(first_lower, first_upper, &data[start..])
        } else {
            memchr::memchr(first_lower, &data[start..])
        };
        let Some(pos) = found else {
            return String::new();
        };
        let abs = start + pos;
        if abs + needle_lower.len() > data.len() {
            return String::new();
        }
        if data[abs..abs + needle_lower.len()]
            .iter()
            .zip(needle_lower)
            .all(|(h, n)| h.to_ascii_lowercase() == *n)
        {
            return extract_context_from_bytes(data, abs, abs + needle_lower.len(), 30);
        }
        start = abs + 1;
    }
}

/// Extract context snippet from raw bytes around a match position.
pub(crate) fn extract_context_from_bytes(
    data: &[u8],
    start: usize,
    end: usize,
    max_context: usize,
) -> String {
    // Take a generous byte window around the match (4 bytes per char max in UTF-8)
    let window = max_context.saturating_mul(4);
    let mut slice_start = start.saturating_sub(window);
    let slice_end = end.saturating_add(window).min(data.len());

    // Align slice_start to a UTF-8 char boundary (skip continuation bytes 10xxxxxx)
    while slice_start < start && data[slice_start] & 0xC0 == 0x80 {
        slice_start += 1;
    }

    let slice = &data[slice_start..slice_end];
    let text = match std::str::from_utf8(slice) {
        Ok(t) => t,
        Err(e) => {
            let valid_end = e.valid_up_to();
            if valid_end == 0 {
                return String::new();
            }
            match std::str::from_utf8(&slice[..valid_end]) {
                Ok(t) => t,
                Err(_) => return String::new(),
            }
        }
    };

    // Adjust match positions relative to the slice, snapping to char boundaries
    let mut rel_start = start - slice_start;
    let mut rel_end = end - slice_start;
    if rel_end > text.len() {
        return String::new();
    }
    // Snap to nearest UTF-8 char boundaries (bytes::Regex may return mid-char offsets)
    while rel_start > 0 && !text.is_char_boundary(rel_start) {
        rel_start -= 1;
    }
    while rel_end < text.len() && !text.is_char_boundary(rel_end) {
        rel_end += 1;
    }

    extract_match_context(text, rel_start, rel_end, max_context)
}

/// Extract a snippet around a match, keeping total ~max_context chars.
/// Tries to split context evenly before/after the match.
/// Only examines bytes near the match position — O(max_context), not O(file_size).
pub(crate) fn extract_match_context(
    text: &str,
    start: usize,
    end: usize,
    max_context: usize,
) -> String {
    // Validate that start/end are within bounds and on UTF-8 char boundaries
    if start > end
        || end > text.len()
        || !text.is_char_boundary(start)
        || !text.is_char_boundary(end)
    {
        return String::new();
    }

    // Count chars in the match span
    let match_text = &text[start..end];
    let match_len_chars = match_text.chars().count();
    let remaining = max_context.saturating_sub(match_len_chars);
    let before_chars = remaining / 2;
    let after_chars = remaining - before_chars;

    // Walk backward from start to find ctx_start_byte (before_chars chars back)
    let ctx_start_byte = if before_chars == 0 {
        start
    } else {
        text[..start]
            .char_indices()
            .rev()
            .nth(before_chars - 1)
            .map(|(i, _)| i)
            .unwrap_or(0)
    };

    // Walk forward from end to find ctx_end_byte (after_chars chars forward)
    let ctx_end_byte = text[end..]
        .char_indices()
        .nth(after_chars)
        .map(|(i, _)| end + i)
        .unwrap_or(text.len());

    let mut result = String::new();
    if ctx_start_byte > 0 {
        result.push_str("...");
    }
    result.push_str(&text[ctx_start_byte..ctx_end_byte]);
    if ctx_end_byte < text.len() {
        result.push_str("...");
    }
    result
}

/// Options for resolve_fields that remain constant across files.
pub struct ResolveOpts {
    pub transcript_limit: usize,
    pub title_limit: usize,
    pub query_re: Option<Regex>,
    pub bytes_query_re: Option<BytesRegex>,
    pub search_mode: SearchMode,
    /// Pre-computed lowercase needle for fast literal match context extraction.
    pub literal_needle: Option<Vec<u8>>,
}

impl ResolveOpts {
    pub fn new(query: &str, transcript_limit: usize, title_limit: usize) -> Self {
        let query_re = if !query.is_empty() {
            Regex::new(&format!("(?i){}", query)).ok()
        } else {
            None
        };
        let bytes_query_re = if !query.is_empty() {
            BytesRegex::new(&format!("(?iu){}", query)).ok()
        } else {
            None
        };
        let literal_needle = if !query.is_empty() && Self::is_literal_ascii(query) {
            Some(
                query
                    .as_bytes()
                    .iter()
                    .map(|b| b.to_ascii_lowercase())
                    .collect(),
            )
        } else {
            None
        };
        Self {
            transcript_limit,
            title_limit,
            query_re,
            bytes_query_re,
            search_mode: SearchMode::Text,
            literal_needle,
        }
    }

    fn is_literal_ascii(query: &str) -> bool {
        query.is_ascii()
            && !query.chars().any(|c| {
                matches!(
                    c,
                    '\\' | '.'
                        | '^'
                        | '$'
                        | '*'
                        | '+'
                        | '?'
                        | '('
                        | ')'
                        | '['
                        | ']'
                        | '{'
                        | '}'
                        | '|'
                )
            })
    }

    pub fn with_search_mode(mut self, mode: SearchMode) -> Self {
        self.search_mode = mode;
        self
    }

    pub fn default_with_title_limit(title_limit: usize) -> Self {
        Self {
            title_limit,
            ..Default::default()
        }
    }
}

impl Default for ResolveOpts {
    fn default() -> Self {
        Self {
            transcript_limit: 0,
            title_limit: 0,
            query_re: None,
            bytes_query_re: None,
            search_mode: SearchMode::Text,
            literal_needle: None,
        }
    }
}

pub fn resolve_fields(
    path: &Path,
    plugin: &dyn AgentPlugin,
    mtime: SystemTime,
    home: &Path,
    fields: &[Field],
    opts: &ResolveOpts,
) -> BTreeMap<Field, String> {
    resolve_fields_with_mmap(path, plugin, mtime, home, fields, opts, None)
}

pub fn resolve_fields_with_mmap(
    path: &Path,
    plugin: &dyn AgentPlugin,
    mtime: SystemTime,
    home: &Path,
    fields: &[Field],
    opts: &ResolveOpts,
    preloaded_mmap: Option<&[u8]>,
) -> BTreeMap<Field, String> {
    let mut map = BTreeMap::new();

    // Resolve cwd once (needed by Project, Cwd, ResumeCmd)
    let needs_cwd = fields.iter().any(|f| {
        matches!(
            f,
            Field::Cwd | Field::Project | Field::ProjectRaw | Field::ResumeCmd
        )
    });
    let cwd = if needs_cwd {
        if let Some(mmap) = preloaded_mmap {
            plugin.resolve_cwd_from_mmap(path, home, mmap)
        } else {
            plugin.resolve_cwd(path, home)
        }
    } else {
        None
    };

    // Try resolving title via plugin first (fast path: no message iteration needed)
    let plugin_title = if fields.contains(&Field::Title) {
        if let Some(mmap) = preloaded_mmap {
            plugin.resolve_title_from_mmap(path, home, mmap)
        } else {
            plugin.resolve_title(path, home)
        }
    } else {
        None
    };

    let message_results = read_message_fields(
        path,
        plugin,
        fields,
        opts,
        preloaded_mmap,
        plugin_title.is_none(),
    );

    // Title may fall back to first_prompt: strip harness instruction blocks and
    // take the first human-meaningful line (truncated).
    let title_fallback = || {
        message_results
            .get(&Field::FirstPrompt)
            .filter(|s| !s.is_empty())
            .and_then(|s| crate::title::derive_from_prompt(s))
            .map(|line| truncate_chars(&line, opts.title_limit))
    };

    for field in fields {
        if let Some(value) = message_results.get(field) {
            map.insert(*field, value.clone());
            continue;
        }

        let value = match field {
            Field::Agent => crate::config::find_agent_for_path(path)
                .map(|a| a.id.clone())
                .unwrap_or_else(|| plugin.id().to_string()),
            Field::Project => match cwd {
                Some(ref cwd_str) => project_name(cwd_str),
                None => resolve_project_fallback(path, plugin, home),
            },
            Field::ProjectRaw => plugin
                .resolve_project(path, home)
                .unwrap_or_else(|| default_project(path)),
            Field::ModifiedAt => resolve_date(path, plugin, mtime),
            // The raw mtime the collector read, without the plugin's own date
            // normalization (`--since`/`--until` follow `modified_at`, not this).
            Field::FileMtime => format_mtime(mtime),
            Field::CreatedAt => resolve_created(path, plugin, mtime),
            Field::Title => plugin_title
                .clone()
                .map(|s| truncate_chars(&s, opts.title_limit))
                .or_else(title_fallback)
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    path.file_stem()
                        .map(|s| s.to_string_lossy().into_owned())
                        .filter(|s| !s.is_empty())
                })
                .unwrap_or_default(),
            Field::Path => path.to_string_lossy().to_string(),
            Field::Cwd => cwd.clone().unwrap_or_default(),
            Field::Id => plugin.session_id(path, home).unwrap_or_default(),
            Field::ParentId => plugin.parent_session_id(path).unwrap_or_default(),
            Field::ResumeCmd => resolve_resume_command(path, plugin, home, &cwd),
            Field::Size => resolve_size(path, plugin).to_string(),
            Field::Archived => plugin.is_archived(path).to_string(),
            Field::Matched => resolve_matched(path, plugin, opts, preloaded_mmap),
            _ => String::new(),
        };
        map.insert(*field, value);
    }

    map
}

#[cfg(test)]
mod tests;
