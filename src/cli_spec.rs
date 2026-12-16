//! CLI output contract:
//! the machine-readable `ok` / `error` envelopes and the exit codes they map
//! to, the global `--format` alias, and the `doctor` / `smoke` commands that
//! prove the tool's external dependencies (agent session directories) work.

use std::collections::BTreeSet;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process;
use std::sync::LazyLock;
use std::time::SystemTime;

use serde_json::{Value, json};

use crate::agents;
use crate::agents::common::canonical_home;
use crate::cli::Commands;

/// `error.type` values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorType {
    ParamError,
    NotFound,
    PermissionDenied,
    Conflict,
    Unavailable,
    Internal,
}

impl ErrorType {
    pub fn as_str(self) -> &'static str {
        match self {
            ErrorType::ParamError => "param_error",
            ErrorType::NotFound => "not_found",
            ErrorType::PermissionDenied => "permission_denied",
            ErrorType::Conflict => "conflict",
            ErrorType::Unavailable => "unavailable",
            ErrorType::Internal => "internal",
        }
    }

    /// Exit code of this error type (the shared `ExitCode` enum).
    pub fn exit_code(self) -> i32 {
        match self {
            ErrorType::ParamError => 2,
            ErrorType::NotFound => 3,
            ErrorType::PermissionDenied => 4,
            ErrorType::Conflict => 5,
            ErrorType::Unavailable | ErrorType::Internal => 1,
        }
    }

    /// Every error type must tell the caller what to do next.
    fn suggestion(self) -> &'static str {
        match self {
            ErrorType::ParamError => {
                "Run `ai-history --help` (or `<COMMAND> --help`) and retry with valid arguments."
            }
            ErrorType::NotFound => {
                "Check the session id/path, or loosen the filters (-a, --since); \
                 `ai-history list -a -o id,path` lists what exists."
            }
            ErrorType::PermissionDenied => {
                "Check file permissions or run as the user that owns the session \
                 directory; retrying as-is will not help."
            }
            ErrorType::Conflict => {
                "Choose an agent with --agent or pass the path from `ai-history list -a -o agent,id,path`."
            }
            ErrorType::Unavailable => {
                "Run `ai-history doctor --format json` to see which dependency is missing."
            }
            ErrorType::Internal => {
                "Re-run with --debug for diagnostics, or `ai-history doctor --format json`."
            }
        }
    }
}

/// Suggestion for an empty result that a scan cap can explain: `-n/--scan`
/// limits how many files are looked at, not how many rows come back, so a
/// small value hides sessions that exist.
pub const SCAN_LIMIT_SUGGESTION: &str = "Drop or raise --scan (-n): it caps how many session files are scanned (not how many rows are returned), so a small value can hide sessions that do exist. `ai-history list -a -n 0 -o id,path` scans everything.";

/// Suggestion for `-o messages` (and friends) without `--full`: those fields
/// serialize the whole conversation, which is a deliberate choice, not a
/// default.
pub const HEAVY_FIELD_SUGGESTION: &str = "messages/prompts/responses parse and print every message of the session; add --full if that is what you want, or ask for lighter fields (`-o title,last_prompt,id`).";

/// Suggestion for `--outline` combined with a body budget: outline rows are
/// one line per turn and take neither `--max-chars` nor `--budget`.
pub const OUTLINE_PAGING_SUGGESTION: &str = "Outline rows are one line per turn: use `--turns N` to page the outline, or drop --outline to budget whole turns.";

/// A CLI failure carrying everything the shared error envelope needs.
#[derive(Debug)]
pub struct CliError {
    pub kind: ErrorType,
    pub message: String,
    pub suggestion: &'static str,
    pub retryable: bool,
}

impl CliError {
    pub fn new(kind: ErrorType, message: impl Into<String>, retryable: bool) -> Self {
        CliError {
            kind,
            message: message.into(),
            suggestion: kind.suggestion(),
            retryable,
        }
    }

    pub fn param(message: impl Into<String>) -> Self {
        CliError::new(ErrorType::ParamError, message, false)
    }

    /// Replace the type's generic suggestion. Used when the failure is
    /// specific enough to point at the one flag that caused it (an empty
    /// `list` under a scan cap is about `--scan`/`-n`, not about filters).
    pub fn with_suggestion(mut self, suggestion: &'static str) -> Self {
        self.suggestion = suggestion;
        self
    }

