use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process;

use rayon::prelude::*;

use crate::cli::{Field, FilterArgs, MemoryField, ProjectField, SortOrder};
use crate::color;
use crate::config::{self, RemoteDef};
use crate::output::compare_field_values;
use crate::resolver::shell_quote;
use crate::session::Session;

mod sessions;
use sessions::fetch_one;
pub(crate) use sessions::{
    exec_remote_get, exec_remote_resume, fetch_search_hits, format_remote_resume_command,
    run_remote_get_meta,
};

/// Resolve remote names to RemoteDefs, validating they exist in config.
pub fn resolve_remotes(names: &[String]) -> Result<Vec<&'static RemoteDef>, String> {
    let mut remotes = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for name in names {
        if !seen.insert(name.as_str()) {
            continue;
        }
        let remote = config::find_remote(name).ok_or_else(|| {
            let available: Vec<&str> = config::remotes().iter().map(|r| r.name.as_str()).collect();
            if available.is_empty() {
                format!(
                    "Unknown remote '{}'. No remotes configured in ~/.ai-historyrc.\n\
                     Add a [remotes.{}] section:\n\n\
                     [remotes.{}]\n\
                     host = \"hostname\"",
                    name, name, name
                )
            } else {
                format!(
                    "Unknown remote '{}'. Available: {}",
                    name,
                    available.join(", ")
                )
            }
        })?;
        remotes.push(remote);
    }
    Ok(remotes)
}

/// Fetch remote sessions, append to `local`, then re-sort. The caller applies
/// the row limit (`list --limit`) to the merged list: the scan cap (`--scan`)
/// is per host, so it cannot stand in for it.
/// Sessions returned from the remote pipeline are tagged with `remote_name:` in
/// their `Field::Path`; the merged list is otherwise structurally identical.
pub fn merge_into_sessions(
    local: &mut Vec<Session>,
    filter: &FilterArgs,
    fields: &[Field],
    sort_field: Field,
    sort_order: SortOrder,
) -> Result<(), String> {
    if filter.remote.is_empty() {
        return Ok(());
    }
    let remotes = resolve_remotes(&filter.remote)?;
    let remote_sessions = fetch_remote_sessions(&remotes, fields, filter);
    local.extend(remote_sessions);

    let numeric = sort_field.is_numeric();
    let cmp = |a: &Session, b: &Session| {
        compare_field_values(
            a.fields.get(&sort_field),
            b.fields.get(&sort_field),
            numeric,
        )
    };
    match sort_order {
        SortOrder::Desc => local.sort_by(|a, b| cmp(b, a)),
        SortOrder::Asc => local.sort_by(cmp),
    }
    Ok(())
}

/// Fetch sessions from multiple remotes in parallel.
pub fn fetch_remote_sessions(
    remotes: &[&RemoteDef],
    fields: &[Field],
    filter: &FilterArgs,
) -> Vec<Session> {
    if remotes.is_empty() {
        return Vec::new();
    }

    let debug = color::is_debug();
    if debug {
        let names: Vec<&str> = remotes.iter().map(|r| r.name.as_str()).collect();
        eprintln!(
            "[debug] fetching from {} remote(s): {}",
            remotes.len(),
            names.join(", ")
        );
    }

    let results: Vec<Result<Vec<Session>, String>> = remotes
        .par_iter()
        .map(|remote| fetch_one(remote, fields, filter))
        .collect();

    let mut all_sessions = Vec::new();
    for result in results {
        match result {
            Ok(sessions) => all_sessions.extend(sessions),
            Err(e) => eprintln!("Warning: {}", e),
        }
    }

    all_sessions
}

// ---------------------------------------------------------------------------
// Remote path parsing: detect "remotename:path" format
// ---------------------------------------------------------------------------

/// Parse a remote path reference like "mydev:/home/user/.claude/projects/abc.jsonl".
/// Returns (remote_name, remote_path) if the prefix matches a configured remote.
pub fn parse_remote_path(s: &str) -> Option<(&'static RemoteDef, &str)> {
    let colon = s.find(':')?;
    let name = &s[..colon];
    let path = &s[colon + 1..];
    if path.is_empty() {
        return None;
    }
    config::find_remote(name).map(|r| (r, path))
}

