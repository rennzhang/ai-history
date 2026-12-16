//! Session listing, search and navigation on a remote host.
use super::*;

/// Build the SSH command arguments to run `ai-history list --json` on a remote host.
fn build_remote_args(remote: &RemoteDef, fields: &[Field], filter: &FilterArgs) -> Vec<String> {
    let mut args = vec![
        remote.ai_history_path.clone(),
        "list".to_string(),
        "--json".to_string(),
    ];

    // Remote always runs with -a (no local cwd filtering makes sense)
    args.push("-a".to_string());

    let mut field_names: Vec<String> = fields.iter().map(|f| f.name().to_string()).collect();
    // Always include fields required for session identification and sorting
    for required in ["path", "modified_at", "running"] {
        if !field_names.iter().any(|f| f == required) {
            field_names.push(required.to_string());
        }
    }
    args.push("-o".to_string());
    args.push(field_names.join(","));
    append_remote_filters(&mut args, filter);

    args
}

/// Filters shared by remote session and occurrence search. Cwd and recursive
/// remote selection are deliberately not forwarded.
fn append_remote_filters(args: &mut Vec<String>, filter: &FilterArgs) {
    if let Some(ref q) = filter.query {
        args.push("-q".to_string());
        args.push(q.clone());
    }
    if filter.prompt_only {
        args.push("-p".to_string());
    }
    if filter.raw_search {
        args.push("--raw-search".to_string());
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
    if filter.running {
        args.push("--running".to_string());
    }
    if filter.no_archived {
        args.push("--no-archived".to_string());
    }
    if filter.subagents {
        args.push("--subagents".to_string());
    }
}

/// Parse JSON lines from remote `ai-history list --json` output into Sessions.
fn parse_remote_sessions(remote_name: &str, stdout: &str) -> Result<Vec<Session>, String> {
    let mut sessions = Vec::new();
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

        let mut fields = BTreeMap::new();
        for (key, value) in obj {
            if let Ok(field) = key.parse::<Field>() {
                let v = match value {
                    serde_json::Value::String(s) => s.clone(),
                    serde_json::Value::Null => String::new(),
                    _ => value.to_string(),
                };
                fields.insert(field, v);
            }
        }

        // Skip records that have no path. `build_remote_args` always
        // requests `path` from the remote, so a missing/empty value means
        // the record is unusable — tagging it as `<remote>:` would produce a
        // non-unique reference that breaks later get/resume routing.
        let remote_path = match fields.get(&Field::Path) {
            Some(p) if !p.is_empty() => p.clone(),
            _ => {
                eprintln!(
                    "Warning: skipping remote '{}' record with missing/empty `path` field",
                    remote_name
                );
                continue;
            }
        };
        let tagged_path = format!("{}:{}", remote_name, remote_path);
        fields.insert(Field::Path, tagged_path.clone());

        sessions.push(Session {
            path: PathBuf::from(tagged_path),
            fields,
        });
    }
    Ok(sessions)
}

/// Fetch sessions from a single remote host via SSH.
pub(super) fn fetch_one(
    remote: &RemoteDef,
    fields: &[Field],
    filter: &FilterArgs,
) -> Result<Vec<Session>, String> {
    let ah_args = build_remote_args(remote, fields, filter);
    let stdout = run_ssh_capture(&remote.name, &remote.host, &ah_args)?;
    parse_remote_sessions(&remote.name, &stdout)
}

/// Occurrence search runs on the data-owning host; never fetch full transcripts.
fn build_remote_search_args(
    remote: &RemoteDef,
    search: &crate::cli::MatchSearchArgs,
    filter: &FilterArgs,
) -> Vec<String> {
    let mut args = vec![
        remote.ai_history_path.clone(),
        "search".into(),
        "--json".into(),
        "-a".into(),
    ];
    if !search.kind.is_empty() {
        args.push("--kind".into());
        args.push(
            search
                .kind
                .iter()
                .map(|k| k.as_str())
                .collect::<Vec<_>>()
                .join(","),
        );
    }
    append_remote_filters(&mut args, filter);
    args.extend([
        "--search-wire".into(),
        "--max-matches".into(),
        search.max_matches.to_string(),
        "--snippet-length".into(),
        search.snippet_length.to_string(),
    ]);
    args
}

