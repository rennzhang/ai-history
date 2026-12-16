use std::io::{Seek, SeekFrom};

use crate::agents::common::canonical_home;
use crate::agents::{self, MessageRole, compressed};
use crate::cli::{FilterArgs, GetArgs, GetFormat};
use crate::color::{self, BOLD, DIM, RESET};
use crate::output::{strip_ansi, strip_quotes};
use crate::remote;
use crate::resolver;
use crate::subcmd;
use crate::view::{self, Window};

pub fn run(args: GetArgs, filter: &FilterArgs) -> Result<(), String> {
    if let Some(at) = &args.at {
        crate::location::Location::parse(at)?;
    }
    let home = canonical_home();
    let explicit_session = subcmd::read_session_ref(args.session.as_deref())?;

    if let Some(session) = explicit_session.as_deref() {
        let unquoted = strip_quotes(session);
        if let Some((remote_def, remote_path)) = remote::parse_remote_path(unquoted) {
            remote::exec_remote_get(remote_def, remote_path, &args, filter);
        }
        remote::check_unknown_remote(unquoted)?;
    }

    // Only require an explicit REMOTE:REF when no session was given. With an
    // explicit local path (e.g. picked from interactive `--remote` mixed list),
    // we proceed against the local file even if `filter.remote` is set.
    if explicit_session.is_none() && !filter.remote.is_empty() {
        return Err(
            "Remote session lookup for 'get' requires an explicit REMOTE:REF session.\n\
             Example: ai-history get mydev:/home/user/.claude/sessions/<id>"
                .into(),
        );
    }

    let format = args.format();
    let follow = args.follow;
    let meta_fields = args.meta_fields()?;

    if !args.kind.is_empty() {
        if matches!(format, GetFormat::Raw) {
            return Err("--kind is not supported with --raw".into());
        }
        if meta_fields.is_some() {
            return Err("--kind is not supported with metadata output (-o/--tsv)".into());
        }
        if args.at.is_some() {
            return Err(
                "--kind is not supported with --at; filter search hits with search --kind".into(),
            );
        }
    }
    // An inverted `--from-turn`/`--to-turn` pair is a parameter error before
    // any I/O; whether the range exists in the session is checked while
    // rendering (that needs a scan).
    if let (Some(from), Some(to)) = (args.from_turn, args.to_turn)
        && from > to
    {
        return Err(format!(
            "Invalid turn range: --from-turn {from} is after --to-turn {to}"
        ));
    }

    // A `get` with no window flag would pour a whole transcript (easily
    // hundreds of megabytes) into a pipe. When stdout is not a terminal, show
    // the newest turns instead and say so on stderr; stdout stays pure data,
    // `--turns 0` and `--full` still mean "everything", and an interactive
    // stdout (or the pager) keeps the whole transcript.
    //
    // `--budget` and `--full` are themselves ways of saying how much output
    // is wanted (a hard character cap, or all of it), so they replace the
    // implicit window rather than sit inside it; `--max-chars` only reshapes
    // each body and leaves the window implicit.
    let window_flag = args.turns.is_some()
        || args.head.is_some()
        || args.tail.is_some()
        || args.turn.is_some()
        || args.from_turn.is_some()
        || args.to_turn.is_some()
        || args.budget.is_some()
        || args.full
        || args.outline
        || args.at.is_some();
    let implicit_window = !(window_flag
        || follow
        || meta_fields.is_some()
        || matches!(format, GetFormat::Raw)
        || std::io::IsTerminal::is_terminal(&std::io::stdout())
        || crate::pager::is_active());
    if implicit_window {
        eprintln!(
            "implicit window: stdout is not a terminal, so only the last {} turns are printed; \
             pass --turns 0 or --full for the whole session",
            view::DEFAULT_IMPLICIT_TURNS
        );
    }
    let window = if implicit_window {
        Window::Turns(view::DEFAULT_IMPLICIT_TURNS)
    } else {
        Window::from_args(&args)
    };

    // Validate --follow early before any I/O or session resolution
    if follow && !matches!(format, GetFormat::Pretty) {
        return Err("--follow is only supported with --pretty format".into());
    }

    let filters = filter.to_filters();
    let path = if let Some(session) = explicit_session.as_deref() {
        subcmd::resolve_session_ref(session, &home, filter.agent.as_deref())?
    } else {
        subcmd::resolve_session(
            None,
            filter.query.as_deref(),
            &filters,
            &home,
            filter.search_mode(),
            filter.since_time()?,
            filter.until_time()?,
        )?
    };

    render_session(&path, &home, &args, filter, window, format, meta_fields)
}

