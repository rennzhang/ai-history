use std::collections::BTreeMap;
use std::str::FromStr;
use std::time::SystemTime;

use chrono::{Local, NaiveDate, NaiveDateTime, TimeDelta};
use clap::{Parser, Subcommand, ValueEnum};
use const_format::concatcp;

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Field {
    Agent,
    Project,
    ProjectRaw,
    ModifiedAt,
    FileMtime,
    CreatedAt,
    Title,
    FirstPrompt,
    LastPrompt,
    Prompts,
    Responses,
    Messages,
    Transcript,
    Matched,
    Path,
    Cwd,
    Id,
    ResumeCmd,
    Turns,
    Size,
    Running,
    Pid,
    Archived,
    ParentId,
}

impl Field {
    pub fn name(&self) -> &'static str {
        match self {
            Field::Agent => "agent",
            Field::Project => "project",
            Field::ProjectRaw => "project_raw",
            Field::ModifiedAt => "modified_at",
            Field::FileMtime => "file_mtime",
            Field::CreatedAt => "created_at",
            Field::Title => "title",
            Field::FirstPrompt => "first_prompt",
            Field::LastPrompt => "last_prompt",
            Field::Prompts => "prompts",
            Field::Responses => "responses",
            Field::Messages => "messages",
            Field::Transcript => "transcript",
            Field::Matched => "matched",
            Field::Path => "path",
            Field::Cwd => "cwd",
            Field::Id => "id",
            Field::ResumeCmd => "resume_cmd",
            Field::Turns => "turns",
            Field::Size => "size",
            Field::Running => "running",
            Field::Pid => "pid",
            Field::Archived => "archived",
            Field::ParentId => "parent_id",
        }
    }

    pub fn all() -> Vec<Field> {
        vec![
            Field::Agent,
            Field::Project,
            Field::ProjectRaw,
            Field::ModifiedAt,
            Field::FileMtime,
            Field::CreatedAt,
            Field::Title,
            Field::FirstPrompt,
            Field::LastPrompt,
            Field::Prompts,
            Field::Responses,
            Field::Messages,
            Field::Transcript,
            Field::Matched,
            Field::Path,
            Field::Cwd,
            Field::Id,
            Field::ResumeCmd,
            Field::Turns,
            Field::Size,
            Field::Running,
            Field::Pid,
            Field::Archived,
            Field::ParentId,
        ]
    }

    pub fn all_names() -> &'static str {
        "agent, project, project_raw, modified_at, file_mtime, created_at, title, first_prompt, last_prompt, prompts, responses, messages, transcript, matched, path, cwd, id, resume_cmd, turns, size, running, pid, archived, parent_id"
    }

    pub fn description(&self) -> &'static str {
        match self {
            Field::Agent => "Agent name",
            Field::Project => "Normalized project name (usually basename of cwd)",
            Field::ProjectRaw => "Agent-native project identifier",
            Field::ModifiedAt => "Session activity time (agent-normalized; what --since/--until filter on)",
            Field::FileMtime => "Session file modification time (raw; never used for filtering)",
            Field::CreatedAt => "Session created time",
            Field::Title => "Session title or first prompt",
            Field::FirstPrompt => "First user prompt",
            Field::LastPrompt => "Last user prompt",
            Field::Prompts => "User prompts as JSON array",
            Field::Responses => "Agent responses as JSON array",
            Field::Messages => "All messages as JSON array [{role, text}, ...]",
            Field::Transcript => "Joined transcript text",
            Field::Matched => "Matching excerpts for QUERY",
            Field::Path => "Session file path",
            Field::Cwd => "Session working directory",
            Field::Id => "Agent-specific session id (for get and resume)",
            Field::ResumeCmd => "Shell command to resume",
            Field::Turns => "User prompt count",
            Field::Size => "Session file size in bytes",
            Field::Running => "Whether the session is currently running",
            Field::Pid => "PID of running agent process",
            Field::Archived => "Whether the agent archived the session (Codex)",
            Field::ParentId => "Id of the session that spawned this subagent session",
        }
    }

    pub fn example(&self) -> &'static str {
        match self {
            Field::Agent => "claude",
            Field::Project => "myapp",
            Field::ProjectRaw => "Users-you-src-myapp",
            Field::ModifiedAt => "2026-03-20 10:30",
            Field::FileMtime => "2026-03-20 10:31",
            Field::CreatedAt => "2026-03-20 09:00",
            Field::Title => "fix auth token handling",
            Field::FirstPrompt => "fix the auth bug in login.rs",
            Field::LastPrompt => "looks good, ship it",
            Field::Prompts => "[\"fix the auth bug\",\"ship it\"]",
            Field::Responses => "[\"I'll fix the token...\",\"Done!\"]",
            Field::Messages => {
                "[{\"role\":\"user\",\"text\":\"fix auth\"},{\"role\":\"assistant\",\"text\":\"Done!\"}]"
            }
            Field::Transcript => "User: fix the auth bug...",
            Field::Matched => "...auth token was expired...",
            Field::Path => "~/.claude/projects/-myapp/abc.jsonl",
            Field::Cwd => "/Users/you/src/myapp",
            Field::Id => "abc12345-...",
            Field::ResumeCmd => "cd '/path' && 'claude' '--resume' 'id'",
            Field::Turns => "12",
            Field::Size => "34567",
            Field::Running => "true",
            Field::Pid => "12345",
            Field::Archived => "false",
            Field::ParentId => "abc12345-...",
        }
    }

    /// Whether this field should be compared numerically when sorting.
    pub fn is_numeric(&self) -> bool {
        matches!(self, Field::Turns | Field::Size | Field::Pid)
    }
}

impl FromStr for Field {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "agent" => Ok(Field::Agent),
            "project" => Ok(Field::Project),
            "project_raw" => Ok(Field::ProjectRaw),
            "modified_at" => Ok(Field::ModifiedAt),
            "file_mtime" => Ok(Field::FileMtime),
            "created_at" => Ok(Field::CreatedAt),
            "title" => Ok(Field::Title),
            "first_prompt" => Ok(Field::FirstPrompt),
            "last_prompt" => Ok(Field::LastPrompt),
            "prompts" => Ok(Field::Prompts),
            "responses" => Ok(Field::Responses),
            "messages" => Ok(Field::Messages),
            "transcript" => Ok(Field::Transcript),
            "matched" => Ok(Field::Matched),
            "path" => Ok(Field::Path),
            "cwd" => Ok(Field::Cwd),
            "id" => Ok(Field::Id),
            "resume_cmd" => Ok(Field::ResumeCmd),
            "turns" => Ok(Field::Turns),
            "size" => Ok(Field::Size),
            "running" => Ok(Field::Running),
            "pid" => Ok(Field::Pid),
            "archived" => Ok(Field::Archived),
            "parent_id" => Ok(Field::ParentId),
            _ => Err(format!(
                "unknown field '{}'. available: {}",
                s,
                Field::all_names()
            )),
        }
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
        } else if pretty || crate::pager::is_active() || std::io::IsTerminal::is_terminal(&std::io::stdout())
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
/// Those commands always support `--format` values named by `valid`.
fn apply_format<const N: usize>(
    format: Option<FormatFlag>,
    valid: [FormatFlag; N],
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
    if !valid.contains(&format) {
        let names: Vec<&str> = valid.iter().map(|f| f.as_str()).collect();
        return Err(format!(
            "`{command} --format {}` is not supported; valid values: {}",
            format.as_str(),
            names.join(", ")
        ));
    }
    match format {
        FormatFlag::Json => *json = true,
        FormatFlag::Table => *table = true,
        FormatFlag::Tsv => *tsv = true,
        FormatFlag::Ltsv => *ltsv = true,
        // An explicit `pretty` must beat the TTY check `OutputFormat::from_flags`
        // would otherwise apply; `md` is only a `get` format.
        FormatFlag::Pretty => *pretty = true,
        FormatFlag::Md => {}
    }
    Ok(())
}

/// Filter by agent/project. Builds where-filter list from --agent/--project.
#[derive(Debug, Clone)]
pub struct FieldFilter {
    pub field: Field,
    pub value: String,
}

impl FieldFilter {
    pub fn matches_all(filters: &[FieldFilter], fields: &BTreeMap<Field, String>) -> bool {
        filters
            .iter()
            .all(|f| fields.get(&f.field).map(|v| v.as_str()).unwrap_or("") == f.value)
    }

    pub fn ensure_fields(filters: &[FieldFilter], resolve_fields: &mut Vec<Field>) {
        for f in filters {
            if !resolve_fields.contains(&f.field) {
                resolve_fields.push(f.field);
            }
        }
    }

    /// Build filter list from --agent/--project options.
    pub fn from_options(agent: &Option<String>, project: &Option<String>) -> Vec<FieldFilter> {
        let mut filters = Vec::new();
        if let Some(a) = agent {
            filters.push(FieldFilter {
                field: Field::Agent,
                value: a.clone(),
            });
        }
        if let Some(p) = project {
            filters.push(FieldFilter {
                field: Field::Project,
                value: p.clone(),
            });
        }
        filters
    }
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
pub struct ListArgs {
    #[command(flatten)]
    pub common: CommonArgs,

