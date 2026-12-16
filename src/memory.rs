//! Memory and instruction file listing and search (shared by `ai-history memory`).

mod files;
pub(crate) use files::{MAX_MEMORY_FILE_BYTES, read_instruction_config};

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use rayon::prelude::*;
use regex::Regex;

use crate::agents;
use crate::agents::common::{canonical_home, format_mtime};
use crate::agents::{AgentPlugin, MemoryKind, MemorySource};
use crate::cli::{Field, FilterArgs, MemoryField, MemoryResolvedArgs, SortOrder};
use crate::collector;
use crate::config;
use crate::output;
use crate::resolver;

/// A collected memory/instruction entry before field resolution.
struct MemoryEntry {
    path: PathBuf,
    source: PathBuf,
    mtime: SystemTime,
    ctime: SystemTime,
    size: u64,
    agent: &'static str,
    project: String,
    memory_type: String,
    name: String,
    description: String,
    body: String,
}

struct MemoryFrontmatter {
    name: String,
    description: String,
    memory_type: String,
}

/// Parse YAML frontmatter from a memory file.
/// Returns (frontmatter, body) where body is the content after the closing `---`.
fn parse_frontmatter(content: &str) -> (MemoryFrontmatter, String) {
    let mut fm = MemoryFrontmatter {
        name: String::new(),
        description: String::new(),
        memory_type: String::new(),
    };

    if !content.starts_with("---\n") && !content.starts_with("---\r\n") {
        return (fm, content.to_string());
    }

    let after_first = if let Some(s) = content.strip_prefix("---\r\n") {
        s
    } else if let Some(s) = content.strip_prefix("---\n") {
        s
    } else {
        return (fm, content.to_string());
    };

    // Find closing delimiter: must be a standalone "---" line
    let mut end_opt: Option<usize> = None;
    let mut body_start: usize = 0;
    let mut offset: usize = 0;
    for chunk in after_first.split_inclusive('\n') {
        let line = chunk.trim_end_matches(['\n', '\r']);
        if line == "---" {
            end_opt = Some(offset);
            body_start = offset + chunk.len();
            break;
        }
        offset += chunk.len();
    }
    // Handle final line without trailing newline
    if end_opt.is_none() && !after_first.ends_with('\n') && offset < after_first.len() {
        let line = after_first[offset..].trim_end_matches('\r');
        if line == "---" {
            end_opt = Some(offset);
            body_start = after_first.len();
        }
    }

    let Some(end) = end_opt else {
        return (fm, content.to_string());
    };

    let fm_text = &after_first[..end];
    let body = after_first[body_start..]
        .trim_start_matches("\r\n")
        .trim_start_matches('\n')
        .to_string();

    for line in fm_text.lines() {
        if let Some((key, val)) = line.split_once(':') {
            let key = key.trim();
            let val = val.trim();
            match key {
                "name" => fm.name = unquote_scalar(val),
                "description" => fm.description = unquote_scalar(val),
                "type" => fm.memory_type = unquote_scalar(val),
                _ => {}
            }
        }
    }

    (fm, body)
}

/// Strip one pair of surrounding YAML quotes from a frontmatter scalar.
/// Double-quoted values unescape `\"` and `\\`; single-quoted values
/// unescape `''`. Unquoted or unbalanced values are returned as-is.
fn unquote_scalar(val: &str) -> String {
    if val.len() >= 2 {
        // The closing quote must not itself be escaped (odd backslash run).
        let closing_escaped =
            |inner: &str| inner.chars().rev().take_while(|&c| c == '\\').count() % 2 == 1;
        if let Some(inner) = val
            .strip_prefix('"')
            .and_then(|v| v.strip_suffix('"'))
            .filter(|inner| !closing_escaped(inner))
        {
            let mut out = String::with_capacity(inner.len());
            let mut chars = inner.chars();
            while let Some(c) = chars.next() {
                if c == '\\' {
                    match chars.next() {
                        Some(n @ ('"' | '\\')) => out.push(n),
                        Some(n) => {
                            out.push('\\');
                            out.push(n);
                        }
                        None => out.push('\\'),
                    }
                } else {
                    out.push(c);
                }
            }
            return out;
        }
        if let Some(inner) = val.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')) {
            return inner.replace("''", "'");
        }
    }
    val.to_string()
}