/// Check if a string looks like a remote reference (contains `:`) but the remote
/// name is not configured. Returns an error message if so.
pub fn check_unknown_remote(s: &str) -> Result<(), String> {
    let configured: Vec<&str> = config::remotes().iter().map(|r| r.name.as_str()).collect();
    check_unknown_remote_with(s, &configured)
}

fn check_unknown_remote_with(s: &str, configured: &[&str]) -> Result<(), String> {
    let Some(colon) = s.find(':') else {
        return Ok(());
    };
    let name = &s[..colon];
    let path = &s[colon + 1..];
    if name.is_empty()
        || path.is_empty()
        || configured.contains(&name)
        || name.contains('/')
        || name.contains('\\')
        || looks_like_windows_drive(name, path)
    {
        return Ok(());
    }
    // Any unknown `name:value` is treated as a typo'd remote ref, regardless
    // of whether remotes are currently configured. Both `typo:/abs/path` and
    // `typo:SESSION_ID` therefore surface a clear error instead of silently
    // failing later as "No session found for id".
    //
    // Trade-off: a legitimate local file containing a colon (e.g.
    // `a:b.jsonl`) will be flagged here. Workaround: prefix with `./`
    // (`./a:b.jsonl`) — the name component then contains `/` and is
    // short-circuited above.
    Err(if configured.is_empty() {
        format!(
            "Unknown remote '{}'. No remotes configured in ~/.ai-historyrc.",
            name
        )
    } else {
        format!(
            "Unknown remote '{}'. Available: {}",
            name,
            configured.join(", ")
        )
    })
}

fn looks_like_windows_drive(name: &str, path: &str) -> bool {
    cfg!(windows)
        && name.len() == 1
        && name.as_bytes()[0].is_ascii_alphabetic()
        && (path.starts_with('/') || path.starts_with('\\'))
}

// ---------------------------------------------------------------------------
// project: fetch remote project records
// ---------------------------------------------------------------------------

/// Fetch project records from remotes in parallel.
pub fn fetch_remote_projects(
    remotes: &[&RemoteDef],
    fields: &[ProjectField],
    filter: &FilterArgs,
) -> Vec<BTreeMap<ProjectField, String>> {
    if remotes.is_empty() {
        return Vec::new();
    }

    let results: Vec<Result<Vec<BTreeMap<ProjectField, String>>, String>> = remotes
        .par_iter()
        .map(|remote| fetch_one_projects(remote, fields, filter))
        .collect();

    let mut all = Vec::new();
    for result in results {
        match result {
            Ok(records) => all.extend(records),
            Err(e) => eprintln!("Warning: {}", e),
        }
    }
    all
}

fn fetch_one_projects(
    remote: &RemoteDef,
    fields: &[ProjectField],
    filter: &FilterArgs,
) -> Result<Vec<BTreeMap<ProjectField, String>>, String> {
    let mut args = vec![
        remote.ai_history_path.clone(),
        "projects".to_string(),
        "--json".to_string(),
    ];

    let field_names: Vec<&str> = fields.iter().map(|f| f.name()).collect();
    args.push("-o".to_string());
    args.push(field_names.join(","));

    forward_common_filters(&mut args, filter);

    let stdout = run_ssh_capture(&remote.name, &remote.host, &args)?;
    parse_json_records(&remote.name, &stdout)
}

// ---------------------------------------------------------------------------
// agent: fetch remote agent stats
// ---------------------------------------------------------------------------

/// Agent stats row from remote.
pub struct RemoteAgentStats {
    pub agent: String,
    pub sessions: usize,
    pub latest: String,
}

/// Fetch agent stats from remotes in parallel.
pub fn fetch_remote_agent_stats(
    remotes: &[&RemoteDef],
    filter: &FilterArgs,
) -> Vec<(String, RemoteAgentStats)> {
    if remotes.is_empty() {
        return Vec::new();
    }

    let results: Vec<Result<Vec<(String, RemoteAgentStats)>, String>> = remotes
        .par_iter()
        .map(|remote| fetch_one_agent_stats(remote, filter))
        .collect();

    let mut all = Vec::new();
    for result in results {
        match result {
            Ok(stats) => all.extend(stats),
            Err(e) => eprintln!("Warning: {}", e),
        }
    }
    all
}