    /// Add fields to defaults (comma-separated)
    #[arg(short = 'O', long = "extra-fields")]
    extra_fields: Option<String>,

    /// Output as one-line table (default on TTY is multi-line list format)
    #[arg(long = "table", conflicts_with_all = ["tsv", "ltsv", "json"])]
    table: bool,

    /// Output as TSV (tab-separated values; default when piped)
    #[arg(long = "tsv", conflicts_with_all = ["table", "ltsv", "json"])]
    tsv: bool,

    /// Output as LTSV (Labeled Tab-Separated Values)
    #[arg(long = "ltsv", conflicts_with_all = ["table", "json", "tsv"])]
    ltsv: bool,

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

    /// Max characters for transcript field
    #[arg(long = "transcript-limit", default_value_t = 500)]
    transcript_limit: usize,

    /// Max characters for auto-generated title (0 = no limit)
    #[arg(long = "title-limit", default_value_t = 50)]
    title_limit: usize,

    /// Sort by field (default: modified_at)
    #[arg(short = 'S', long = "sort")]
    sort: Option<String>,

    /// Sort ascending
    #[arg(long = "asc", conflicts_with = "desc")]
    asc: bool,

    /// Sort descending (default)
    #[arg(long = "desc", conflicts_with = "asc")]
    desc: bool,

    /// Max rows to return (0 = no limit); scanning continues past rejected
    /// files until the rows are found, bounded by --scan/-n
    #[arg(long = "limit", default_value_t = 0)]
    pub limit: usize,

    /// List available output fields and exit (use with --json for machine-readable output)
    #[arg(short = 'L', long = "list-fields")]
    pub field_list: bool,
}

impl ListArgs {
    /// Whether LTSV format is requested (for -i mode: selector display format).
    pub fn ltsv(&self) -> bool {
        self.ltsv
    }

    /// Translate `--format` into the flags above.
    pub fn apply_format(&mut self) -> Result<(), String> {
        apply_format(
            self.format,
            [
                FormatFlag::Json,
                FormatFlag::Table,
                FormatFlag::Tsv,
                FormatFlag::Ltsv,
                FormatFlag::Pretty,
            ],
            "list",
            &mut self.json,
            &mut self.table,
            &mut self.tsv,
            &mut self.ltsv,
            &mut self.pretty,
        )
    }

    /// Parse --sort into Field (default: ModifiedAt).
    pub fn sort_field(&self) -> Result<Field, String> {
        match self.sort.as_deref() {
            Some(s) => s.parse::<Field>(),
            None => Ok(Field::ModifiedAt),
        }
    }

    /// Whether this command should use the pager.
    pub fn wants_pager(&self) -> bool {
        !self.json && !self.ltsv && !self.tsv && !self.table && !self.field_list
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GetFormat {
    Pretty,
    Raw,
    Json,
    Md,
    Tsv,
}

/// Roles `get` can print. Search `--kind` also has tool records; this
/// filter is conversation sides only, so turn numbers stay intact.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
#[value(rename_all = "lower")]
pub enum GetRole {
    User,
    Assistant,
}

impl GetRole {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Assistant => "assistant",
        }
    }
}

#[derive(Parser, Debug)]
pub struct GetArgs {
    /// Open a position returned by search (includes tool input/output)
    #[arg(long, conflicts_with_all = ["head", "tail", "turns", "turn", "from_turn", "to_turn", "outline", "follow", "raw", "tsv", "fields", "highlight", "budget"])]
    pub at: Option<String>,

    /// Number of surrounding searchable source records (default with --at: 2)
    #[arg(short = 'C', long, requires = "at", value_parser = clap::value_parser!(u32).range(0..=1000))]
    pub context: Option<u32>,

    #[command(flatten)]
    pub common: CommonArgs,

    /// Show first N messages only (0 = all)
    #[arg(long = "head", conflicts_with = "tail")]
    pub head: Option<usize>,

    /// Show last N messages only (0 = all)
    #[arg(long = "tail")]
    pub tail: Option<usize>,

    /// Show the last N turns (a user message plus its replies; 0 = all)
    #[arg(long = "turns", conflicts_with_all = ["head", "tail"])]
    pub turns: Option<usize>,

    /// Print one line per turn; --turns N shows the newest N (default: 40)
    #[arg(long, conflicts_with_all = ["head", "tail", "turn", "at", "follow", "fields", "tsv", "budget", "max_chars"])]
    pub outline: bool,

    /// Print only turn N (1-based, the numbering --outline lists)
    #[arg(long = "turn", value_name = "N", value_parser = clap::value_parser!(u32).range(1..),
          conflicts_with_all = ["turns", "head", "tail", "outline", "at", "follow", "fields", "tsv", "from_turn", "to_turn"])]
    pub turn: Option<u32>,

    /// Show turns from N (1-based, inclusive) to --to-turn or the last turn
    #[arg(long = "from-turn", value_name = "N", value_parser = clap::value_parser!(u32).range(1..),
          conflicts_with_all = ["turn", "turns", "head", "tail", "outline", "at", "follow", "fields", "tsv"])]
    pub from_turn: Option<u32>,

    /// Show turns up to M (1-based, inclusive) starting at --from-turn or turn 1
    #[arg(long = "to-turn", value_name = "M", value_parser = clap::value_parser!(u32).range(1..),
          conflicts_with_all = ["turn", "turns", "head", "tail", "outline", "at", "follow", "fields", "tsv"])]
    pub to_turn: Option<u32>,

    /// Keep both ends of messages longer than N characters (default: 2000)
    #[arg(long = "max-chars", value_name = "N", value_parser = clap::value_parser!(u32).range(2..),
          conflicts_with_all = ["full", "fields", "tsv"])]
    pub max_chars: Option<u32>,

    /// Drop whole turns from the old end until the printed output fits N characters
    #[arg(long = "budget", value_name = "N", value_parser = clap::value_parser!(u32).range(1..),
          conflicts_with_all = ["full", "fields", "tsv"])]
    pub budget: Option<u32>,

    /// Print every message in full: no folding, no truncation, no budget
    #[arg(long, conflicts_with_all = ["max_chars", "budget"])]
    pub full: bool,

    /// Pretty-print with colors (default)
    #[arg(long = "pretty", conflicts_with_all = ["raw", "json", "md", "tsv"])]
    pretty: bool,

    /// Output raw session file content
    #[arg(long = "raw", conflicts_with_all = ["pretty", "json", "md", "tsv"])]
    raw: bool,

    /// Output normalized JSON Lines ({"role":"user","text":"..."})
    #[arg(long = "json", conflicts_with_all = ["pretty", "raw", "md", "tsv"])]
    json: bool,

    /// Output as Markdown (## User / ## Assistant headers)
    #[arg(long = "md", conflicts_with_all = ["pretty", "raw", "json", "tsv"])]
    md: bool,

    /// Output session metadata fields as TSV (use with -o; default field: title)
    #[arg(long = "tsv", conflicts_with_all = ["pretty", "raw", "json", "md"])]
    pub tsv: bool,

    /// Output format: json, tsv, md, pretty (alias for the flags above)
    #[arg(long = "format", value_name = "FORMAT", conflicts_with_all = ["pretty", "raw", "json", "md", "tsv"])]
    pub format: Option<FormatFlag>,

    /// Follow session output in real-time (like tail -f)
    #[arg(short = 'f', long = "follow")]
    pub follow: bool,

    /// Highlight matching text in pretty output (case-insensitive)
    #[arg(long = "highlight", value_name = "PATTERN", conflicts_with_all = ["raw", "json", "md"])]
    pub highlight: Option<String>,

    /// Only these conversation sides (`user`, `assistant`, comma-separated).
    /// Default: both. Turn windows still count user messages.
    #[arg(long, value_enum, value_delimiter = ',')]
    pub kind: Vec<GetRole>,

    /// Session ID or path
    pub session: Option<String>,
}

impl GetArgs {
    /// Build a GetArgs for internal use (e.g. from fuzzy selection).
    pub fn with_session(
        head: Option<usize>,
        session: Option<String>,
        highlight: Option<String>,
    ) -> Self {
        GetArgs {
            at: None,
            context: None,
            common: CommonArgs { fields: None },
            head,
            tail: None,
            turns: None,
            outline: false,
            turn: None,
            from_turn: None,
            to_turn: None,
            max_chars: None,
            budget: None,
            full: false,
            pretty: false,
            raw: false,
            json: false,
            md: false,
            tsv: false,
            format: None,
            follow: false,
            highlight,
            kind: Vec::new(),
            session,
        }
    }

    /// Translate `--format` into the flags above.
    pub fn apply_format(&mut self) -> Result<(), String> {
        match self.format {
            None => Ok(()),
            Some(FormatFlag::Json) => {
                self.json = true;
                Ok(())
            }
            Some(FormatFlag::Tsv) => {
                self.tsv = true;
                Ok(())
            }
            Some(FormatFlag::Md) => {
                self.md = true;
                Ok(())
            }
            Some(FormatFlag::Pretty) => {
                self.pretty = true;
                Ok(())
            }
            Some(other) => Err(format!(
                "`get --format {}` is not supported; valid values: json, tsv, md, pretty",
                other.as_str()
            )),
        }
    }