/// Get file metadata: (mtime, ctime/birthtime, size)
fn file_meta(path: &Path) -> (SystemTime, SystemTime, u64) {
    let meta = fs::metadata(path).ok();
    let mtime = meta
        .as_ref()
        .and_then(|m| m.modified().ok())
        .unwrap_or(SystemTime::UNIX_EPOCH);
    let ctime = meta
        .as_ref()
        .and_then(|m| m.created().ok())
        .unwrap_or(mtime);
    let size = meta.as_ref().map(|m| m.len()).unwrap_or(0);
    (mtime, ctime, size)
}

/// Agent label for files that many agents read (project-level `AGENTS.md`,
/// `.agents/skills/`).
const SHARED_AGENT: &str = "shared";
/// Project label for files that apply to every project.
const GLOBAL_PROJECT: &str = "(global)";

/// Shared files outside any project.
fn shared_global_sources(home: &Path) -> Vec<MemorySource> {
    vec![MemorySource::new(
        &home.join(".agents"),
        "skills/*/SKILL.md",
        MemoryKind::Skill,
    )]
}

/// Shared files in a project directory.
fn shared_project_sources(dir: &Path) -> Vec<MemorySource> {
    vec![
        MemorySource::new(dir, "AGENTS.md", MemoryKind::Instruction),
        MemorySource::new(dir, ".agents/skills/*/SKILL.md", MemoryKind::Skill),
    ]
}

/// Plugins of active built-in agents that know where their memory lives.
fn memory_plugins() -> Vec<&'static dyn AgentPlugin> {
    config::active_agents()
        .filter(|a| a.is_builtin && a.plugin.can_memory())
        .map(|a| a.plugin)
        .collect()
}

/// The preview must use the checked target, even if a project link changes.
pub(crate) struct MemoryRecord {
    pub fields: BTreeMap<MemoryField, String>,
    pub source: PathBuf,
}

impl MemoryEntry {
    fn record(
        &self,
        args: &MemoryResolvedArgs,
        home: &Path,
        matched_snippet: &str,
    ) -> BTreeMap<MemoryField, String> {
        let resolve = |field: &MemoryField| -> String {
            match field {
                MemoryField::Agent => self.agent.to_string(),
                MemoryField::Project => self.project.clone(),
                MemoryField::Type => self.memory_type.clone(),
                MemoryField::Name => self.name.clone(),
                MemoryField::Description => self.description.clone(),
                MemoryField::ModifiedAt => format_mtime(self.mtime),
                MemoryField::CreatedAt => format_mtime(self.ctime),
                MemoryField::Size => self.size.to_string(),
                MemoryField::Lines => self.body.lines().count().to_string(),
                MemoryField::FileName => self
                    .path
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default(),
                MemoryField::Path => self
                    .path
                    .strip_prefix(home)
                    .map(|rel| format!("~/{}", rel.display()))
                    .unwrap_or_else(|_| self.path.display().to_string()),
                MemoryField::Body => self.body.clone(),
                MemoryField::Matched => matched_snippet.to_owned(),
            }
        };

        let mut record = BTreeMap::new();
        for field in &args.fields {
            record.insert(*field, resolve(field));
        }

        // Ensure sort field is present
        record
            .entry(args.sort_field)
            .or_insert_with(|| resolve(&args.sort_field));
        record
    }
}