fn render_session(
    path: &std::path::Path,
    home: &std::path::Path,
    args: &GetArgs,
    filter: &FilterArgs,
    window: Window,
    format: GetFormat,
    meta_fields: Option<Vec<crate::cli::Field>>,
) -> Result<(), String> {
    let plugin = agents::find_plugin_for_path(path);
    if plugin.is_compressed(path) && plugin.session_mtime(path).is_none() {
        return Err("Unreadable compressed Codex session header".into());
    }

    if let Some(fields) = meta_fields {
        let query = filter.query.clone().unwrap_or_default();
        // Validate -q early so a malformed regex doesn't silently turn into
        // an empty `matched` field — but only when `matched` was actually
        // requested. Other fields (`title`, `transcript`, …) don't depend
        // on the query, so an invalid `-q` shouldn't break them. Use the
        // engine `ResolveOpts::new` picks for this search_mode (bytes for
        // `raw`, text otherwise) since their syntax differs.
        if !query.is_empty() && fields.contains(&crate::cli::Field::Matched) {
            match filter.search_mode() {
                crate::cli::SearchMode::Raw => regex::bytes::Regex::new(&format!("(?iu){}", query))
                    .map(drop)
                    .map_err(|e| format!("Invalid regex '{}': {}", query, e))?,
                crate::cli::SearchMode::Text | crate::cli::SearchMode::Prompt => {
                    regex::Regex::new(&format!("(?i){}", query))
                        .map(drop)
                        .map_err(|e| format!("Invalid regex '{}': {}", query, e))?
                }
            }
        }
        return run_meta(path, home, &fields, &query, filter.search_mode());
    }

    let mut opts = view::Options::new(
        if matches!(format, GetFormat::Md) {
            view::Fmt::Md
        } else {
            view::Fmt::Pretty
        },
        color::use_color(),
    );
    opts.max_chars = args
        .max_chars
        .map_or(view::DEFAULT_MAX_CHARS, |chars| chars as usize);
    opts.budget = args.budget.map(|budget| budget as usize);
    opts.full = args.full;
    opts.roles = view::RoleFilter::from_flags(
        args.kind
            .iter()
            .any(|role| matches!(role, crate::cli::GetRole::User)),
        args.kind
            .iter()
            .any(|role| matches!(role, crate::cli::GetRole::Assistant)),
    );
    if let Some(pattern) = args.highlight.as_deref() {
        opts.highlight = view::compile_highlight(pattern)?;
    }

    // `--at` prints the search records around one position; `--max-chars` and
    // `--full` cap their bodies like every other output (`--budget` is a turn
    // window and is rejected with `--at`).
    if let Some(at) = &args.at {
        return run_at(path, at, args.context.unwrap_or(2) as usize, format, &opts);
    }

    // `--outline` prints one line per turn instead of a transcript.
    if args.outline {
        let fmt = if matches!(format, GetFormat::Md) {
            view::Fmt::Md
        } else {
            view::Fmt::Pretty
        };
        return view::render_outline(
            path,
            args.turns,
            fmt,
            matches!(format, GetFormat::Json),
            opts.roles,
        );
    }

    // Validate --follow against plugin capability before displaying anything
    if args.follow && !plugin.can_follow() {
        return Err(format!(
            "--follow is not supported for {} sessions",
            plugin.id()
        ));
    }

    match format {
        GetFormat::Raw => {
            plugin
                .write_raw_content(path, &mut std::io::stdout().lock())
                .map_err(|e| format!("Failed to read session: {e}"))?;
        }
        GetFormat::Pretty | GetFormat::Md => view::render_transcript(path, window, &opts)?,
        GetFormat::Json => view::render_json(path, window, &opts)?,
        GetFormat::Tsv => unreachable!("handled by meta_fields above"),
    }

    if args.follow {
        run_follow(path, plugin, opts.highlight.as_ref())?;
    }

    Ok(())
}