    pub fn format(&self) -> GetFormat {
        if self.raw {
            GetFormat::Raw
        } else if self.json {
            GetFormat::Json
        } else if self.md {
            GetFormat::Md
        } else if self.tsv {
            GetFormat::Tsv
        } else {
            GetFormat::Pretty
        }
    }

    /// Whether this command should use the pager.
    pub fn wants_pager(&self) -> bool {
        if self.follow {
            return false;
        }
        // Metadata mode (-o or --tsv) emits a single short TSV line — never page.
        if self.common.fields.is_some() || self.tsv {
            return false;
        }
        matches!(self.format(), GetFormat::Pretty | GetFormat::Md)
    }

    /// Parse -o fields for metadata output mode.
    /// -o implies metadata mode (TSV output). --tsv without -o defaults to title.
    /// Returns an error when -o is combined with transcript-only flags
    /// (--raw/--json/--md/--follow); those would otherwise be silently ignored.
    /// `Field::Path` is hoisted to the first column when present so the output
    /// can be piped back into `ai-history get`/`ai-history resume` (which read the first
    /// TSV field as the session reference).
    pub fn meta_fields(&self) -> Result<Option<Vec<Field>>, String> {
        let explicit = self.common.fields.is_some();
        let fields = match self.common.parse_fields()? {
            Some(fields) if fields.is_empty() => {
                return Err("-o/--fields requires at least one field name (got empty list)".into());
            }
            Some(fields) => Some(hoist_path_first(fields)),
            None if self.tsv => Some(vec![Field::Title]),
            None => None,
        };
        if fields.is_some() {
            // --tsv already conflicts with raw/json/md at the clap level; the
            // remaining gap is `-o` without `--tsv`, plus `--head` / `--pretty`
            // which only apply to transcript output. Reject explicitly so
            // mistakes in scripts don't get silently swallowed.
            if explicit && (self.raw || self.json || self.md || self.pretty) {
                return Err(
                    "-o/--fields cannot be combined with --raw/--json/--md/--pretty \
                     (these flags select transcript output; metadata mode is implied by -o)"
                        .into(),
                );
            }
            if self.follow {
                return Err(
                    "-o/--fields and --tsv cannot be combined with --follow \
                     (metadata mode emits a single line; --follow only applies to pretty transcript)"
                        .into(),
                );
            }
            if self.head.is_some()
                || self.tail.is_some()
                || self.turns.is_some()
                || self.from_turn.is_some()
                || self.to_turn.is_some()
            {
                return Err(
                    "-o/--fields and --tsv cannot be combined with \
                     --head/--tail/--turns/--from-turn/--to-turn \
                     (metadata mode emits one line per session; those flags only \
                     limit transcript messages)"
                        .into(),
                );
            }
            if self.highlight.is_some() {
                return Err(
                    "-o/--fields and --tsv cannot be combined with --highlight \
                     (metadata mode emits TSV without ANSI; --highlight only applies to pretty transcript)"
                        .into(),
                );
            }
            // `messages` / `prompts` / `responses` serialize the whole
            // conversation (megabytes on a long session), so they take an
            // explicit `--full`: the flag that already means "print it all".
            const HEAVY: [Field; 3] = [Field::Messages, Field::Prompts, Field::Responses];
            let heavy: Vec<&str> = fields
                .as_deref()
                .unwrap_or_default()
                .iter()
                .filter(|field| HEAVY.contains(*field))
                .map(|field| field.name())
                .collect();
            if !heavy.is_empty() && !self.full {
                return Err(format!(
                    "-o {} requires --full (these fields parse and print the whole session body)",
                    heavy.join(",")
                ));
            }
        }
        Ok(fields)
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
            [
                FormatFlag::Json,
                FormatFlag::Table,
                FormatFlag::Tsv,
                FormatFlag::Ltsv,
                FormatFlag::Pretty,
            ],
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

/// Interactive mode options (fuzzy finder).
#[derive(Parser, Debug)]
pub struct InteractiveArgs {
    /// Interactive mode via fuzzy finder (like git rebase -i)
    #[arg(short = 'i', long = "interactive", global = true)]
    pub interactive: bool,

    /// Selector executable path (for -i mode; default: $AI_HISTORY_SELECTOR or fzf)
    #[arg(short = 's', global = true, requires = "interactive")]
    pub selector: Option<String>,

    /// Disable preview in interactive mode
    #[arg(long = "no-preview", global = true, requires = "interactive")]
    pub no_preview: bool,

    /// Override display columns in interactive selector (comma-separated field names)
    #[arg(long = "interactive-display", global = true, requires = "interactive")]
    pub interactive_display: Option<String>,
}

impl InteractiveArgs {
    /// Parse `--interactive-display` for the picker.
    ///
    /// `allow_matched` controls whether `Field::Matched` may appear. `ai-history get
    /// -i` runs the picker through query-aware ResolveOpts so `matched`
    /// populates correctly there. `ai-history list -i` still uses the cheap
    /// `default_with_title_limit(30)` opts for the picker pass, so `matched`
    /// would always be empty and `pipeline.rs` would drop every candidate;
    /// reject it there.
    pub fn parse_display_fields(&self, allow_matched: bool) -> Result<Option<Vec<Field>>, String> {
        let Some(spec) = self.interactive_display.as_ref() else {
            return Ok(None);
        };
        let fields = parse_field_list::<Field>(spec)?;
        if fields.is_empty() {
            return Err(
                "--interactive-display requires at least one field name (got empty list)".into(),
            );
        }
        if fields.contains(&Field::Path) {
            return Err(
                "--interactive-display cannot include `path` (it is used as the hidden \
                 selection key, not a display column). Use a different field set."
                    .into(),
            );
        }
        if !allow_matched && fields.contains(&Field::Matched) {
            return Err(
                "--interactive-display cannot include `matched` for `ai-history list -i` \
                 (the list picker uses display-only resolve opts that don't populate \
                 this field). Use `-o matched` for post-selection output, or use \
                 `ai-history get -i --interactive-display matched` which has query-aware opts."
                    .into(),
            );
        }
        Ok(Some(fields))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ProjectField {
    Project,
    ProjectRaw,
    Cwd,
    SessionCount,
    Sessions,
    Agents,
    LastModifiedAt,
    FirstCreatedAt,
}

#[allow(dead_code)]
impl ProjectField {
    pub fn name(&self) -> &'static str {
        match self {
            ProjectField::Project => "project",
            ProjectField::ProjectRaw => "project_raw",
            ProjectField::Cwd => "cwd",
            ProjectField::SessionCount => "session_count",
            ProjectField::Sessions => "sessions",
            ProjectField::Agents => "agents",
            ProjectField::LastModifiedAt => "last_modified_at",
            ProjectField::FirstCreatedAt => "first_created_at",
        }
    }

    pub fn all() -> Vec<ProjectField> {
        vec![
            ProjectField::Project,
            ProjectField::ProjectRaw,
            ProjectField::Cwd,
            ProjectField::SessionCount,
            ProjectField::Sessions,
            ProjectField::Agents,
            ProjectField::LastModifiedAt,
            ProjectField::FirstCreatedAt,
        ]
    }

    pub fn all_names() -> &'static str {
        "project, project_raw, cwd, session_count, sessions, agents, last_modified_at, first_created_at"
    }

    pub fn description(&self) -> &'static str {
        match self {
            ProjectField::Project => "Normalized project name",
            ProjectField::ProjectRaw => "Agent-native identifiers (comma-separated)",
            ProjectField::Cwd => "Working directory",
            ProjectField::SessionCount => "Session count",
            ProjectField::Sessions => "Session details as JSON array",
            ProjectField::Agents => "Agent names (comma-separated)",
            ProjectField::LastModifiedAt => "Last session modified time",
            ProjectField::FirstCreatedAt => "First session created time",
        }
    }

    pub fn example(&self) -> &'static str {
        match self {
            ProjectField::Project => "myapp",
            ProjectField::ProjectRaw => "src/github.com/org/myapp",
            ProjectField::Cwd => "/home/user/src/github.com/org/myapp",
            ProjectField::SessionCount => "42",
            ProjectField::Sessions => r#"[{"agent":"claude","title":"fix auth",...}]"#,
            ProjectField::Agents => "claude, codex, gemini",
            ProjectField::LastModifiedAt => "2026-03-21 15:16",
            ProjectField::FirstCreatedAt => "2026-01-15 10:00",
        }
    }

    /// Whether this field should be compared numerically when sorting.
    pub fn is_numeric(&self) -> bool {
        matches!(self, ProjectField::SessionCount)
    }
}