pub(crate) fn fetch_search_hits(
    search: &crate::cli::MatchSearchArgs,
    filter: &FilterArgs,
) -> Result<Vec<crate::search_hits::SearchHit>, String> {
    let mut hits = Vec::new();
    for remote in resolve_remotes(&filter.remote)? {
        let args = build_remote_search_args(remote, search, filter);
        let stdout = run_ssh_capture_impl(&remote.name, &remote.host, &args, false)?;
        for line in stdout.lines().filter(|line| !line.trim().is_empty()) {
            let mut hit: crate::search_hits::SearchHit =
                serde_json::from_str(line).map_err(|e| {
                    format!(
                        "Invalid search result from remote '{}': {}. Update ai-history on the remote host.",
                        remote.name, e
                    )
                })?;
            if hit.path.is_empty() || hit.text_index == 0 || hit.match_start > hit.match_end {
                return Err(format!(
                    "Invalid search result from remote '{}'",
                    remote.name
                ));
            }
            crate::location::Location::parse(&hit.position).map_err(|_| {
                format!(
                    "Invalid search position from remote '{}'. Update ai-history on the remote host.",
                    remote.name
                )
            })?;
            hit.path = format!("{}:{}", remote.name, hit.path);
            if hit.context.is_empty() {
                // A remote host running an older ai-history sends no
                // `context`; build the same heading locally.
                hit.context = crate::search_hits::context_header(
                    &hit.agent,
                    &hit.project,
                    &hit.modified_at,
                    &hit.title,
                );
            }
            hits.push(hit);
        }
    }
    Ok(hits)
}

// ---------------------------------------------------------------------------
// get: exec SSH to stream transcript from remote
// ---------------------------------------------------------------------------

fn append_get_filters(args: &mut Vec<String>, filter: &FilterArgs) {
    if let Some(agent) = &filter.agent {
        args.extend(["--agent".to_string(), agent.clone()]);
    }
    if let Some(query) = &filter.query {
        args.extend(["-q".to_string(), query.clone()]);
    }
    if filter.prompt_only {
        args.push("--prompt-only".to_string());
    }
    if filter.raw_search {
        args.push("--raw-search".to_string());
    }
}

/// Exec `ssh host ai-history get <path> [flags]` — replaces current process.
/// Metadata mode (`-o` / `--tsv`) is captured and re-tagged locally so the
/// `path` field comes back as `<remote>:/<abs>` instead of the remote-side
/// raw local path; otherwise the call falls through to a bare `exec_ssh`.
pub fn exec_remote_get(
    remote: &RemoteDef,
    remote_path: &str,
    args: &crate::cli::GetArgs,
    filter: &crate::cli::FilterArgs,
) -> ! {
    // The remote path is forwarded verbatim. The remote side's
    // `resolve_session_ref` does raw-first / TSV-decoded-fallback, so
    // `mydev:C:\foo` (raw typed) and `mydev:C:\\foo` (TSV-escaped pipe
    // output) both resolve correctly without any local decoding here —
    // local decoding would corrupt raw refs that legitimately contain
    // `\t` / `\n` / `\r` sequences in the remote path.
    let metadata_mode = args.common.fields.is_some() || args.tsv;
    if metadata_mode {
        // `meta_fields()` is guaranteed `Some(_)` here because metadata_mode
        // is true (either `-o` was set, or `--tsv` defaults to `[Title]`).
        match args.meta_fields() {
            Ok(Some(fields)) => match run_remote_get_meta(remote, remote_path, &fields, filter) {
                Ok(()) => process::exit(0),
                Err(e) => {
                    eprintln!("Error: {}", e);
                    process::exit(1);
                }
            },
            Ok(None) => unreachable!("metadata_mode is true => meta_fields() is Some"),
            Err(e) => {
                eprintln!("Error: {}", e);
                process::exit(1);
            }
        }
    }

    let format = args.format();
    let mut ah_args = vec![remote.ai_history_path.clone(), "get".to_string()];

    match format {
        crate::cli::GetFormat::Raw => ah_args.push("--raw".to_string()),
        crate::cli::GetFormat::Json => ah_args.push("--json".to_string()),
        crate::cli::GetFormat::Md => ah_args.push("--md".to_string()),
        crate::cli::GetFormat::Tsv => ah_args.push("--tsv".to_string()),
        crate::cli::GetFormat::Pretty => {}
    }
    append_get_filters(&mut ah_args, filter);
    if let Some(at) = &args.at {
        ah_args.push(format!("--at={at}"));
        if let Some(context) = args.context {
            ah_args.push(format!("--context={context}"));
        }
    }
    if let Some(n) = args.head {
        ah_args.push("--head".to_string());
        ah_args.push(n.to_string());
    }
    if let Some(n) = args.tail {
        ah_args.push(format!("--tail={n}"));
    }
    if let Some(n) = args.turns {
        ah_args.push(format!("--turns={n}"));
    }
    if let Some(n) = args.turn {
        ah_args.push(format!("--turn={n}"));
    }
    if let Some(n) = args.from_turn {
        ah_args.push(format!("--from-turn={n}"));
    }
    if let Some(n) = args.to_turn {
        ah_args.push(format!("--to-turn={n}"));
    }
    if args.outline {
        ah_args.push("--outline".to_string());
    }
    if let Some(n) = args.max_chars {
        ah_args.push(format!("--max-chars={n}"));
    }
    if let Some(n) = args.budget {
        ah_args.push(format!("--budget={n}"));
    }
    if args.full {
        ah_args.push("--full".to_string());
    }
    if args.follow {
        ah_args.push("--follow".to_string());
    }
    if let Some(pattern) = args.highlight.as_deref() {
        ah_args.push(format!("--highlight={}", pattern));
    }
    if !args.kind.is_empty() {
        ah_args.push("--kind".into());
        ah_args.push(
            args.kind
                .iter()
                .map(|role| role.as_str())
                .collect::<Vec<_>>()
                .join(","),
        );
    }
    if crate::color::use_color() {
        ah_args.push("--color".to_string());
    } else {
        ah_args.push("--no-color".to_string());
    }
    // Prevent the remote ai-history from starting its own pager
    ah_args.push("--no-pager".to_string());

    ah_args.push(remote_path.to_string());

    // Only allocate a pty for pretty/follow modes. Non-tty formats
    // (raw/json/md) would otherwise get LF→CRLF translation and a
    // "Pseudo-terminal will not be allocated" warning when stdout/stdin
    // is piped.
    let want_tty = matches!(format, crate::cli::GetFormat::Pretty) || args.follow;
    exec_ssh(&remote.host, &ah_args, want_tty)
}