/// Output session metadata fields as TSV.
fn run_meta(
    path: &std::path::Path,
    home: &std::path::Path,
    fields: &[crate::cli::Field],
    query: &str,
    search_mode: crate::cli::SearchMode,
) -> Result<(), String> {
    emit_session_meta_tsv(path, home, fields, query, search_mode)
}

/// Resolve metadata fields for a single session and print them as TSV.
/// Shared by `get::run_meta` (`ai-history get -o ...`) and `fuzzy::print_session_fields`
/// (post-selection output for `ai-history list -i -o ...` / `ai-history get -i -o ...`) so the
/// two paths stay structurally identical (no truncation, query/search-mode
/// threading, running/pid enrichment, TSV escaping).
pub(crate) fn emit_session_meta_tsv(
    path: &std::path::Path,
    home: &std::path::Path,
    fields: &[crate::cli::Field],
    query: &str,
    search_mode: crate::cli::SearchMode,
) -> Result<(), String> {
    let plugin = agents::find_plugin_for_path(path);
    // Fail fast if the file is unreadable so scripts get a non-zero exit
    // instead of plausible-but-empty TSV values.
    let mtime = plugin
        .session_mtime(path)
        .ok_or_else(|| format!("Failed to read session metadata: {}", path.display()))?;
    // Pass query through to ResolveOpts so the `matched` field can populate
    // for `ai-history get -q QUERY -o matched`. transcript_limit/title_limit = 0 to
    // avoid truncating fields like `transcript`/`first_prompt`/`title` —
    // metadata mode is for scripting and should be lossless.
    let opts = resolver::ResolveOpts::new(query, 0, 0).with_search_mode(search_mode);
    // running/pid enrichment needs Id; resolve it alongside even if not asked.
    let needs_id = (fields.contains(&crate::cli::Field::Running)
        || fields.contains(&crate::cli::Field::Pid))
        && !fields.contains(&crate::cli::Field::Id);
    let mut resolve_set: Vec<crate::cli::Field> = fields.to_vec();
    if needs_id {
        resolve_set.push(crate::cli::Field::Id);
    }
    let mut resolved = compressed::checked_read(|| {
        resolver::resolve_fields(path, plugin, mtime, home, &resolve_set, &opts)
    })?;
    // The pipeline path enriches `running`/`pid` from the live pid map; do
    // the same here so `ai-history get -o running,pid` returns truthful values.
    enrich_running_pid(&mut resolved, fields, path);
    // Escape `\t` / `\n` / `\r` in every field value (including
    // `Field::Path`) so multiline fields like `transcript`/`first_prompt`/
    // `matched` don't break TSV row/column boundaries. Backslashes pass
    // through verbatim — `escape_tsv` is intentionally non-symmetric so
    // non-path fields stay readable. Paths with literal tabs/newlines (rare
    // but legal on Unix) round-trip via `subcmd::resolve_session_ref`'s
    // raw-first / `unescape_tsv`-fallback ordering.
    let values: Vec<String> = fields
        .iter()
        .map(|f| crate::output::escape_tsv(resolved.get(f).map(|s| s.as_str()).unwrap_or("")))
        .collect();
    println!("{}", values.join("\t"));
    Ok(())
}