    /// Classify a message a command layer returned. Commands report failures
    /// as plain strings, so the shared envelope is built here: an empty
    /// result is `not_found` (the caller can skip it), an ambiguous id is a
    /// `conflict`, a rejected flag combination or value is a `param_error`,
    /// and everything else is an internal error.
    pub fn from_message(message: impl Into<String>) -> Self {
        let message = message.into();
        let kind = if is_not_found(&message) {
            ErrorType::NotFound
        } else if message.starts_with("Ambiguous session id") {
            ErrorType::Conflict
        } else if is_param_error(&message) {
            ErrorType::ParamError
        } else if message.contains("Permission denied") {
            ErrorType::PermissionDenied
        } else {
            ErrorType::Internal
        };
        let retryable = matches!(kind, ErrorType::NotFound | ErrorType::Unavailable);
        let suggestion = specific_suggestion(&message).unwrap_or_else(|| kind.suggestion());
        CliError {
            kind,
            message,
            suggestion,
            retryable,
        }
    }

    pub fn envelope(&self) -> Value {
        json!({
            "ok": false,
            "error": {
                "type": self.kind.as_str(),
                "message": self.message,
                "suggestion": self.suggestion,
                "retryable": self.retryable,
            }
        })
    }

    /// Report and exit: the human-readable text goes to stderr, the envelope
    /// to stdout in machine mode (so a caller only ever parses stdout), and
    /// the exit code follows `error.type`.
    pub fn report(&self) -> ! {
        eprintln!("{}", self.message);
        eprintln!("  hint: {}", self.suggestion);
        if machine_mode() {
            println!("{}", self.envelope());
        }
        process::exit(self.kind.exit_code());
    }
}

/// A few failures can name their own next step better than their error type
/// can (shared by the command layer and the clap parse errors).
fn specific_suggestion(message: &str) -> Option<&'static str> {
    if message.contains("requires --full") {
        return Some(HEAVY_FIELD_SUGGESTION);
    }
    let outline_conflict = message.contains("--outline")
        && (message.contains("--budget") || message.contains("--max-chars"));
    outline_conflict.then_some(OUTLINE_PAGING_SUGGESTION)
}

/// An empty result (`No sessions found.`) or an unknown reference
/// (`No session found for id: …`) is `not_found`, not an internal error.
fn is_not_found(message: &str) -> bool {
    message.starts_with("No ")
        && (message.ends_with(" found.")
            || message.contains(" found for ")
            || message.contains(" found matching"))
}

/// Commands reject flag combinations, field lists and values they cannot
/// serve with messages like these; they are `param_error`, so a caller
/// corrects the arguments instead of retrying.
fn is_param_error(message: &str) -> bool {
    const NEEDLES: &[&str] = &[
        "cannot be combined with",
        "cannot include",
        "requires at least one",
        "requires a non-empty",
        "is only supported for",
        "is only supported with",
        "is not supported for",
        "is not supported",
        "Use either",
        "is empty",
        "requires --full",
    ];
    message.starts_with("Invalid ")
        || message.starts_with("Unknown remote")
        || NEEDLES.iter().any(|needle| message.contains(needle))
}

/// Machine mode: the caller asked for JSON (`--json` / `--format json`) or
/// stdout is not a terminal. In it every failure prints the error envelope
/// to stdout, so stdout always parses as JSON.
static MACHINE: LazyLock<bool> = LazyLock::new(|| {
    let argv: Vec<String> = std::env::args().collect();
    machine_requested(&argv) || !std::io::stdout().is_terminal()
});

pub fn machine_mode() -> bool {
    *MACHINE
}

fn machine_requested(argv: &[String]) -> bool {
    let mut args = argv.iter().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--json" => return true,
            "--format" => return args.next().is_some_and(|value| value == "json"),
            _ => {
                if arg.strip_prefix("--format=") == Some("json") {
                    return true;
                }
            }
        }
    }
    false
}

/// Report a clap parse failure and exit: `--help` / `--version` keep going to
/// stdout with code 0, usage errors become a `param_error` (whose message
/// lists the valid values) with code 2.
pub fn exit_on_parse_error(err: clap::Error) -> ! {
    if !err.use_stderr() {
        let _ = err.print();
        process::exit(0);
    }
    let message = err.to_string();
    let _ = err.print();
    let mut failure = CliError::param(message.trim());
    if let Some(suggestion) = specific_suggestion(&message) {
        failure = failure.with_suggestion(suggestion);
    }
    if machine_mode() {
        println!("{}", failure.envelope());
    }
    process::exit(ErrorType::ParamError.exit_code());
}