impl FromStr for ProjectField {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "project" => Ok(ProjectField::Project),
            "project_raw" => Ok(ProjectField::ProjectRaw),
            "cwd" => Ok(ProjectField::Cwd),
            "session_count" => Ok(ProjectField::SessionCount),
            "sessions" => Ok(ProjectField::Sessions),
            "agents" => Ok(ProjectField::Agents),
            "last_modified_at" => Ok(ProjectField::LastModifiedAt),
            "first_created_at" => Ok(ProjectField::FirstCreatedAt),
            _ => Err(format!(
                "unknown field '{}'. available: {}",
                s,
                ProjectField::all_names()
            )),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum MemoryField {
    Agent,
    Project,
    Type,
    Name,
    Description,
    ModifiedAt,
    CreatedAt,
    Size,
    Lines,
    FileName,
    Path,
    Body,
    Matched,
}

#[allow(dead_code)]
impl MemoryField {
    pub fn name(&self) -> &'static str {
        match self {
            MemoryField::Agent => "agent",
            MemoryField::Project => "project",
            MemoryField::Type => "type",
            MemoryField::Name => "name",
            MemoryField::Description => "description",
            MemoryField::ModifiedAt => "modified_at",
            MemoryField::CreatedAt => "created_at",
            MemoryField::Size => "size",
            MemoryField::Lines => "lines",
            MemoryField::FileName => "file_name",
            MemoryField::Path => "path",
            MemoryField::Body => "body",
            MemoryField::Matched => "matched",
        }
    }

    pub fn all() -> Vec<MemoryField> {
        vec![
            MemoryField::Agent,
            MemoryField::Project,
            MemoryField::Type,
            MemoryField::Name,
            MemoryField::Description,
            MemoryField::ModifiedAt,
            MemoryField::CreatedAt,
            MemoryField::Size,
            MemoryField::Lines,
            MemoryField::FileName,
            MemoryField::Path,
            MemoryField::Body,
            MemoryField::Matched,
        ]
    }

    pub fn all_names() -> &'static str {
        "agent, project, type, name, description, modified_at, created_at, size, lines, file_name, path, body, matched"
    }

    pub fn description(&self) -> &'static str {
        match self {
            MemoryField::Agent => "Agent name",
            MemoryField::Project => "Decoded project path",
            MemoryField::Type => {
                "Memory type (instruction/rule/memory/skill, or a memory's own type such as feedback)"
            }
            MemoryField::Name => "Memory name (from frontmatter or filename)",
            MemoryField::Description => "Memory description (from frontmatter)",
            MemoryField::ModifiedAt => "File modified time",
            MemoryField::CreatedAt => "File creation time (birthtime)",
            MemoryField::Size => "File size in bytes",
            MemoryField::Lines => "Number of lines",
            MemoryField::FileName => "File name",
            MemoryField::Path => "File path",
            MemoryField::Body => "Memory body content",
            MemoryField::Matched => "Matched search snippet",
        }
    }

    pub fn is_numeric(&self) -> bool {
        matches!(self, MemoryField::Size | MemoryField::Lines)
    }

    pub fn example(&self) -> &'static str {
        match self {
            MemoryField::Agent => "claude",
            MemoryField::Project => "myapp",
            MemoryField::Type => "feedback",
            MemoryField::Name => "fzf/peco embed support keep",
            MemoryField::Description => "ahs should keep fzf/peco embedded...",
            MemoryField::ModifiedAt => "2026-03-21 15:16",
            MemoryField::CreatedAt => "2026-03-20 10:00",
            MemoryField::Size => "720",
            MemoryField::Lines => "11",
            MemoryField::FileName => "feedback_fzf_embed.md",
            MemoryField::Path => "~/.claude/projects/-Users-.../memory/feedback_fzf.md",
            MemoryField::Body => "Memory content text...",
            MemoryField::Matched => "...matched line...",
        }
    }
}

impl FromStr for MemoryField {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "agent" => Ok(MemoryField::Agent),
            "project" => Ok(MemoryField::Project),
            "type" => Ok(MemoryField::Type),
            "name" => Ok(MemoryField::Name),
            "description" => Ok(MemoryField::Description),
            "modified_at" => Ok(MemoryField::ModifiedAt),
            "created_at" => Ok(MemoryField::CreatedAt),
            "size" => Ok(MemoryField::Size),
            "lines" => Ok(MemoryField::Lines),
            "file_name" => Ok(MemoryField::FileName),
            "path" => Ok(MemoryField::Path),
            "body" => Ok(MemoryField::Body),
            "matched" => Ok(MemoryField::Matched),
            _ => Err(format!(
                "unknown field '{}'. available: {}",
                s,
                MemoryField::all_names()
            )),
        }
    }
}

#[derive(Parser, Debug)]
pub struct MemoryArgs {
    /// Select output fields (comma-separated, replaces defaults)
    #[arg(short = 'o', long = "fields")]
    pub fields: Option<String>,

    /// Add fields to defaults (comma-separated)
    #[arg(short = 'O', long = "extra-fields")]
    extra_fields: Option<String>,

    /// Output as table (default on TTY)
    #[arg(long = "table", conflicts_with_all = ["tsv", "ltsv", "json"])]
    table: bool,

    /// Output as TSV (tab-separated values; default when piped)
    #[arg(long = "tsv", conflicts_with_all = ["table", "ltsv", "json"])]
    tsv: bool,

    /// Output as LTSV (Labeled Tab-Separated Values)
    #[arg(long = "ltsv", conflicts_with_all = ["table", "json", "tsv"])]
    ltsv: bool,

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

    /// Sort by field (default: modified_at)
    #[arg(short = 'S', long = "sort")]
    sort: Option<String>,

    /// Sort ascending
    #[arg(long = "asc", conflicts_with = "desc")]
    asc: bool,

    /// Sort descending (default)
    #[arg(long = "desc", conflicts_with = "asc")]
    desc: bool,

    /// Filter by memory type (instruction/rule/memory/skill, or a memory's own type such as feedback)
    #[arg(short = 't', long = "type")]
    pub memory_type: Option<String>,

    /// List available output fields and exit (use with --json for machine-readable output)
    #[arg(short = 'L', long = "list-fields")]
    pub field_list: bool,
}

impl MemoryArgs {
    /// Translate `--format` into the flags above.
    pub fn apply_format(&mut self) -> Result<(), String> {
        apply_format(
            self.format,
            [
                FormatFlag::Json,
                FormatFlag::Table,
                FormatFlag::Tsv,
                FormatFlag::Ltsv,
                FormatFlag::Pretty,
            ],
            "memory",
            &mut self.json,
            &mut self.table,
            &mut self.tsv,
            &mut self.ltsv,
            &mut self.pretty,
        )
    }

    pub fn wants_pager(&self) -> bool {
        !self.json && !self.ltsv && !self.tsv && !self.table && !self.field_list
    }
}

#[derive(Debug)]
pub struct MemoryResolvedArgs {
    pub fields: Vec<MemoryField>,
    pub output_format: OutputFormat,
    pub sort_order: SortOrder,
    pub sort_field: MemoryField,
    pub memory_type: Option<String>,
}

impl MemoryResolvedArgs {
    pub fn from_args(raw: MemoryArgs) -> Result<Self, String> {
        let output_format =
            OutputFormat::from_flags(raw.json, raw.ltsv, raw.tsv, raw.table, raw.pretty);
        let sort_order = SortOrder::from_flag(raw.asc);
        let sort_field = match raw.sort.as_deref() {
            Some(s) => s.parse::<MemoryField>()?,
            None => MemoryField::ModifiedAt,
        };

        let default_fields = vec![
            MemoryField::Agent,
            MemoryField::Project,
            MemoryField::Type,
            MemoryField::Name,
            MemoryField::ModifiedAt,
            MemoryField::Description,
        ];
        let fields = if let Some(ref f) = raw.fields {
            parse_field_list(f)?
        } else if let Some(ref f) = raw.extra_fields {
            let mut fields = default_fields;
            fields.extend(parse_field_list::<MemoryField>(f)?);
            fields
        } else {
            default_fields
        };

        Ok(MemoryResolvedArgs {
            fields,
            output_format,
            sort_order,
            sort_field,
            memory_type: raw.memory_type,
        })
    }

    /// Build args for `ai-history memory -i` (includes Path for key; sort matches list output).
    pub fn from_args_interactive(raw: &MemoryArgs) -> Result<Self, String> {
        let sort_order = SortOrder::Desc;
        let sort_field = match raw.sort.as_deref() {
            Some(s) => s.parse::<MemoryField>()?,
            None => MemoryField::ModifiedAt,
        };

        let mut fields: Vec<MemoryField> = if let Some(ref f) = raw.fields {
            parse_field_list(f)?
        } else {
            vec![
                MemoryField::Agent,
                MemoryField::Project,
                MemoryField::Type,
                MemoryField::Name,
                MemoryField::ModifiedAt,
            ]
        };

        // Ensure Path is always present (used as key for selection)
        if !fields.contains(&MemoryField::Path) {
            fields.insert(0, MemoryField::Path);
        } else if fields[0] != MemoryField::Path {
            fields.retain(|&x| x != MemoryField::Path);
            fields.insert(0, MemoryField::Path);
        }

        Ok(MemoryResolvedArgs {
            fields,
            output_format: OutputFormat::Tsv,
            sort_order,
            sort_field,
            memory_type: raw.memory_type.clone(),
        })
    }
}