/// Run `ssh host ai-history get <path> -o <fields> ...` and stream the captured
/// TSV with the `path` column re-tagged as `<remote>:<remote_path>` and
/// `resume_cmd` wrapped with `ssh -t -- <host> ...` so the local consumer
/// can run it directly. Streaming line-by-line keeps memory flat for
/// unbounded fields like `transcript` / `messages` / `responses`.
pub fn run_remote_get_meta(
    remote: &RemoteDef,
    remote_path: &str,
    fields: &[Field],
    filter: &crate::cli::FilterArgs,
) -> Result<(), String> {
    let field_names: Vec<&str> = fields.iter().map(|f| f.name()).collect();
    let mut ah_args = vec![
        remote.ai_history_path.clone(),
        "get".to_string(),
        "-o".to_string(),
        field_names.join(","),
    ];
    append_get_filters(&mut ah_args, filter);
    ah_args.push("--no-color".to_string());
    ah_args.push("--no-pager".to_string());
    ah_args.push(remote_path.to_string());

    let path_idxs: Vec<usize> = fields
        .iter()
        .enumerate()
        .filter_map(|(i, f)| (*f == Field::Path).then_some(i))
        .collect();
    let resume_idxs: Vec<usize> = fields
        .iter()
        .enumerate()
        .filter_map(|(i, f)| (*f == Field::ResumeCmd).then_some(i))
        .collect();
    run_ssh_streaming(remote, &ah_args, |line| {
        let out = retag_remote_get_meta_line(line, &path_idxs, &resume_idxs, remote);
        println!("{}", out);
    })
}

/// Re-tag the `path` and `resume_cmd` columns of a single remote
/// `ai-history get -o ...` TSV line. `path` becomes `<remote_name>:<remote_path>`;
/// `resume_cmd` is wrapped in `ssh -t -- <host> <quoted command>`. Both are
/// decoded via `unescape_tsv` before transformation and re-escaped via
/// `escape_tsv` afterwards so embedded tabs/newlines stay TSV-safe. All
/// duplicate `path` / `resume_cmd` columns are rewritten — taking only
/// the first would silently leak an untagged remote path / unwrapped
/// resume command in the later column(s).
pub(crate) fn retag_remote_get_meta_line(
    line: &str,
    path_idxs: &[usize],
    resume_idxs: &[usize],
    remote: &RemoteDef,
) -> String {
    if path_idxs.is_empty() && resume_idxs.is_empty() {
        return line.to_string();
    }
    let mut cols: Vec<String> = line.split('\t').map(str::to_string).collect();
    for &idx in path_idxs {
        if let Some(col) = cols.get_mut(idx) {
            let decoded = crate::output::unescape_tsv(col);
            *col = crate::output::escape_tsv(&format!("{}:{}", remote.name, decoded));
        }
    }
    for &idx in resume_idxs {
        if let Some(col) = cols.get_mut(idx) {
            let decoded = crate::output::unescape_tsv(col);
            let wrapped = format!(
                "ssh -t -- {} {}",
                shell_quote(&remote.host),
                shell_quote(&decoded)
            );
            *col = crate::output::escape_tsv(&wrapped);
        }
    }
    cols.join("\t")
}