/// Translate the global `--format` alias into the flags of each command.
/// A value a command cannot produce is a `param_error` naming the values it
/// accepts.
pub fn apply_format_alias(command: &mut Commands) -> Result<(), CliError> {
    let applied = match command {
        Commands::List(args) => args.apply_format(),
        Commands::Search(args) => args.apply_format(),
        Commands::Get(args) => args.apply_format(),
        Commands::Projects(args) => args.apply_format(),
        Commands::Agents(args) => args.apply_format(),
        Commands::Memory(args) => args.apply_format(),
        _ => Ok(()),
    };
    applied.map_err(CliError::param)
}

/// `doctor`: every active agent's session roots with the number of session
/// files and sessions found there, plus the checks that decide whether this
/// tool can work at all.
pub fn doctor() -> Result<Value, CliError> {
    let home = canonical_home();
    let mut session_roots = Vec::new();
    let mut session_files = 0usize;
    let mut sessions = BTreeSet::new();
    let mut missing: Vec<String> = Vec::new();

    for agent in crate::config::active_agents() {
        for (root, patterns) in root_dirs(&agent.glob_patterns) {
            let mut files: BTreeSet<PathBuf> = BTreeSet::new();
            for pattern in &patterns {
                for entry in glob::glob(pattern).into_iter().flatten().flatten() {
                    if entry.is_file() {
                        files.insert(entry);
                    }
                }
            }
            if files.is_empty() && !Path::new(&root).exists() {
                missing.push(format!("{} ({})", agent.id, root));
            }
            let ids: BTreeSet<_> = files
                .iter()
                .map(|path| {
                    let id = agent
                        .plugin
                        .session_id(path, &home)
                        .filter(|id| !id.is_empty());
                    let parent = agent.plugin.parent_session_id(path);
                    let anonymous_path = id.is_none().then(|| path.clone());
                    (id, parent, anonymous_path)
                })
                .collect();
            session_files += files.len();
            sessions.extend(ids.iter().map(|id| (agent.id.clone(), id.clone())));
            session_roots.push(json!({
                "agent": agent.id,
                "path": root,
                "files": files.len(),
                "sessions": ids.len(),
            }));
        }
    }

    let active_agents = crate::config::active_agents().count();
    let checks = vec![
        json!({
            "name": "binary",
            "ok": true,
            "detail": format!("ai-history {} at {}", env!("CARGO_PKG_VERSION"), binary_path()),
        }),
        json!({
            "name": "session roots",
            "ok": !session_roots.is_empty(),
            "detail": format!(
                "{} roots from {} active agents{}",
                session_roots.len(),
                active_agents,
                if missing.is_empty() {
                    String::new()
                } else {
                    format!("; not found: {}", missing.join(", "))
                },
            ),
        }),
        json!({
            "name": "session files",
            "ok": session_files > 0,
            "detail": format!(
                "{} session files, {} distinct sessions",
                session_files,
                sessions.len()
            ),
        }),
        json!({
            "name": "home",
            "ok": true,
            "detail": home.display().to_string(),
        }),
    ];

    if session_files == 0 {
        return Err(CliError::new(
            ErrorType::Unavailable,
            "no session files found under any agent's configured roots",
            true,
        ));
    }

    Ok(json!({
        "ok": true,
        "domain": "ai-history",
        "version": env!("CARGO_PKG_VERSION"),
        "binary": binary_path(),
        "session_roots": session_roots,
        "checks": checks,
    }))
}

/// Files the smoke probe examines per agent before picking its sample.
const SMOKE_FILES_PER_AGENT: usize = 10;
const SMOKE_SCAN_LIMIT: usize = 100;