#[derive(Parser, Debug)]
pub struct ProjectsArgs {
    /// Select output fields (comma-separated, replaces defaults)
    #[arg(short = 'o', long = "fields")]
    pub fields: Option<String>,

    /// Add fields to defaults (comma-separated)
    #[arg(short = 'O', long = "extra-fields")]
    extra_fields: Option<String>,

    /// Output as table (default on TTY)
    #[arg(long = "table", conflicts_with_all = ["tsv", "ltsv", "json"])]
    table: bool,

    /// Output as TSV (tab-separated values; default when piped)
    #[arg(long = "tsv", conflicts_with_all = ["table", "ltsv", "json"])]
    tsv: bool,

    /// Output as LTSV (Labeled Tab-Separated Values)
    #[arg(long = "ltsv", conflicts_with_all = ["table", "json", "tsv"])]
    ltsv: bool,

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

    /// Sort by field (default: last_modified_at)
    #[arg(short = 'S', long = "sort")]
    sort: Option<String>,

    /// Sort ascending
    #[arg(long = "asc", conflicts_with = "desc")]
    asc: bool,

    /// Sort descending (default)
    #[arg(long = "desc", conflicts_with = "asc")]
    desc: bool,

    /// List available output fields and exit (use with --json for machine-readable output)
    #[arg(short = 'L', long = "list-fields")]
    pub field_list: bool,
}

impl ProjectsArgs {
    /// Whether LTSV format is requested (for -i mode: selector display format).
    pub fn ltsv(&self) -> bool {
        self.ltsv
    }

    /// Translate `--format` into the flags above.
    pub fn apply_format(&mut self) -> Result<(), String> {
        apply_format(
            self.format,
            [
                FormatFlag::Json,
                FormatFlag::Table,
                FormatFlag::Tsv,
                FormatFlag::Ltsv,
                FormatFlag::Pretty,
            ],
            "project",
            &mut self.json,
            &mut self.table,
            &mut self.tsv,
            &mut self.ltsv,
            &mut self.pretty,
        )
    }

    pub fn wants_pager(&self) -> bool {
        !self.json && !self.ltsv && !self.tsv && !self.table && !self.field_list
    }
}

#[derive(Debug)]
pub struct ProjectsResolvedArgs {
    pub fields: Vec<ProjectField>,
    pub output_format: OutputFormat,
    pub sort_order: SortOrder,
    pub sort_field: ProjectField,
}

impl ProjectsResolvedArgs {
    pub fn from_args(raw: ProjectsArgs) -> Result<Self, String> {
        let output_format =
            OutputFormat::from_flags(raw.json, raw.ltsv, raw.tsv, raw.table, raw.pretty);
        let sort_order = SortOrder::from_flag(raw.asc);
        let sort_field = match raw.sort.as_deref() {
            Some(s) => s.parse::<ProjectField>()?,
            None => ProjectField::LastModifiedAt,
        };

        let default_fields = vec![
            ProjectField::Project,
            ProjectField::SessionCount,
            ProjectField::LastModifiedAt,
            ProjectField::Agents,
        ];
        let fields = if let Some(ref f) = raw.fields {
            parse_field_list(f)?
        } else if let Some(ref f) = raw.extra_fields {
            let mut fields = default_fields;
            fields.extend(parse_field_list::<ProjectField>(f)?);
            fields
        } else {
            default_fields
        };

        Ok(ProjectsResolvedArgs {
            fields,
            output_format,
            sort_order,
            sort_field,
        })
    }

    /// Build args for `ai-history projects -i` (includes cwd for the first column; sort matches list output).
    pub fn from_interactive(raw: &ProjectsArgs) -> Result<Self, String> {
        let sort_order = SortOrder::Desc;
        let sort_field = match raw.sort.as_deref() {
            Some(s) => s.parse::<ProjectField>()?,
            None => ProjectField::LastModifiedAt,
        };

        let mut fields: Vec<ProjectField> = if let Some(ref f) = raw.fields {
            parse_field_list(f)?
        } else {
            vec![
                ProjectField::Project,
                ProjectField::SessionCount,
                ProjectField::LastModifiedAt,
            ]
        };

        if !fields.contains(&ProjectField::Cwd) {
            fields.insert(0, ProjectField::Cwd);
        } else if fields[0] != ProjectField::Cwd {
            fields.retain(|&x| x != ProjectField::Cwd);
            fields.insert(0, ProjectField::Cwd);
        }

        Ok(ProjectsResolvedArgs {
            fields,
            output_format: OutputFormat::Tsv,
            sort_order,
            sort_field,
        })
    }
}

#[derive(Debug)]
pub struct Args {
    pub search_mode: SearchMode,
    pub output_format: OutputFormat,
    pub fields: Vec<Field>,
    /// Max session files to scan (`--scan` / `-n`).
    pub scan: usize,
    /// Max rows to return (`--limit`); 0 = no limit.
    pub row_limit: usize,
    pub sort_order: SortOrder,
    pub sort_field: Field,
    pub query: String,
    pub transcript_limit: usize,
    pub title_limit: usize,
    pub filters: Vec<FieldFilter>,
    /// Compiled `--title` filter; applied after the title is resolved.
    pub title_re: Option<regex::Regex>,
    /// Treat the query as whitespace-separated words that must all appear.
    pub all_words: bool,
    pub since: Option<SystemTime>,
    pub until: Option<SystemTime>,
    pub running: bool,
}

impl Args {
    pub fn from_list_args(raw: ListArgs, filter: &FilterArgs) -> Result<Self, String> {
        let query = filter.query.clone().unwrap_or_default();
        let search_mode = filter.search_mode();
        let output_format =
            OutputFormat::from_flags(raw.json, raw.ltsv, raw.tsv, raw.table, raw.pretty);
        let sort_order = SortOrder::from_flag(raw.asc);
        let sort_field = match raw.sort.as_deref() {
            Some(s) => s.parse::<Field>()?,
            None => Field::ModifiedAt,
        };

        let default_fields = if output_format == OutputFormat::Pretty {
            if !query.is_empty() {
                vec![
                    Field::Agent,
                    Field::Project,
                    Field::Cwd,
                    Field::CreatedAt,
                    Field::ModifiedAt,
                    Field::Title,
                    Field::FirstPrompt,
                    Field::Matched,
                    Field::Id,
                ]
            } else {
                vec![
                    Field::Agent,
                    Field::Project,
                    Field::Cwd,
                    Field::CreatedAt,
                    Field::ModifiedAt,
                    Field::Title,
                    Field::FirstPrompt,
                    Field::Id,
                ]
            }
        } else if !query.is_empty() {
            vec![
                Field::Agent,
                Field::Project,
                Field::ModifiedAt,
                Field::Size,
                Field::Title,
                Field::Matched,
                Field::Id,
            ]
        } else {
            vec![
                Field::Agent,
                Field::Project,
                Field::ModifiedAt,
                Field::Size,
                Field::Title,
                Field::Id,
            ]
        };
        let fields = if let Some(fields) = raw.common.parse_fields()? {
            fields
        } else if let Some(ref f) = raw.extra_fields {
            let mut fields = default_fields;
            fields.extend(parse_field_list::<Field>(f)?);
            fields
        } else {
            default_fields
        };

        let since = filter.since_time()?;
        let until = filter.until_time()?;
        let title_re = filter.title_regex()?;
        let title_limit = if output_format == OutputFormat::Pretty {
            0
        } else {
            raw.title_limit
        };

        Ok(Args {
            search_mode,
            output_format,
            fields,
            scan: filter.scan,
            row_limit: raw.limit,
            sort_order,
            sort_field,
            query,
            transcript_limit: raw.transcript_limit,
            title_limit,
            filters: filter.to_filters(),
            title_re,
            all_words: filter.all_words,
            since,
            until,
            running: filter.running,
        })
    }
}

const TOP_HELP_TEXT: &str = r#"Search, inspect, and resume coding-agent sessions from one CLI
(read-only except `resume`). Defaults to the current directory; use -a for all.

Usage:
  ai-history <COMMAND> [OPTIONS]
  ai-history get <SESSION> --turns 5 --md
  ai-history list -a -q "auth" -o id,project,modified_at

Commands:
  list                List sessions (filter sessions with -q)
  search              Show matching passages (messages and tool input/output)
  get                 Read one session transcript or its metadata
  projects            List known projects
  agents              List supported agents with session counts
  memory              List agent memory and instruction files
  resume              Resume a session (the only command that starts an agent)
  doctor              Check session roots, counts and dependencies
  smoke               Run a real list-sessions + read-one-session round trip
  completion          Shell completion script
  man                 Man page