fn fetch_one_agent_stats(
    remote: &RemoteDef,
    filter: &FilterArgs,
) -> Result<Vec<(String, RemoteAgentStats)>, String> {
    let mut args = vec![
        remote.ai_history_path.clone(),
        "agents".to_string(),
        "--json".to_string(),
        "-a".to_string(),
    ];

    if let Some(ref a) = filter.agent {
        args.push("--agent".to_string());
        args.push(a.clone());
    }
    if filter.scan > 0 {
        args.push("-n".to_string());
        args.push(filter.scan.to_string());
    }
    if let Some(ref s) = filter.since {
        args.push("--since".to_string());
        args.push(s.clone());
    }
    if let Some(ref u) = filter.until {
        args.push("--until".to_string());
        args.push(u.clone());
    }
    if filter.no_archived {
        args.push("--no-archived".to_string());
    }
    if filter.subagents {
        args.push("--subagents".to_string());
    }

    let stdout = run_ssh_capture(&remote.name, &remote.host, &args)?;
    let mut stats = Vec::new();
    for line in stdout.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(line) {
            let agent = val
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let sessions = val.get("sessions").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
            let latest = val
                .get("latest")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if !agent.is_empty() {
                stats.push((
                    remote.name.clone(),
                    RemoteAgentStats {
                        agent,
                        sessions,
                        latest,
                    },
                ));
            }
        }
    }
    Ok(stats)
}

// ---------------------------------------------------------------------------
// memory: fetch remote memory records
// ---------------------------------------------------------------------------

/// Fetch memory records from remotes in parallel.
pub fn fetch_remote_memory(
    remotes: &[&RemoteDef],
    fields: &[MemoryField],
    filter: &FilterArgs,
    memory_type: Option<&str>,
) -> Vec<BTreeMap<MemoryField, String>> {
    if remotes.is_empty() {
        return Vec::new();
    }

    let results: Vec<Result<Vec<BTreeMap<MemoryField, String>>, String>> = remotes
        .par_iter()
        .map(|remote| fetch_one_memory(remote, fields, filter, memory_type))
        .collect();

    let mut all = Vec::new();
    for result in results {
        match result {
            Ok(records) => all.extend(records),
            Err(e) => eprintln!("Warning: {}", e),
        }
    }
    all
}

fn fetch_one_memory(
    remote: &RemoteDef,
    fields: &[MemoryField],
    filter: &FilterArgs,
    memory_type: Option<&str>,
) -> Result<Vec<BTreeMap<MemoryField, String>>, String> {
    let mut args = vec![
        remote.ai_history_path.clone(),
        "memory".to_string(),
        "--json".to_string(),
        "-a".to_string(),
    ];

    let field_names: Vec<&str> = fields.iter().map(|f| f.name()).collect();
    args.push("-o".to_string());
    args.push(field_names.join(","));

    if let Some(ref a) = filter.agent {
        args.push("--agent".to_string());
        args.push(a.clone());
    }
    if let Some(ref p) = filter.project {
        args.push("--project".to_string());
        args.push(p.clone());
    }
    if let Some(ref q) = filter.query {
        args.push("-q".to_string());
        args.push(q.clone());
    }
    if let Some(t) = memory_type {
        args.push("-t".to_string());
        args.push(t.to_string());
    }
    if let Some(ref s) = filter.since {
        args.push("--since".to_string());
        args.push(s.clone());
    }
    if let Some(ref u) = filter.until {
        args.push("--until".to_string());
        args.push(u.clone());
    }

    let stdout = run_ssh_capture(&remote.name, &remote.host, &args)?;
    parse_json_records(&remote.name, &stdout)
}

// ---------------------------------------------------------------------------
// SSH execution helpers
// ---------------------------------------------------------------------------

/// Common filter forwarding for project/memory subcommands.
fn forward_common_filters(args: &mut Vec<String>, filter: &FilterArgs) {
    // Project/memory: always -a on remote (local cwd doesn't apply)
    args.push("-a".to_string());

    if let Some(ref q) = filter.query {
        args.push("-q".to_string());
        args.push(q.clone());
    }
    if let Some(ref a) = filter.agent {
        args.push("--agent".to_string());
        args.push(a.clone());
    }
    if let Some(ref p) = filter.project {
        args.push("--project".to_string());
        args.push(p.clone());
    }
    if filter.scan > 0 {
        args.push("-n".to_string());
        args.push(filter.scan.to_string());
    }
    if let Some(ref s) = filter.since {
        args.push("--since".to_string());
        args.push(s.clone());
    }
    if let Some(ref u) = filter.until {
        args.push("--until".to_string());
        args.push(u.clone());
    }
    if filter.no_archived {
        args.push("--no-archived".to_string());
    }
    if filter.subagents {
        args.push("--subagents".to_string());
    }
}

