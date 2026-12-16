use std::collections::BTreeMap;
use std::str::FromStr;
use std::time::SystemTime;

use chrono::{Local, NaiveDate, NaiveDateTime, TimeDelta};
use clap::{Parser, Subcommand, ValueEnum};
mod help;
use help::*;

/// Move the *first* `Field::Path` occurrence to position 0 of an
/// already-parsed field list (preserving the order — and any duplicates —
/// of the other fields). Used by `ai-history get -o` / `ai-history list -i -o` so piping
/// output back into another `ai-history` invocation finds the path in the first
/// column regardless of where the user wrote it (`-o title,path`
/// round-trips the same as `-o path,title`). Duplicate `path` entries are
/// preserved so `-o title,path,path` still emits the requested column count.
pub fn hoist_path_first(mut fields: Vec<Field>) -> Vec<Field> {
    let Some(idx) = fields.iter().position(|f| *f == Field::Path) else {
        return fields;
    };
    if idx == 0 {
        return fields;
    }
    let path = fields.remove(idx);
    fields.insert(0, path);
    fields
}

fn parse_field_list<F: FromStr<Err = String>>(s: &str) -> Result<Vec<F>, String> {
    let mut fields = Vec::new();
    for name in s.split(',') {
        let name = name.trim();
        if name.is_empty() {
            continue;
        }
        fields.push(F::from_str(name)?);
    }
    Ok(fields)
}

/// Parse a time spec: "2026-03-20", "2026-03-20 15:00", "3d", "1w", "12h"
fn parse_time_spec(s: &str) -> Result<SystemTime, String> {
    // Try relative: Nd, Nw, Nh, Nm
    if let Some(delta) = parse_relative(s) {
        let dt = Local::now() - delta;
        return Ok(SystemTime::from(dt));
    }

    // Try date-time: "2026-03-20 15:00"
    if let Ok(ndt) = NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M") {
        let local = ndt.and_local_timezone(Local).single();
        if let Some(dt) = local {
            return Ok(SystemTime::from(dt));
        }
    }

    // Try date: "2026-03-20"
    if let Ok(nd) = NaiveDate::parse_from_str(s, "%Y-%m-%d") {
        let ndt = nd.and_hms_opt(0, 0, 0).unwrap();
        let local = ndt.and_local_timezone(Local).single();
        if let Some(dt) = local {
            return Ok(SystemTime::from(dt));
        }
    }

    Err(format!(
        "Invalid time spec: '{}' (expected: YYYY-MM-DD, YYYY-MM-DD HH:MM, Nd, Nw, Nh, Nm)",
        s
    ))
}