Output:
  --format <FORMAT>       json, table, tsv, ltsv, md, pretty (per command; see
                          `<COMMAND> --help` for the subset it can print)
  --json/--table/--tsv/--ltsv    Legacy per-command format flags
  Machine mode stdout is JSON; failures print an `ok:false` envelope there.
  Exit codes: 0 ok, 1 error, 2 param, 3 not found, 4 permission, 5 conflict.

Global options:
  -a, --all / -A          All sessions (default: cwd; -A adds configured remotes)
  --agent <NAME>          Filter by agent name (e.g. claude, codex, gemini)
  --project <NAME>        Filter by project name
  --title <REGEX>         Filter by session title (case-insensitive regex)
  -d, --dir <PATH>        Filter by working directory (default: current directory)
  -q, --query <REGEX>     Search messages and tool input/output (regex, case-insensitive)
  --all-words             Require every query word to appear (any order)
  -p / --raw-search       Only prompts / raw session bytes (use with -q)
  -n, --scan N            Max session files to scan (NOT the row count; 0 = no limit)
  -i, --interactive       Interactive mode via fuzzy finder (fzf/sk)
  -s <CMD>                Override fuzzy selector (default: $AI_HISTORY_SELECTOR or fzf)
  --no-preview            Disable preview in interactive mode
  --interactive-display <FIELDS>  Display columns in the fuzzy finder (list -i / get -i)
  --running               Show only currently running sessions (Claude, Codex, Copilot, Grok)
  --no-archived           Hide sessions the agent has archived (Codex)
  --subagents             Include subagent sessions (spawned by another session)
  --remote <NAME>         Include sessions from remote host (see ~/.ai-historyrc [remotes.*])
  --since <SPEC>          Show sessions newer than (e.g. "2026-03-20", "3d", "1w", "2m")
  --until <SPEC>          Show sessions older than (e.g. "2026-03-20", "3d", "1w", "2m")
  --color / --no-color    Force / disable colored output
  --no-pager / --debug    Disable pager / show debug info on stderr
  -h, --help / -V, --version    This help / the version

Examples:
  ai-history list                     # latest sessions for the current directory
  ai-history list -a -q "auth"        # search across all known sessions
  ai-history get -a --tail 20 --md    # last 20 messages of the newest session
  ai-history doctor --format json     # check session roots and dependencies

Configuration:
  ~/.ai-historyrc (TOML) — optional config file for agent customization and remote hosts."#;

const DOCTOR_HELP_TEXT: &str = r#"Check session roots, counts and dependencies

Usage:
  ai-history doctor [OPTIONS]

Options:
  --json                  Print the report (same as the default output)
  --format <FORMAT>       Only json is available (default: json)

Reports every active agent's session roots with the number of session files and
sessions found, plus dependency checks (readable roots, config parse, sessions
present). The report is a single JSON object on stdout:
  {"ok":true,"domain":"ai-history","version":"...","binary":"...",
   "session_roots":[{"agent":"codex","path":"...","files":N,"sessions":N}],
   "checks":[{"name":"...","ok":true,"detail":"..."}]}
Exit codes: 0 ok, 1 unavailable/internal, 2 bad arguments. When a dependency is
broken the report is {"ok":false,"error":{...}} naming the broken check.

Examples:
  ai-history doctor
  ai-history doctor --format json | jq '.session_roots'
  ai-history doctor --json | jq -e '.ok'"#;

const SMOKE_HELP_TEXT: &str = r#"Run a real list-sessions + read-one-session round trip

Usage:
  ai-history smoke [OPTIONS]

Options:
  --json                  Print the report (same as the default output)
  --format <FORMAT>       Only json is available (default: json)

Reads a multi-turn session for each of Codex and OMP. If the newest ten
files have no qualifying session, checks up to 100 files per provider.
  {"ok":true,"checks":[{"name":"...","ok":true,"detail":"..."}],
   "sample":{"codex":{"turns":N,...},"omp":{"turns":N,...}}}
Use it to confirm that discovery, parsing and output work end to end. Failing
checks are reported as {"ok":false,"error":{...}} on stdout.
Exit codes: 0 ok, 1 unavailable/internal, 2 bad arguments.

Examples:
  ai-history smoke
  ai-history smoke --format json | jq '.sample'
  ai-history smoke --json | jq -e '.ok'"#;

const GLOBAL_OPTIONS: &str = r#"Global options:
  -a, --all / -A          All sessions (default: cwd; -A adds configured remotes)
  --agent <NAME>          Filter by agent name (e.g. claude, codex, gemini)
  --project <NAME>        Filter by project name
  --title <REGEX>         Filter by session title (case-insensitive regex)
  -d, --dir <PATH>        Filter by working directory (default: current directory)
  -q, --query <REGEX>     Search messages and tool input/output (regex, case-insensitive)
  --all-words             Require every query word to appear (any order)
  -p / --raw-search       Only prompts / raw session bytes (use with -q)
  -n, --scan N            Max session files to scan (NOT the row count; 0 = no limit)
  -i, --interactive       Interactive mode via fuzzy finder (fzf/sk)
  --since / --until <SPEC>  Time range ("2026-03-20", "3d", "1w", "2m")
  --running               Show only currently running sessions
  --no-archived           Hide sessions the agent has archived (Codex)
  --subagents             Include subagent sessions
  --remote <NAME>         Include sessions from remote host (see ~/.ai-historyrc)
  --no-color, --no-pager, --debug    Output and diagnostic switches

Run `ai-history --help` for all global options, output formats and exit codes."#;

const DISPLAY_OPTIONS: &str = r#"Display options:
  --color                 Force colored output (even through pipes)
  --no-color              Disable colored output
  --no-pager              Disable automatic pager
  --debug                 Show debug info (glob expansion, scan counts, timing) on stderr"#;

const PROJECT_GLOBAL_OPTIONS: &str = concatcp!(
    r#"Global options:
  -a, --all               Show all projects (default; -a has no effect)
  -A                      Show all projects including all configured remotes
  --agent <NAME>          Filter by agent name (e.g. claude, codex, gemini)
  -d, --dir <PATH>        Filter by working directory
  -n, --scan N            Max session files to scan (NOT the row count; 0 = no limit)
  --remote <NAME>         Include projects from remote host (requires ai-history on remote; see ~/.ai-historyrc [remotes.*])
  --since <SPEC>          Show sessions newer than (e.g. "2026-03-20", "3d", "1w", "2m" = ~60 days)
  --until <SPEC>          Show sessions older than (e.g. "2026-03-20", "3d", "1w", "2m" = ~60 days)
  --subagents             Include subagent sessions (spawned by another session)

"#,
    DISPLAY_OPTIONS
);

const MEMORY_GLOBAL_OPTIONS: &str = concatcp!(
    r#"Global options:
  -a, --all               Show all memory files (disable default cwd filtering)
  -A                      Show all memory files including all configured remotes
  --agent <NAME>          Filter by agent name (e.g. claude)
  -d, --dir <PATH>        Filter by working directory (default: current directory)
  -q, --query <REGEX>     Search query (regex, case-insensitive)
  --all-words             Require every query word to appear (any order)
  --remote <NAME>         Include memory files from remote host (requires ai-history on remote; see ~/.ai-historyrc [remotes.*])
  --since <SPEC>          Show files newer than (e.g. "2026-03-20", "3d", "1w")
  --until <SPEC>          Show files older than (e.g. "2026-03-20", "3d", "1w")

"#,
    DISPLAY_OPTIONS
);

const AGENTS_GLOBAL_OPTIONS: &str = concatcp!(
    r#"Global options:
  -a, --all               Show all agents (disable default cwd filtering)
  -A                      Show all agents including all configured remotes
  --agent <NAME>          Filter by agent name (e.g. claude, codex, gemini)
  -n, --scan N            Max session files to scan (NOT the row count; 0 = no limit)
  --remote <NAME>         Include sessions from remote host (requires ai-history on remote; see ~/.ai-historyrc [remotes.*])
  --since <SPEC>          Show sessions newer than (e.g. "2026-03-20", "3d", "1w", "2m" = ~60 days)
  --until <SPEC>          Show sessions older than (e.g. "2026-03-20", "3d", "1w", "2m" = ~60 days)
  --subagents             Include subagent sessions (spawned by another session)

"#,
    DISPLAY_OPTIONS
);