/// Join args into a single shell-quoted command string for SSH remote execution.
/// SSH concatenates argv with spaces and passes to the remote shell,
/// so each argument must be individually shell-quoted.
fn quote_remote_command(args: &[String]) -> String {
    args.iter()
        .map(|a| shell_quote(a))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Run SSH command, capture stdout. Returns stdout as String.
fn run_ssh_capture(remote_name: &str, host: &str, args: &[String]) -> Result<String, String> {
    run_ssh_capture_impl(remote_name, host, args, true)
}

fn run_ssh_capture_impl(
    remote_name: &str,
    host: &str,
    args: &[String],
    allow_legacy_empty: bool,
) -> Result<String, String> {
    let remote_cmd = quote_remote_command(args);
    let debug = color::is_debug();
    if debug {
        eprintln!(
            "[debug] remote '{}': ssh {} {}",
            remote_name, host, remote_cmd
        );
    }

    let t0 = std::time::Instant::now();
    let output = process::Command::new("ssh")
        .arg("-o")
        .arg("BatchMode=yes")
        .arg("-o")
        .arg("ConnectTimeout=10")
        .arg("--")
        .arg(host)
        .arg(&remote_cmd)
        .output()
        .map_err(|e| format!("SSH to remote '{}' ({}): {}", remote_name, host, e))?;

    if debug {
        eprintln!(
            "[debug] remote '{}': SSH completed in {:.1}ms (status={})",
            remote_name,
            t0.elapsed().as_secs_f64() * 1000.0,
            output.status,
        );
    }

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stderr = stderr.trim();
        if allow_legacy_empty
            && (stderr.contains("No sessions found")
                || stderr.contains("No projects found")
                || stderr.contains("No memory files found")
                || stderr.contains("No session files found"))
        {
            return Ok(String::new());
        }
        return Err(format!("Remote '{}' ({}): {}", remote_name, host, stderr));
    }

    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

/// Parse JSON lines into BTreeMap records with any FromStr key type.
fn parse_json_records<F: std::str::FromStr + Ord>(
    remote_name: &str,
    stdout: &str,
) -> Result<Vec<BTreeMap<F, String>>, String> {
    let mut records = Vec::new();
    for line in stdout.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let val: serde_json::Value = serde_json::from_str(line)
            .map_err(|e| format!("Parse error from remote '{}': {}", remote_name, e))?;
        let obj = val
            .as_object()
            .ok_or_else(|| format!("Expected JSON object from remote '{}'", remote_name))?;
        let mut record = BTreeMap::new();
        for (key, value) in obj {
            if let Ok(field) = key.parse::<F>() {
                let v = match value {
                    serde_json::Value::String(s) => s.clone(),
                    serde_json::Value::Null => String::new(),
                    _ => value.to_string(),
                };
                record.insert(field, v);
            }
        }
        records.push(record);
    }
    Ok(records)
}

/// Exec SSH, optionally allocating a pty (`-t`). Replaces the current process.
///
/// When `want_tty` is false (non-pretty `get`), we add `BatchMode=yes` so a
/// piped stdout never hangs on a password prompt. With `want_tty=true` (pretty
/// get, follow, resume) we leave authentication interactive.
#[cfg(unix)]
fn exec_ssh(host: &str, args: &[String], want_tty: bool) -> ! {
    use std::os::unix::process::CommandExt;
    let remote_cmd = quote_remote_command(args);
    let mut cmd = process::Command::new("ssh");
    if want_tty {
        cmd.arg("-t");
    } else {
        cmd.arg("-o").arg("BatchMode=yes");
    }
    let err = cmd
        .arg("-o")
        .arg("ConnectTimeout=10")
        .arg("--")
        .arg(host)
        .arg(&remote_cmd)
        .exec();
    eprintln!("Failed to exec ssh: {}", err);
    process::exit(1);
}

#[cfg(not(unix))]
fn exec_ssh(_host: &str, _args: &[String], _want_tty: bool) -> ! {
    eprintln!("Remote SSH exec is not supported on this platform");
    process::exit(1);
}