/// The session the smoke probe reports for one agent: the one with the most
/// turns among the newest files (ties keep the newer file), which is
/// deterministic — the same run twice reports the same session.
///
/// For Codex this is the segmented-chain case: a rolled/compacted desktop
/// thread only reaches its full turn count when its rollout files are merged,
/// so a `turns > 1` codex sample proves the merge, not just parsing.
fn smoke_sample(
    files: &[(PathBuf, SystemTime)],
    home: &Path,
    agent_id: &str,
    min_turns: usize,
) -> Result<Value, String> {
    let mut best: Option<(usize, Value)> = None;
    for (index, (path, mtime)) in files
        .iter()
        .filter(|(path, _)| {
            crate::config::find_agent_for_path(path)
                .map(|agent| agent.id == agent_id)
                .unwrap_or(false)
        })
        .take(SMOKE_SCAN_LIMIT)
        .enumerate()
    {
        if index >= SMOKE_FILES_PER_AGENT && best.is_some() {
            break;
        }
        let plugin = agents::find_plugin_for_path(path);
        let mut messages = 0usize;
        let mut turns = 0usize;
        plugin.iter_messages(path, &mut |message| {
            messages += 1;
            if message.role == crate::agents::MessageRole::User {
                turns += 1;
            }
            true
        });
        if messages == 0 || turns < min_turns {
            continue;
        }
        if best
            .as_ref()
            .is_some_and(|(best_turns, _)| *best_turns >= turns)
        {
            continue;
        }
        // The same field resolution `list`/`get` use, so the probe cannot
        // report a date the other commands disagree with (`modified_at` is the
        // agent-normalized activity time; `file_mtime` is the file's own).
        let fields = crate::resolver::resolve_fields(
            path,
            plugin,
            *mtime,
            home,
            &[crate::cli::Field::ModifiedAt, crate::cli::Field::FileMtime],
            &crate::resolver::ResolveOpts::default(),
        );
        let field = |name: crate::cli::Field| fields.get(&name).cloned().unwrap_or_default();
        let id = plugin
            .session_id(path, home)
            .filter(|id| !id.is_empty())
            .unwrap_or_else(|| {
                path.file_stem()
                    .map(|stem| stem.to_string_lossy().to_string())
                    .unwrap_or_default()
            });
        best = Some((
            turns,
            json!({
                "id": id,
                "agent": agent_id,
                "turns": turns,
                "messages": messages,
                "path": path.display().to_string(),
                "modified_at": field(crate::cli::Field::ModifiedAt),
                "file_mtime": field(crate::cli::Field::FileMtime),
            }),
        ));
    }
    best.map(|(_, sample)| sample).ok_or_else(|| {
        format!(
            "no {agent_id} session with at least {min_turns} turns within the newest {SMOKE_SCAN_LIMIT} files"
        )
    })
}

/// `smoke`: list the sessions the collector finds, then read one fixed sample
/// per provider — the two things every command depends on. The samples are a
/// Codex session (its turns only add up across the segmented rollout chain)
/// and an omp session, and both must really carry turns: a probe that accepts
/// an empty transcript proves nothing.
pub fn smoke() -> Result<Value, CliError> {
    let files = crate::collector::collect_all_files(0);
    if files.is_empty() {
        return Err(CliError::new(
            ErrorType::Unavailable,
            "no session files found",
            true,
        ));
    }
    let mut checks = vec![json!({
        "name": "list sessions",
        "ok": true,
        "detail": format!("{} session files found", files.len()),
    })];

    let home = canonical_home();
    let mut sample = serde_json::Map::new();
    for agent_id in ["codex", "omp"] {
        let picked = smoke_sample(&files, &home, agent_id, 2).map_err(|detail| {
            CliError::new(ErrorType::Unavailable, format!("smoke: {detail}"), true)
        })?;
        checks.push(json!({
            "name": format!("read {agent_id} session"),
            "ok": true,
            "detail": format!(
                "{} turns / {} messages from {} ({})",
                picked["turns"], picked["messages"], picked["path"], picked["agent"]
            ),
        }));
        sample.insert(agent_id.to_string(), picked);
    }

    Ok(json!({
        "ok": true,
        "domain": "ai-history",
        "checks": checks,
        "sample": Value::Object(sample),
    }))
}

fn binary_path() -> String {
    std::env::current_exe()
        .map(|path| path.display().to_string())
        .unwrap_or_else(|_| "ai-history".to_string())
}

/// Group glob patterns by the directory they search (the literal prefix
/// before the first pattern metacharacter), so `doctor` reports one root per
/// directory instead of one per pattern.
fn root_dirs(patterns: &[String]) -> Vec<(String, Vec<String>)> {
    let mut roots: Vec<(String, Vec<String>)> = Vec::new();
    for pattern in patterns {
        let cut = pattern
            .find(['*', '?', '['])
            .unwrap_or(pattern.len())
            .max(1);
        let root = pattern[..cut].trim_end_matches('/').to_string();
        match roots.iter_mut().find(|(dir, _)| *dir == root) {
            Some((_, list)) => list.push(pattern.clone()),
            None => roots.push((root, vec![pattern.clone()])),
        }
    }
    roots
}