const MATCH_SEARCH_HELP_TEXT: &str = concatcp!(
    "Show matching passages from conversations and tool input/output

Usage:
  ai-history search [OPTIONS] <PATTERN>
  ai-history search [OPTIONS] -q <REGEX>

Options:
  --json                  One JSON object per occurrence (JSON Lines)
  --tsv                   TSV without a header (default when piped)
  --format <FORMAT>       Output format: json, tsv, pretty (pretty forces blocks when piped)
  --kind <KINDS>          Default user,assistant; add tool-input/tool-output/unknown explicitly
  -i, --interactive       Select an occurrence, preview context, then show it
  -v, --verbose           Show full log paths and match positions on TTY
  --max-matches N         Maximum occurrences across sessions/hosts (default: 100, 0 = unlimited)
  --snippet-length N      Maximum Unicode characters per snippet (default: 240, minimum: 1)
  --index                 Use the disposable FTS cache (~/.ai-history/fts.db); token queries only
  --reindex               Rebuild that cache before searching

One result per non-overlapping regex occurrence, not per session.
Sessions are ordered by modified_at descending; occurrences are in source order.
On TTY: one block per session — \"<agent>  <project>  <modified_at>  <title>\", then
\"  <short-id> · <kind> · <snippet>\" and a \"└ 展开：\" line naming the get command
that opens it; auto-pager. Piped: plain TSV, one line per occurrence.
--verbose adds the log path and the fragment/byte positions to TTY blocks, where
\"text #N\" counts nonempty search fragments, not transcript messages. --verbose
and --color never change JSON or TSV output.
TSV columns: path, agent, project, id, text_index, match_start, match_end, snippet, kind, position, context.
JSON keeps those keys and adds \"context\": the session header line above the block.
Use the 展开 position with `ai-history get SESSION --at POSITION -C 3`.
Match offsets are 0-based UTF-8 byte offsets within the decoded search fragment.
Empty search fragments are skipped. No matches is successful with empty output.

Use PATTERN or -q, not both. Empty queries are rejected.
-p is shorthand for --kind user (all user text parts, excluding tool results).
-i uses fzf (or -s / $AI_HISTORY_SELECTOR); --no-preview disables the context preview.
-i cannot be combined with --json or --tsv. --raw-search is not supported here:
use `ai-history list -q ... --raw-search` instead.
The former `search` alias for `list` is now this command; use `list` for session lists.

Examples:
  ai-history search 'OAuth'              # matching passages in the current directory
  ai-history search 'OAuth' -a --json    # occurrences across all directories
  ai-history search -p '認証'             # user prompts only

",
    GLOBAL_OPTIONS
);

const LIST_HELP_TEXT: &str = concatcp!(
    "List sessions

Usage:
  ai-history list [OPTIONS]

Options:
  -o, --fields <FIELDS>   Select output fields (replaces defaults, see --list-fields)
                          Default: agent, project, modified_at, size, title, id
                          With -q: agent, project, modified_at, size, title, matched, id
                          `turns` is a heavy field (counts every message): opt in with
                          -O turns or -o; it costs ~10x the default listing.
  -O, --extra-fields <FIELDS>  Add fields to defaults (comma-separated)
  --limit N               Max rows to return (0 = no limit); rejected files do not
                          count, scanning continues (bounded by --scan/-n)
  -n, --scan N            Max session files to scan (NOT the row count; 0 = no limit)
  --table                 Aligned table with header row
  --tsv                   Tab-separated values (no header, no color)
  --ltsv                  Labeled Tab-Separated Values (in -i mode: selector display format)
  --json                  JSON Lines output
  --format <FORMAT>       Output format: json, table, tsv, ltsv, pretty (pretty forces the list)
  -S, --sort <FIELD>      Sort by field (default: modified_at)
  --asc                   Sort ascending
  --desc                  Sort descending (default)
  --transcript-limit N    Max characters for transcript field (default: 500)
  --title-limit N         Max characters for auto-generated title (default: 50, 0 = no limit)
  -L, --list-fields       List available output fields and exit (use with --json for machine-readable output)

Default output (when no format flag is given):
  git-log style multi-line with auto-pager on TTY, plain TSV when piped

Interactive mode:
  -i, --interactive       Browse sessions via fuzzy finder; prints selected path
                          With -o: prints selected fields as TSV instead of path
  --interactive-display <FIELDS>  Override display columns in fuzzy finder
  -s <CMD>                Selector command (default: $AI_HISTORY_SELECTOR or fzf)
  --no-preview            Disable transcript preview (enabled by default for fzf, sk)
  ctrl-s (fzf only)       Toggle preview search: highlight + scroll to match / reset

",
    GLOBAL_OPTIONS
);