/// Build memory records for output.
pub(crate) fn build_memory_records(
    args: &MemoryResolvedArgs,
    filter: &FilterArgs,
) -> Result<Vec<MemoryRecord>, String> {
    let entries = files::collect_entries(filter, args.memory_type.as_deref() == Some("skill"));
    if entries.is_empty() {
        return Err("No memory files found.".to_string());
    }

    let since = filter.since_time()?;
    let until = filter.until_time()?;

    let query_re = filter
        .query
        .as_ref()
        .map(|q| {
            Regex::new(&format!("(?i){}", q)).map_err(|e| format!("Invalid regex '{}': {}", q, e))
        })
        .transpose()?;

    let home = canonical_home();

    // The same file can be reached twice for one agent (e.g. through a
    // symlinked project path). After filtering, keep the first occurrence
    // (project before global). One file shared by several agents (e.g.
    // ~/.codex/AGENTS.md -> ~/AGENTS.md) stays listed once per agent.
    let mut seen_paths = HashSet::new();

    let mut records: Vec<MemoryRecord> = entries
        .into_iter()
        .filter_map(|entry| {
            // Shared files (project AGENTS.md) match any agent filter.
            if let Some(ref agent_filter) = filter.agent
                && entry.agent != *agent_filter
                && entry.agent != SHARED_AGENT
            {
                return None;
            }

            if since.is_some_and(|start| entry.mtime < start)
                || until.is_some_and(|end| entry.mtime > end)
                || filter.project.as_ref().is_some_and(|p| p != &entry.project)
                || args
                    .memory_type
                    .as_ref()
                    .is_some_and(|t| t != &entry.memory_type)
            {
                return None;
            }

            // Query filter
            let matched_snippet = if let Some(ref re) = query_re {
                let mut snippet = String::new();
                for line in entry.body.lines() {
                    if re.is_match(line) {
                        if !snippet.is_empty() {
                            snippet.push_str(" | ");
                        }
                        snippet.push_str(line.trim());
                        if snippet.len() > 200 {
                            break;
                        }
                    }
                }
                if snippet.is_empty()
                    && !re.is_match(&entry.name)
                    && !re.is_match(&entry.description)
                {
                    return None;
                }
                snippet
            } else {
                String::new()
            };

            if !seen_paths.insert((entry.source.clone(), entry.agent)) {
                return None;
            }

            let fields = entry.record(args, &home, &matched_snippet);
            Some(MemoryRecord {
                fields,
                source: entry.source,
            })
        })
        .collect();

    if records.is_empty() {
        return Err("No memory files found.".to_string());
    }

    let numeric = args.sort_field.is_numeric();
    records.sort_by(|a, b| {
        let order = output::compare_field_values(
            a.fields.get(&args.sort_field),
            b.fields.get(&args.sort_field),
            numeric,
        );
        match args.sort_order {
            SortOrder::Desc => order.reverse(),
            SortOrder::Asc => order,
        }
    });

    Ok(records)
}