/// Inject the `running` / `pid` fields from the live PID map into a resolved
/// field set. Mirrors what `pipeline::run_pipeline` does for the list path so
/// metadata mode stays consistent.
pub(crate) fn enrich_running_pid(
    resolved: &mut std::collections::BTreeMap<crate::cli::Field, String>,
    requested: &[crate::cli::Field],
    path: &std::path::Path,
) {
    use crate::cli::Field;
    if !requested.contains(&Field::Running) && !requested.contains(&Field::Pid) {
        return;
    }
    let id = resolved.get(&Field::Id).cloned().unwrap_or_default();
    // Match the list/pipeline normalization: a session that the pid map
    // doesn't know about (no Id, archived, subagent, etc.) reports
    // running=false / pid="" rather than leaving the fields empty, so
    // `ai-history get -o running` is the same boolean shape as `ai-history list -o running`.
    let entry = if id.is_empty() {
        None
    } else {
        crate::config::find_agent_for_path(path).and_then(|owner| {
            crate::agents::running_session_map()
                .get(owner.id.as_str())?
                .get(&id)
                .copied()
        })
    };
    if requested.contains(&Field::Running) {
        let v = if entry.is_some() { "true" } else { "false" };
        resolved.insert(Field::Running, v.to_string());
    }
    if requested.contains(&Field::Pid) {
        let v = entry.flatten().map(|p| p.to_string()).unwrap_or_default();
        resolved.insert(Field::Pid, v);
    }
}

/// Follow a session file for new messages (like tail -f).
/// Seeks to end of file and polls for new JSONL lines, printing them as pretty output.
fn run_follow(
    path: &std::path::Path,
    plugin: &dyn agents::AgentPlugin,
    hl_re: Option<&regex::Regex>,
) -> Result<(), String> {
    let is_tty = color::use_color();

    let mut file =
        std::fs::File::open(path).map_err(|e| format!("Failed to open for follow: {}", e))?;
    // Seek to current end
    let mut pos = file
        .seek(SeekFrom::End(0))
        .map_err(|e| format!("Failed to seek: {}", e))?;

    if is_tty {
        eprintln!(
            "{}--- following {} (Ctrl-C to stop) ---{}",
            DIM,
            path.display(),
            RESET
        );
    } else {
        eprintln!("--- following {} (Ctrl-C to stop) ---", path.display());
    }

    // Buffer for incomplete trailing lines across iterations
    let mut remainder = Vec::new();

    loop {
        std::thread::sleep(std::time::Duration::from_millis(300));

        let meta = std::fs::metadata(path).map_err(|e| format!("Failed to stat: {}", e))?;
        let new_len = meta.len();
        if new_len < pos {
            // File was truncated/rotated — re-open and reset
            file = std::fs::File::open(path)
                .map_err(|e| format!("Failed to re-open after rotation: {}", e))?;
            pos = 0;
            remainder.clear();
        }
        if new_len <= pos {
            continue;
        }

        file.seek(SeekFrom::Start(pos))
            .map_err(|e| format!("Failed to seek: {}", e))?;

        // Read appended bytes in bounded chunks to cap memory usage.
        let chunk_size = ((new_len - pos) as usize).min(64 * 1024);
        let mut buf = vec![0u8; chunk_size];
        use std::io::Read;
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("Failed to read: {}", e))?;
        buf.truncate(n);
        pos += n as u64;

        // Prepend any leftover bytes from the previous iteration
        if !remainder.is_empty() {
            remainder.extend_from_slice(&buf);
            buf = std::mem::take(&mut remainder);
        }

        // If data doesn't end with newline, save trailing incomplete line for next iteration
        if !buf.is_empty() && buf[buf.len() - 1] != b'\n' {
            if let Some(last_nl) = memchr::memrchr(b'\n', &buf) {
                remainder = buf[last_nl + 1..].to_vec();
                buf.truncate(last_nl + 1);
            } else {
                // No newline at all — entire chunk is incomplete
                remainder = buf;
                continue;
            }
        }

        for line_bytes in buf.split(|&b| b == b'\n') {
            if line_bytes.len() < 2 {
                continue;
            }
            let line = match std::str::from_utf8(line_bytes) {
                Ok(l) => l,
                Err(_) => continue,
            };
            if let Ok(val) = serde_json::from_str::<serde_json::Value>(line) {
                for message in plugin.messages_from_value(&val) {
                    println!();
                    let text = strip_ansi(&message.text);
                    let text = if is_tty {
                        if let Some(re) = hl_re {
                            view::highlight_text(&text, re)
                        } else {
                            text
                        }
                    } else {
                        text
                    };
                    match message.role {
                        MessageRole::User => {
                            if is_tty {
                                println!("{}>>> {}{}", BOLD, text, RESET);
                            } else {
                                println!(">>> {}", text);
                            }
                        }
                        MessageRole::Assistant => {
                            if is_tty {
                                print!("{}{}{}", DIM, text, RESET);
                            } else {
                                print!("{}", text);
                            }
                            println!();
                        }
                    }
                }
            }
        }
    }
}