const GET_HELP_TEXT: &str = concatcp!(
    "Read one session transcript

Usage:
  ai-history get [OPTIONS] [SESSION]

If SESSION is omitted, ai-history reads the first line of piped stdin, else the latest
session matching -q and other filters; `-` reads stdin, an empty SESSION is an error.
With no window flag and stdout not a terminal, only the last 20 turns are printed (how
to get everything is said on stderr); TTY/pager output stays complete.

Transcript output:
  --turns N               Show the last N turns: a user message plus its replies (0 = all)
  --from-turn N / --to-turn M   Show turns N..=M (1-based, inclusive; either may be omitted)
  --head N / --tail N     Show first / last N messages only (0 = all)
  --turn N                Show only turn N (1-based, the numbering --outline lists)
  --outline               One line per turn; --turns N last N (default 40); --kind user|assistant
  --max-chars N           Keep both ends of messages longer than N (default: 2000)
  --budget N              Drop whole turns from the old end; caps the printed chars (all formats)
  --full                  Every message in full: no folding, no truncation, no budget
  --at <POSITION>         Open a search position (-C N: records around it, default 2, max 1000)
  --raw                   Output raw session file content
  --json                  Output normalized JSON Lines ({\"role\":\"user\",\"text\":\"...\"})
  --md                    Output as Markdown (### 轮 N headings, quoted bodies)
  --format <FORMAT>       json, tsv, md or pretty -- the default (alias for the flags above)
  -f, --follow            Follow session output in real-time (like tail -f)
  --highlight <PATTERN>   Highlight matching text in pretty output (requires color)

Turn windows (--turns/--from-turn/--to-turn/--turn/--head/--tail/--outline) are mutually
exclusive and conflict with --at, --follow, --raw and -o; marks: README.md.

Metadata and interactive mode:
  -o, --fields <FIELDS>   Metadata as TSV; --tsv = title only; messages/prompts/
                          responses are whole-session fields and need --full
  -i, --interactive       Select session via fuzzy finder then show it
  --interactive-display <FIELDS> / --no-preview   Fuzzy columns / disable preview

Examples:
  ai-history get                            # read the latest session transcript
  ai-history get -o agent,title             # output agent and title as TSV
  ai-history get -a --turns 3 --md          # last 3 turns as Markdown
  ai-history get SESSION --outline --kind assistant  # AI previews, then --turn N

",
    GLOBAL_OPTIONS
);

const RESUME_HELP_TEXT: &str = concatcp!(
    "Resume an agent session

Usage:
  ai-history resume [OPTIONS] [SESSION] [-- EXTRA_ARGS...]

If SESSION is omitted, ai-history reads it from piped stdin (first line); if stdin is
a terminal or empty, ai-history resumes the latest session matching -q and other filters.
Use - as SESSION to read it from stdin explicitly. An empty SESSION is an error.

Arguments after -- are passed directly to the agent command.

The only command that launches an agent process; other commands are read-only.

Options:
  --print                 Print the resolved resume command instead of running it.
                          This is the preview/dry-run equivalent of `resume` (the
                          command has no other side effect than starting the agent).

Interactive mode:
  -i, --interactive       Select session via fuzzy finder then resume it
  -o, --fields <FIELDS>   Display fields in interactive mode (default: agent,project,modified_at,title)
  -s <CMD>                Selector command (default: $AI_HISTORY_SELECTOR or fzf)
  --ltsv                  Use LTSV format for interactive selector display
  --no-preview            Disable transcript preview
  ctrl-s (fzf only)       Toggle preview search: highlight + scroll to match / reset

Examples:
  ai-history resume                   # resume latest matching session
  ai-history resume --print           # print the resolved resume command
  ai-history resume a1b2c3d4          # resume by ID
  ai-history resume -i                # interactive selection
  ai-history resume -- --dry-run      # pass extra args to agent

",
    GLOBAL_OPTIONS
);

const PROJECTS_HELP_TEXT: &str = concatcp!(
    "List known projects

Usage:
  ai-history projects [OPTIONS]

Options:
  -o, --fields <FIELDS>   Select output fields (replaces defaults, see --list-fields)
                          Default: project, session_count, last_modified_at, agents
                          In -i mode default: cwd, project, session_count, last_modified_at
  -O, --extra-fields <FIELDS>  Add fields to defaults (comma-separated)
  --table                 Aligned table with header row
  --tsv                   Tab-separated values (no header, no color)
  --ltsv                  Labeled Tab-Separated Values (in -i mode: selector display format)
  --json                  JSON Lines output
  --format <FORMAT>       Output format: json, table, tsv, ltsv, pretty
  -S, --sort <FIELD>      Sort by field (default: last_modified_at)
  --asc                   Sort ascending
  --desc                  Sort descending (default)
  -L, --list-fields       List available output fields and exit (use with --json for machine-readable output)

Default output (when no format flag is given):
  Aligned table with auto-pager on TTY, plain TSV when piped

Interactive mode:
  -i, --interactive       Browse projects via fuzzy finder; prints selected cwd
  -s <CMD>                Selector command (default: $AI_HISTORY_SELECTOR or fzf)
  --no-preview            Disable preview

",
    PROJECT_GLOBAL_OPTIONS
);

const AGENTS_HELP_TEXT: &str = concatcp!(
    "List the supported agents with their session counts

Usage:
  ai-history agents [OPTIONS]

One row per configured agent (built-in and ~/.ai-historyrc), including agents with
zero sessions: session count, latest activity, file patterns and capabilities.

Options:
  --table                 Output as aligned table
  --tsv                   Output as TSV (agent, sessions, latest; +remote when remote)
  --ltsv                  Output as LTSV (Labeled TSV)
  --json                  Output as JSON Lines
  --format <FORMAT>       Output format: json, table, tsv, ltsv, pretty

Default output (when no format flag is given):
  Per-agent blocks with patterns and capabilities, auto-pager on TTY; plain TSV when piped

Examples:
  ai-history agents
  ai-history agents --json
  ai-history agents -a --table
  ai-history agents --tsv | column -t -s$'\t'

",
    AGENTS_GLOBAL_OPTIONS
);

const MEMORY_HELP_TEXT: &str = concatcp!(
    "List agent memory files

Usage:
  ai-history memory [OPTIONS]

Options:
  -o, --fields <FIELDS>   Select output fields (replaces defaults, see --list-fields)
                          Default: agent, project, type, name, modified_at, description
  -O, --extra-fields <FIELDS>  Add fields to defaults (comma-separated)
  -t, --type <TYPE>       Filter by memory type (instruction/rule/memory/skill, or a memory's own type such as feedback)
  --table                 Aligned table with header row
  --tsv                   Tab-separated values (no header, no color)
  --ltsv                  Labeled Tab-Separated Values
  --json                  JSON Lines output
  --format <FORMAT>       Output format: json, table, tsv, ltsv, pretty
  -S, --sort <FIELD>      Sort by field (default: modified_at)
  --asc                   Sort ascending
  --desc                  Sort descending (default)
  -L, --list-fields       List available output fields and exit (use with --json for machine-readable output)

Default output (when no format flag is given):
  Aligned table with auto-pager on TTY, plain TSV when piped

A project-level AGENTS.md is listed as agent `shared` and matches any --agent filter.
Skills (SKILL.md) are listed only with -t skill.

Interactive mode:
  -i, --interactive       Browse memory files via fuzzy finder
  -s <CMD>                Selector command (default: $AI_HISTORY_SELECTOR or fzf)
  --no-preview            Disable preview

",
    MEMORY_GLOBAL_OPTIONS
);

const COMPLETION_HELP_TEXT: &str = r#"Generate shell completion script

Usage:
  ai-history completion <SHELL>

Supported shells:
  bash, zsh, fish, elvish, powershell

Setup:
  zsh:  mkdir -p ~/.zfunc && ai-history completion zsh > ~/.zfunc/_ai-history
        # Add to .zshrc: fpath=(~/.zfunc $fpath); autoload -Uz compinit && compinit
  bash: ai-history completion bash > ~/.local/share/bash-completion/completions/ai-history
  fish: ai-history completion fish > ~/.config/fish/completions/ai-history.fish"#;

const MAN_HELP_TEXT: &str = r#"Generate man page

Usage:
  ai-history man [SUBCOMMAND]
  ai-history man --out-dir <DIR>

The generated man page is written to stdout in roff format.
Use --out-dir to generate all man pages (ai-history.1, ai-history-list.1, etc.) into a directory.

Examples:
  ai-history man                      # main man page to stdout
  ai-history man list                 # ai-history-list(1) man page to stdout
  ai-history man --out-dir ./man      # generate all pages into ./man/
  ai-history man | mandoc -man        # preview the main man page
  # or via: make install"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_field_from_str() {
        assert_eq!(Field::from_str("agent"), Ok(Field::Agent));
        assert_eq!(Field::from_str("modified_at"), Ok(Field::ModifiedAt));
        assert_eq!(Field::from_str("created_at"), Ok(Field::CreatedAt));
        assert_eq!(Field::from_str("id"), Ok(Field::Id));
        assert_eq!(Field::from_str("resume_cmd"), Ok(Field::ResumeCmd));
        assert_eq!(Field::from_str("first_prompt"), Ok(Field::FirstPrompt));
        assert_eq!(Field::from_str("transcript"), Ok(Field::Transcript));
        assert_eq!(Field::from_str("responses"), Ok(Field::Responses));
        assert_eq!(Field::from_str("messages"), Ok(Field::Messages));
        assert!(Field::from_str("invalid").is_err());
        assert!(Field::from_str("body").is_err());
    }

    #[test]
    fn test_field_name_roundtrip() {
        for f in &Field::all() {
            assert_eq!(Field::from_str(f.name()), Ok(*f));
        }
    }

    #[test]
    fn test_field_all_count() {
        assert_eq!(Field::all().len(), 24);
    }

    #[test]
    fn test_field_all_no_duplicates() {
        let all = Field::all();
        let mut deduped = all.clone();
        deduped.sort();
        deduped.dedup();
        assert_eq!(all.len(), deduped.len());
    }

    #[test]
    fn test_parse_fields_comma_separated() {
        let input = "agent,title,path";
        let fields: Result<Vec<Field>, _> = input
            .split(',')
            .map(|s| Field::from_str(s.trim()))
            .collect();
        assert_eq!(
            fields.unwrap(),
            vec![Field::Agent, Field::Title, Field::Path]
        );
    }

    #[test]
    fn test_parse_fields_invalid_errors() {
        assert!(Field::from_str("nonexistent").is_err());
    }

    #[test]
    fn test_field_filter_from_options() {
        let filters =
            FieldFilter::from_options(&Some("claude".to_string()), &Some("myapp".to_string()));
        assert_eq!(filters.len(), 2);
        assert_eq!(filters[0].field, Field::Agent);
        assert_eq!(filters[0].value, "claude");
        assert_eq!(filters[1].field, Field::Project);
        assert_eq!(filters[1].value, "myapp");
    }

    #[test]
    fn test_field_filter_from_options_none() {
        let filters = FieldFilter::from_options(&None, &None);
        assert!(filters.is_empty());
    }

    #[test]
    fn test_field_filter_matches_all() {
        let mut fields = BTreeMap::new();
        fields.insert(Field::Agent, "claude".to_string());
        fields.insert(Field::Project, "myapp".to_string());

        let filters = FieldFilter::from_options(&Some("claude".to_string()), &None);
        assert!(FieldFilter::matches_all(&filters, &fields));

        let filters = FieldFilter::from_options(&Some("codex".to_string()), &None);
        assert!(!FieldFilter::matches_all(&filters, &fields));

        let filters =
            FieldFilter::from_options(&Some("claude".to_string()), &Some("myapp".to_string()));
        assert!(FieldFilter::matches_all(&filters, &fields));

        let filters =
            FieldFilter::from_options(&Some("claude".to_string()), &Some("other".to_string()));
        assert!(!FieldFilter::matches_all(&filters, &fields));
    }

    #[test]
    fn test_output_format_from_flags() {
        // Default depends on TTY/Pager status
        let default =
            if crate::pager::is_active() || std::io::IsTerminal::is_terminal(&std::io::stdout()) {
                OutputFormat::Pretty
            } else {
                OutputFormat::Tsv
            };
        assert_eq!(
            OutputFormat::from_flags(false, false, false, false, false),
            default
        );
        assert_eq!(
            OutputFormat::from_flags(false, false, true, false, false),
            OutputFormat::Tsv
        );
        assert_eq!(
            OutputFormat::from_flags(true, false, false, false, false),
            OutputFormat::Json
        );
        assert_eq!(
            OutputFormat::from_flags(false, true, false, false, false),
            OutputFormat::Ltsv
        );
        assert_eq!(
            OutputFormat::from_flags(false, false, false, true, false),
            OutputFormat::Table
        );
        // An explicit `--format pretty` wins over the TTY check.
        assert_eq!(
            OutputFormat::from_flags(false, false, false, false, true),
            OutputFormat::Pretty
        );
    }

    #[test]
    fn test_sort_order_from_flag() {
        assert_eq!(SortOrder::from_flag(false), SortOrder::Desc);
        assert_eq!(SortOrder::from_flag(true), SortOrder::Asc);
    }

    #[test]
    fn test_parse_field_list_valid() {
        let fields: Vec<Field> = parse_field_list("agent,title,path").unwrap();
        assert_eq!(fields, vec![Field::Agent, Field::Title, Field::Path]);
    }

    #[test]
    fn test_parse_field_list_with_spaces() {
        let fields: Vec<Field> = parse_field_list("agent , title , path").unwrap();
        assert_eq!(fields, vec![Field::Agent, Field::Title, Field::Path]);
    }

    #[test]
    fn test_parse_field_list_empty_items() {
        let fields: Vec<Field> = parse_field_list("agent,,title,").unwrap();
        assert_eq!(fields, vec![Field::Agent, Field::Title]);
    }

    #[test]
    fn test_parse_field_list_project_fields() {
        let fields: Vec<ProjectField> = parse_field_list("project,agents,cwd").unwrap();
        assert_eq!(
            fields,
            vec![
                ProjectField::Project,
                ProjectField::Agents,
                ProjectField::Cwd
            ]
        );
    }
}