/// Entry point for `ai-history memory`.
pub fn run(args: MemoryResolvedArgs, filter: &FilterArgs) -> Result<(), String> {
    // Validate filter inputs early so invalid args fail fast even when local is empty
    filter.since_time()?;
    filter.until_time()?;
    if let Some(ref q) = filter.query {
        Regex::new(&format!("(?i){}", q)).map_err(|e| format!("Invalid regex '{}': {}", q, e))?;
    }

    let query = filter.query.clone().unwrap_or_default();
    let mut records = match build_memory_records(&args, filter) {
        Ok(r) => r.into_iter().map(|record| record.fields).collect(),
        Err(e) if !filter.remote.is_empty() && crate::is_empty_result_error(&e) => {
            if crate::color::is_debug() {
                eprintln!("[debug] local memory: {}", e);
            }
            Vec::new()
        }
        Err(e) => return Err(e),
    };

    // Merge remote memory records if --remote is specified
    if !filter.remote.is_empty() {
        let remotes = crate::remote::resolve_remotes(&filter.remote)?;
        let mut remote_fields = args.fields.clone();
        if !remote_fields.contains(&args.sort_field) {
            remote_fields.push(args.sort_field);
        }
        let remote_records = crate::remote::fetch_remote_memory(
            &remotes,
            &remote_fields,
            filter,
            args.memory_type.as_deref(),
        );
        records.extend(remote_records);

        // Re-sort after merging
        let sf = args.sort_field;
        let numeric = sf.is_numeric();
        match args.sort_order {
            crate::cli::SortOrder::Desc => records
                .sort_by(|a, b| output::compare_field_values(b.get(&sf), a.get(&sf), numeric)),
            crate::cli::SortOrder::Asc => records
                .sort_by(|a, b| output::compare_field_values(a.get(&sf), b.get(&sf), numeric)),
        }
    }

    if records.is_empty() {
        return Err("No memory files found.".to_string());
    }

    output::output_memory(&records, &args.fields, &args.output_format, &query);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::claude::encode_path_for_claude;
    use crate::agents::common::decode_claude_project;

    #[test]
    fn test_parse_frontmatter_normal() {
        let content = "---\nname: test memory\ndescription: a test\ntype: feedback\n---\n\nBody content here.";
        let (fm, body) = parse_frontmatter(content);
        assert_eq!(fm.name, "test memory");
        assert_eq!(fm.description, "a test");
        assert_eq!(fm.memory_type, "feedback");
        assert_eq!(body, "Body content here.");
    }

    #[test]
    fn test_parse_frontmatter_no_frontmatter() {
        let content = "Just plain text.";
        let (fm, body) = parse_frontmatter(content);
        assert_eq!(fm.name, "");
        assert_eq!(fm.memory_type, "");
        assert_eq!(body, "Just plain text.");
    }

    #[test]
    fn test_parse_frontmatter_empty() {
        let content = "";
        let (fm, body) = parse_frontmatter(content);
        assert_eq!(fm.name, "");
        assert_eq!(body, "");
    }

    #[test]
    fn test_parse_frontmatter_unclosed() {
        let content = "---\nname: test\nSome body without closing";
        let (fm, body) = parse_frontmatter(content);
        assert_eq!(fm.name, "");
        assert_eq!(body, content);
    }

    #[test]
    fn test_encode_path_for_claude() {
        assert_eq!(
            encode_path_for_claude("/Users/you/src/github.com/org/myapp"),
            "-Users-you-src-github-com-org-myapp"
        );
        assert_eq!(
            encode_path_for_claude("/data/home/u/src/org/pce_bc_api"),
            "-data-home-u-src-org-pce-bc-api"
        );
        assert_eq!(encode_path_for_claude("/tmp/a b+c"), "-tmp-a-b-c");
        // one dash per UTF-16 code unit (a surrogate pair becomes two)
        assert_eq!(encode_path_for_claude("/tmp/日本"), "-tmp---");
        assert_eq!(encode_path_for_claude("/tmp/😀"), "-tmp---");
    }

    #[test]
    fn test_unquote_scalar() {
        assert_eq!(unquote_scalar(r#""quoted desc""#), "quoted desc");
        assert_eq!(unquote_scalar("'it''s'"), "it's");
        assert_eq!(unquote_scalar(r#""a \"b\" \\ c""#), r#"a "b" \ c"#);
        assert_eq!(unquote_scalar("plain"), "plain");
        assert_eq!(unquote_scalar(r#""unbalanced"#), r#""unbalanced"#);
        assert_eq!(unquote_scalar(r#""foo\""#), r#""foo\""#);
        assert_eq!(unquote_scalar(r#""foo\\""#), r#"foo\"#);
        assert_eq!(unquote_scalar(r#"""#), r#"""#);
    }

    #[test]
    fn test_parse_frontmatter_quoted_values() {
        let content = "---\nname: \"q name\"\ndescription: 'single'\ntype: \"feedback\"\n---\nbody";
        let (fm, _) = parse_frontmatter(content);
        assert_eq!(fm.name, "q name");
        assert_eq!(fm.description, "single");
        assert_eq!(fm.memory_type, "feedback");
    }

    #[test]
    fn test_decode_project_name() {
        assert_eq!(
            decode_claude_project("-Users-you-src-github.com-org-myapp"),
            "myapp"
        );
    }

    #[test]
    fn test_decode_project_name_home_prefix() {
        assert_eq!(decode_claude_project("-home-user-projects-myapp"), "myapp");
    }
}