/// Navigate the same unfiltered source-record stream used by occurrence
/// search. `opts` carries the body cap (`--max-chars` / `--full`): the
/// records around a position are as long as any other output.
fn run_at(
    path: &std::path::Path,
    token: &str,
    context: usize,
    format: GetFormat,
    opts: &view::Options,
) -> Result<(), String> {
    use crate::agents::entries::{RecordVisitor, SearchKind};
    let loc = crate::location::Location::parse(token)?;
    let plugin = agents::find_plugin_for_path(path);
    let lower = loc.record.saturating_sub(context).max(1);
    let upper = loc.record.saturating_add(context);
    let mut texts: Vec<(usize, usize, SearchKind, String)> = Vec::new();
    let mut found = false;
    let mut valid = false;
    let bounded = plugin.has_compressed_segment(path);
    let mut retained = 0;
    compressed::checked_read(|| {
        plugin.iter_search_records(
            path,
            &mut RecordVisitor::new(&mut |record, fragment, kind, text, fingerprint| {
                if record > upper {
                    return false;
                }
                if record == loc.record && fragment == loc.fragment {
                    found = true;
                    valid = loc.matches(text, fingerprint);
                    if !valid {
                        return false;
                    }
                }
                if record >= lower {
                    if bounded {
                        retained += text.len() + size_of::<(usize, usize, SearchKind, String)>();
                        if !compressed::within_budget(retained) {
                            return false;
                        }
                    }
                    texts.push((record, fragment, kind, text.to_string()));
                }
                true
            }),
        );
    })?;
    if !found || !valid {
        return Err(
            "Search position is stale or does not belong to this session; run search again".into(),
        );
    }
    for (record, fragment, kind, text) in texts {
        let selected = record == loc.record && fragment == loc.fragment;
        // The body cap applies here too, and what it keeps must include the
        // match: the window is chosen around the selected match and the
        // offsets come back relative to the printed text.
        let window = view::cap_record(
            &text,
            selected.then_some((loc.start, loc.end)),
            record,
            fragment,
            opts.max_chars,
            opts.full,
        );
        match format {
            GetFormat::Json => println!(
                "{}",
                serde_json::json!({
                    "record": record, "fragment": fragment, "kind": kind,
                    "text": window.text,
                    "selected": selected,
                    "match_start": window.match_start, "match_end": window.match_end,
                    "omitted_before": window.omitted_before,
                    "omitted_after": window.omitted_after,
                    "truncated": window.truncated,
                })
            ),
            GetFormat::Pretty | GetFormat::Md => {
                let marker = if selected { ">" } else { " " };
                if matches!(format, GetFormat::Md) {
                    println!(
                        "## {} {} ({}.{})\n",
                        marker,
                        kind.as_str(),
                        record,
                        fragment
                    );
                } else {
                    println!("{} [{}] {}.{}", marker, kind.as_str(), record, fragment);
                }
                let safe = |s: &str| {
                    s.split('\n')
                        .map(crate::search_hits::display_text)
                        .collect::<Vec<_>>()
                        .join("\n")
                };
                let rendered = match (window.match_start, window.match_end) {
                    (Some(start), Some(end))
                        if selected
                            && color::use_color()
                            && matches!(format, GetFormat::Pretty) =>
                    {
                        format!(
                            "{}{}{}",
                            safe(&window.text[..start]),
                            color::colorize(
                                crate::color::BOLD_YELLOW,
                                &safe(&window.text[start..end])
                            ),
                            safe(&window.text[end..])
                        )
                    }
                    _ => safe(&window.text),
                };
                println!("{}\n", rendered);
            }
            _ => return Err("--at requires pretty, JSON or Markdown output".into()),
        }
    }
    Ok(())
}