fn parse_relative(s: &str) -> Option<TimeDelta> {
    let s = s.trim();
    if s.len() < 2 {
        return None;
    }
    let (num_str, unit) = s.split_at(s.len() - 1);
    let n: i64 = num_str.parse().ok()?;
    match unit {
        "h" => TimeDelta::try_hours(n),
        "d" => TimeDelta::try_days(n),
        "w" => TimeDelta::try_weeks(n),
        "m" => n.checked_mul(30).and_then(TimeDelta::try_days),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum SearchMode {
    /// Every conversation text (user and assistant messages plus tool calls
    /// and tool output). `list -q` and `get -o matched` always use this;
    /// `search` narrows it to `user,assistant` unless `--kind` says otherwise.
    Text,
    /// User messages only (`-p`).
    Prompt,
    /// Raw session bytes, including JSON keys and metadata (`--raw-search`).
    Raw,
}

#[derive(Debug, Clone, PartialEq)]
pub enum OutputFormat {
    /// Default human output (git-log style multi-line sessions, aligned tables).
    Pretty,
    Table,
    Tsv,
    Ltsv,
    Json,
}

impl OutputFormat {
    /// `pretty` is the explicit `--format pretty`; without it the default
    /// human format is only chosen when stdout is a terminal (or paged), so a
    /// pipe keeps the machine-readable TSV.
    pub fn from_flags(json: bool, ltsv: bool, tsv: bool, table: bool, pretty: bool) -> Self {
        if json {
            OutputFormat::Json
        } else if ltsv {
            OutputFormat::Ltsv
        } else if tsv {
            OutputFormat::Tsv
        } else if table {
            OutputFormat::Table
        } else if pretty
            || crate::pager::is_active()
            || std::io::IsTerminal::is_terminal(&std::io::stdout())
        {
            OutputFormat::Pretty
        } else {
            OutputFormat::Tsv
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum SortOrder {
    Asc,
    Desc,
}

impl SortOrder {
    pub fn from_flag(asc: bool) -> Self {
        if asc { SortOrder::Asc } else { SortOrder::Desc }
    }
}

/// `--format` values: the global spelling of a command's output flags.
/// Each command accepts the subset it can produce and rejects the rest with
/// a message naming its valid values (a `param_error` to the caller).
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum FormatFlag {
    Json,
    Table,
    Tsv,
    Ltsv,
    Md,
    Pretty,
}

impl FormatFlag {
    pub fn as_str(self) -> &'static str {
        match self {
            FormatFlag::Json => "json",
            FormatFlag::Table => "table",
            FormatFlag::Tsv => "tsv",
            FormatFlag::Ltsv => "ltsv",
            FormatFlag::Md => "md",
            FormatFlag::Pretty => "pretty",
        }
    }
}

/// Translate `--format` into the legacy flags of a command whose outputs are
/// `json`, `table`, `tsv`, `ltsv` and the default human format (`pretty`).
fn apply_format(
    format: Option<FormatFlag>,
    command: &str,
    json: &mut bool,
    table: &mut bool,
    tsv: &mut bool,
    ltsv: &mut bool,
    pretty: &mut bool,
) -> Result<(), String> {
    let Some(format) = format else {
        return Ok(());
    };
    match format {
        FormatFlag::Json => *json = true,
        FormatFlag::Table => *table = true,
        FormatFlag::Tsv => *tsv = true,
        FormatFlag::Ltsv => *ltsv = true,
        // An explicit `pretty` must beat the TTY check `OutputFormat::from_flags`
        // would otherwise apply; `md` is only a `get` format.
        FormatFlag::Pretty => *pretty = true,
        FormatFlag::Md => {
            return Err(format!(
                "`{command} --format md` is not supported; valid values: json, table, tsv, ltsv, pretty"
            ));
        }
    }
    Ok(())
}

#[derive(Parser, Debug)]
#[command(
    name = "ai-history",
    version,
    about = "Search, inspect, and resume coding-agent sessions from one CLI",
    arg_required_else_help = true,
    override_help = TOP_HELP_TEXT
)]
pub struct Cli {
    #[command(flatten)]
    pub filter: FilterArgs,

    #[command(flatten)]
    pub ia: InteractiveArgs,

    #[command(subcommand)]
    pub command: Commands,
}

#[derive(Subcommand, Debug)]
pub enum Commands {
    /// List sessions
    #[command(override_help = LIST_HELP_TEXT)]
    List(ListArgs),

    /// Show matching passages from conversations and tool input/output
    #[command(override_help = MATCH_SEARCH_HELP_TEXT)]
    Search(MatchSearchArgs),

    /// List known projects
    #[command(override_help = PROJECTS_HELP_TEXT)]
    Projects(ProjectsArgs),

    /// Read one session transcript
    #[command(override_help = GET_HELP_TEXT)]
    Get(GetArgs),

    /// Resume an agent session
    #[command(override_help = RESUME_HELP_TEXT)]
    Resume(ResumeArgs),

    /// List the supported agents with their session counts
    #[command(override_help = AGENTS_HELP_TEXT)]
    Agents(AgentsArgs),

    /// List agent memory files
    #[command(name = "memory", override_help = MEMORY_HELP_TEXT)]
    Memory(MemoryArgs),

    /// Check session roots, counts and dependencies
    #[command(override_help = DOCTOR_HELP_TEXT)]
    Doctor(SpecArgs),

    /// Run a real list-sessions + read-one-session round trip
    #[command(override_help = SMOKE_HELP_TEXT)]
    Smoke(SpecArgs),

    /// Generate shell completion script
    #[command(name = "completion", override_help = COMPLETION_HELP_TEXT)]
    Completion(CompletionArgs),

    /// Generate man page
    #[command(name = "man", override_help = MAN_HELP_TEXT)]
    Man(ManArgs),
}

/// Passage search is separate from the session-listing `ListArgs`.
#[derive(Parser, Debug)]
pub struct MatchSearchArgs {
    /// Search only these structural kinds (comma-separated)
    #[arg(long, value_enum, value_delimiter = ',')]
    pub kind: Vec<crate::agents::entries::SearchKind>,

    /// Case-insensitive regular expression (or use -q)
    #[arg(value_name = "PATTERN")]
    pub pattern: Option<String>,

    /// Output one JSON object per occurrence
    #[arg(long, conflicts_with = "tsv")]
    pub json: bool,

    /// Output TSV without a header (default when piped)
    #[arg(long)]
    pub tsv: bool,

    /// Output format: json, tsv, pretty (alias for the flags above)
    #[arg(long = "format", value_name = "FORMAT", conflicts_with_all = ["json", "tsv"])]
    pub format: Option<FormatFlag>,

    /// Set by an explicit `--format pretty`: force the multi-line blocks even
    /// when stdout is not a terminal.
    #[arg(skip)]
    pub pretty: bool,

    /// Show full log paths and search-fragment/byte positions in terminal output
    #[arg(short = 'v', long)]
    pub verbose: bool,

    /// Private SSH transport: include the match range within the excerpt.
    #[arg(long, hide = true, requires = "json")]
    pub(crate) search_wire: bool,

    /// Maximum occurrences across all sessions and hosts (0 = unlimited)
    #[arg(long, default_value_t = 100)]
    pub max_matches: usize,

    /// Maximum Unicode characters per snippet, including ellipses
    #[arg(long, default_value_t = 240, value_parser = clap::value_parser!(u32).range(1..))]
    pub snippet_length: u32,
    /// Use the disposable FTS cache at ~/.ai-history/fts.db (token queries only;
    /// builds or refreshes it first). Regex queries still scan the files.
    #[arg(long)]
    pub index: bool,

    /// Rebuild the FTS cache from scratch before searching
    #[arg(long, requires = "index")]
    pub reindex: bool,
}

impl MatchSearchArgs {
    /// Translate `--format` into the flags above.
    pub fn apply_format(&mut self) -> Result<(), String> {
        match self.format {
            None => Ok(()),
            Some(FormatFlag::Pretty) => {
                self.pretty = true;
                Ok(())
            }
            Some(FormatFlag::Json) => {
                self.json = true;
                Ok(())
            }
            Some(FormatFlag::Tsv) => {
                self.tsv = true;
                Ok(())
            }
            Some(other) => Err(format!(
                "`search --format {}` is not supported; valid values: json, tsv, pretty",
                other.as_str()
            )),
        }
    }
}

#[derive(Parser, Debug)]
pub struct ManArgs {
    /// Subcommand name (e.g. "list", "get"); omit for main page
    pub subcommand: Option<String>,

    /// Generate all man pages into a directory
    #[arg(long)]
    pub out_dir: Option<std::path::PathBuf>,
}

#[derive(Parser, Debug)]
pub struct CompletionArgs {
    /// Shell type
    #[arg(value_enum)]
    pub shell: clap_complete::Shell,
}

/// `doctor` / `smoke`: their report is always JSON, so `--json` is accepted
/// for uniformity and `--format` only takes `json`.
#[derive(Parser, Debug)]
pub struct SpecArgs {
    /// Output the report as JSON (the report is always JSON)
    #[arg(long = "json")]
    pub json: bool,

    /// Output format (only `json` is available)
    #[arg(long = "format", value_name = "FORMAT", default_value = "json", value_parser = ["json"])]
    pub format: String,
}

/// Common filter options shared across all subcommands.
#[derive(Parser, Debug)]
pub struct FilterArgs {
    /// Filter by agent name (e.g. claude, codex, gemini)
    #[arg(long = "agent", global = true)]
    pub agent: Option<String>,

    /// Filter by project name (agent-specific, use "ai-history list -o project" to see values)
    #[arg(long = "project", global = true)]
    pub project: Option<String>,

    /// Filter by session title (case-insensitive regex)
    #[arg(long = "title", global = true)]
    pub title: Option<String>,

    /// Filter by working directory (use "." for current directory)
    #[arg(short = 'd', long = "dir", global = true)]
    pub dir: Option<String>,

    /// Show all sessions (disable cwd filtering)
    #[arg(short = 'a', long = "all", global = true, conflicts_with = "dir")]
    pub all: bool,

    /// Show all sessions including all configured remotes (-a + all remotes)
    #[arg(short = 'A', global = true, conflicts_with = "dir")]
    pub all_remote: bool,

    /// Full-text search over messages and tool input/output (regex)
    #[arg(short = 'q', long = "query", global = true)]
    pub query: Option<String>,

    /// Search only user prompts (use with -q)
    #[arg(short = 'p', long = "prompt-only", global = true)]
    pub prompt_only: bool,

    /// Match every whitespace-separated word anywhere in the same message
    /// (instead of treating the query as one regex phrase)
    #[arg(long = "all-words", global = true)]
    pub all_words: bool,

    /// Search the raw session files, including metadata (use with -q)
    #[arg(long = "raw-search", global = true, conflicts_with = "prompt_only")]
    pub raw_search: bool,

    /// Max session files to scan (NOT the number of rows returned; -n alias; 0 = no limit)
    #[arg(short = 'n', long = "scan", default_value_t = 0, global = true)]
    pub scan: usize,

    /// Show sessions newer than date (e.g. "2026-03-20", "3d", "1w", "2m" = ~60 days)
    #[arg(long = "since", global = true)]
    pub since: Option<String>,

    /// Show sessions older than date (e.g. "2026-03-20", "3d", "1w", "2m" = ~60 days)
    #[arg(long = "until", global = true)]
    pub until: Option<String>,

    /// Show only currently running sessions (Claude, Codex, Copilot, Grok)
    #[arg(long = "running", global = true)]
    pub running: bool,

    /// Hide sessions the agent has archived (Codex)
    #[arg(long = "no-archived", global = true)]
    pub no_archived: bool,

    /// Include subagent sessions (spawned by another session)
    #[arg(long = "subagents", global = true)]
    pub subagents: bool,

    /// Include sessions from a remote host (repeatable; name must match [remotes.*] in ~/.ai-historyrc)
    #[arg(long = "remote", global = true, conflicts_with = "dir")]
    pub remote: Vec<String>,

    /// Force colored output (even through pipes)
    #[arg(long = "color", conflicts_with = "no_color", global = true)]
    pub color: bool,

    /// Disable colored output
    #[arg(long = "no-color", conflicts_with = "color", global = true)]
    pub no_color: bool,

    /// Disable automatic pager
    #[arg(long = "no-pager", global = true)]
    pub no_pager: bool,

    /// Show debug info (glob expansion, scan counts, timing) on stderr
    #[arg(long = "debug", global = true)]
    pub debug: bool,
}

impl FilterArgs {
    /// Compile `--title` into a case-insensitive regex. Titles are derived
    /// metadata, so this filters after resolution rather than during the scan.
    pub fn title_regex(&self) -> Result<Option<regex::Regex>, String> {
        let Some(pattern) = self.title.as_deref() else {
            return Ok(None);
        };
        regex::Regex::new(&format!("(?i){pattern}"))
            .map(Some)
            .map_err(|e| format!("Invalid --title regex: {e}"))
    }

    pub fn to_filters(&self) -> Vec<FieldFilter> {
        let mut filters = FieldFilter::from_options(&self.agent, &self.project);
        if self.all || self.all_remote {
            // --all / -A: no cwd filter
        } else if let Some(d) = &self.dir {
            let dir = Self::resolve_dir(d);
            filters.push(FieldFilter {
                field: Field::Cwd,
                value: dir,
            });
        } else {
            // Default: filter by current directory
            let dir = Self::resolve_dir(".");
            filters.push(FieldFilter {
                field: Field::Cwd,
                value: dir,
            });
        }
        filters
    }

    pub fn search_mode(&self) -> SearchMode {
        if self.prompt_only {
            SearchMode::Prompt
        } else if self.raw_search {
            SearchMode::Raw
        } else {
            SearchMode::Text
        }
    }

    /// Parse --since into a SystemTime lower bound
    pub fn since_time(&self) -> Result<Option<std::time::SystemTime>, String> {
        self.since.as_ref().map(|s| parse_time_spec(s)).transpose()
    }

    /// Parse --until into a SystemTime upper bound
    pub fn until_time(&self) -> Result<Option<std::time::SystemTime>, String> {
        self.until.as_ref().map(|s| parse_time_spec(s)).transpose()
    }

    pub fn resolve_dir(d: &str) -> String {
        if d == "." {
            std::env::current_dir()
                .ok()
                .and_then(|p| std::fs::canonicalize(&p).ok())
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_else(|| d.to_string())
        } else {
            std::fs::canonicalize(d)
                .ok()
                .or_else(|| {
                    // Strip surrounding quotes (e.g. from fzf preview passing shell-quoted paths)
                    let stripped = crate::output::strip_quotes(d);
                    if stripped != d {
                        std::fs::canonicalize(stripped).ok()
                    } else {
                        None
                    }
                })
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_else(|| d.to_string())
        }
    }
}

/// Common options shared by list and fuzzy.
#[derive(Parser, Debug)]
pub struct CommonArgs {
    /// Select output fields (comma-separated, replaces defaults)
    #[arg(short = 'o', long = "fields")]
    pub fields: Option<String>,
}

impl CommonArgs {
    pub fn parse_fields(&self) -> Result<Option<Vec<Field>>, String> {
        self.fields
            .as_ref()
            .map(|f| parse_field_list(f))
            .transpose()
    }
}

#[derive(Parser, Debug)]
pub struct ResumeArgs {
    #[command(flatten)]
    pub common: CommonArgs,

    /// Print the resolved resume command and exit (read-only; does not execute)
    #[arg(long = "print")]
    pub print: bool,

    /// Session ID or path
    pub session: Option<String>,

    /// Use LTSV format for interactive selector display
    #[arg(long = "ltsv")]
    pub ltsv: bool,

    /// Extra arguments passed to the agent command (after --)
    #[arg(last = true)]
    pub extra_args: Vec<String>,
}

#[derive(Parser, Debug)]
pub struct AgentsArgs {
    /// Output as table (default on TTY)
    #[arg(long = "table", conflicts_with_all = ["tsv", "ltsv", "json"])]
    table: bool,

    /// Output as TSV (tab-separated values; default when piped)
    #[arg(long = "tsv", conflicts_with_all = ["table", "ltsv", "json"])]
    pub tsv: bool,

    /// Output as LTSV (Labeled Tab-Separated Values)
    #[arg(long = "ltsv", conflicts_with_all = ["table", "json", "tsv"])]
    pub ltsv: bool,

    /// Output as JSON Lines
    #[arg(long = "json", conflicts_with_all = ["table", "ltsv", "tsv"])]
    pub json: bool,

    /// Output format: json, table, tsv, ltsv, pretty (alias for the flags above)
    #[arg(long = "format", value_name = "FORMAT", conflicts_with_all = ["table", "tsv", "ltsv", "json"])]
    pub format: Option<FormatFlag>,

    /// Set by an explicit `--format pretty`: force the human layout even when
    /// stdout is not a terminal.
    #[arg(skip)]
    pretty: bool,
}

impl AgentsArgs {
    pub fn output_format(&self) -> OutputFormat {
        OutputFormat::from_flags(self.json, self.ltsv, self.tsv, self.table, self.pretty)
    }

    /// Translate `--format` into the flags above.
    pub fn apply_format(&mut self) -> Result<(), String> {
        apply_format(
            self.format,
            "agents",
            &mut self.json,
            &mut self.table,
            &mut self.tsv,
            &mut self.ltsv,
            &mut self.pretty,
        )
    }

    pub fn wants_pager(&self) -> bool {
        !self.json && !self.ltsv && !self.tsv && !self.table
    }
}

mod fields;
pub use fields::*;
mod list;
pub use list::*;
mod get;
pub use get::*;
mod catalog;
pub use catalog::*;

#[cfg(test)]
mod tests;