/// Spawn `ssh -o BatchMode=yes -o ConnectTimeout=10 -- <host> <cmd>` and
/// invoke `on_line` for each newline-terminated stdout chunk. Streaming
/// avoids buffering large `transcript`/`messages` payloads in memory.
/// Stderr is drained concurrently in a background thread so a verbose
/// remote can't fill its stderr pipe and block stdout progress.
fn run_ssh_streaming<F: FnMut(&str)>(
    remote: &RemoteDef,
    args: &[String],
    mut on_line: F,
) -> Result<(), String> {
    use std::io::{BufRead, BufReader, Read};
    let remote_cmd = quote_remote_command(args);
    let debug = color::is_debug();
    if debug {
        eprintln!(
            "[debug] remote '{}': ssh {} {}",
            remote.name, remote.host, remote_cmd
        );
    }
    let mut child = process::Command::new("ssh")
        .arg("-o")
        .arg("BatchMode=yes")
        .arg("-o")
        .arg("ConnectTimeout=10")
        .arg("--")
        .arg(&remote.host)
        .arg(&remote_cmd)
        .stdout(process::Stdio::piped())
        .stderr(process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("SSH to remote '{}' ({}): {}", remote.name, remote.host, e))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| format!("SSH '{}': stdout unavailable", remote.name))?;
    // Drain stderr concurrently so a verbose remote can't deadlock us by
    // filling the stderr pipe before we finish reading stdout.
    let stderr_handle = child.stderr.take().map(|mut stderr| {
        std::thread::spawn(move || {
            let mut buf = String::new();
            let _ = stderr.read_to_string(&mut buf);
            buf
        })
    });
    for line in BufReader::new(stdout).lines() {
        let line = line.map_err(|e| format!("SSH '{}': stdout read: {}", remote.name, e))?;
        on_line(&line);
    }
    let stderr_buf = stderr_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    let status = child
        .wait()
        .map_err(|e| format!("SSH '{}': wait: {}", remote.name, e))?;
    if !status.success() {
        let trimmed = stderr_buf.trim();
        if trimmed.contains("No sessions found")
            || trimmed.contains("No projects found")
            || trimmed.contains("No memory files found")
            || trimmed.contains("No session files found")
        {
            return Ok(());
        }
        return Err(format!(
            "Remote '{}' ({}): {}",
            remote.name, remote.host, trimmed
        ));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// resume: exec SSH to resume session on remote
// ---------------------------------------------------------------------------

fn remote_resume_args(
    remote: &RemoteDef,
    remote_ref: &str,
    agent: Option<&str>,
    extra_args: &[String],
) -> Vec<String> {
    // Forward the remote ref verbatim — see `exec_remote_get` for the
    // raw-first/decoded-fallback rationale (handled remote-side).
    let mut ah_args = vec![remote.ai_history_path.clone(), "resume".to_string()];

    if let Some(agent) = agent {
        ah_args.extend(["--agent".to_string(), agent.to_string()]);
    }

    ah_args.push(remote_ref.to_string());

    if !extra_args.is_empty() {
        ah_args.push("--".to_string());
        ah_args.extend_from_slice(extra_args);
    }
    ah_args
}

pub fn exec_remote_resume(
    remote: &RemoteDef,
    remote_ref: &str,
    agent: Option<&str>,
    extra_args: &[String],
) -> ! {
    let ah_args = remote_resume_args(remote, remote_ref, agent, extra_args);
    // Resume always wants a pty: it execs the agent CLI which is interactive.
    exec_ssh(&remote.host, &ah_args, true)
}

/// Format a remote resume command for `--print` output.
pub fn format_remote_resume_command(
    remote: &RemoteDef,
    remote_ref: &str,
    agent: Option<&str>,
    extra_args: &[String],
) -> String {
    let args = remote_resume_args(remote, remote_ref, agent, extra_args);
    // Keep the quoted remote command intact through the local shell.
    format!(
        "ssh -t -- {} {}",
        shell_quote(&remote.host),
        shell_quote(&quote_remote_command(&args))
    )
}

#[cfg(test)]
mod tests;
