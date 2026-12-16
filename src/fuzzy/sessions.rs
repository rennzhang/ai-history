//! Interactive session selection for listing, reading and resuming.
use super::*;

use crate::session::Session;

enum PickerFormat {
    Columns,
    ListLtsv,
    ResumeLtsv,
}

fn picker_input(
    sessions: &[Session],
    display_fields: &[Field],
    format: PickerFormat,
) -> (String, String) {
    // Extract keys (shell-quoted paths) and display rows
    let visible_fields: Vec<&Field> = display_fields
        .iter()
        .filter(|f| **f != Field::Path)
        .collect();
    let keys: Vec<String> = sessions
        .iter()
        .map(|s| shell_quote(s.fields.get(&Field::Path).map(|v| v.as_str()).unwrap_or("")))
        .collect();
    let rows: Vec<Vec<String>> = sessions
        .iter()
        .map(|s| {
            visible_fields
                .iter()
                .map(|f| sanitize_for_display(s.fields.get(f).map(|v| v.as_str()).unwrap_or("")))
                .collect()
        })
        .collect();

    match format {
        PickerFormat::ListLtsv => {
            let field_names: Vec<String> = visible_fields
                .iter()
                .map(|f| f.name().to_string())
                .collect();
            let mut inp = String::new();
            for (i, key) in keys.iter().enumerate() {
                // The `path:` value is round-tripped through `unescape_tsv` after
                // fzf selection, so encode losslessly. Display values use the
                // simple escape since they're never decoded.
                inp.push_str(&format!("path:{}", output::escape_tsv_lossless(key)));
                inp.push('\t');
                let marker = if sessions[i]
                    .fields
                    .get(&Field::Running)
                    .is_some_and(|v| v == "true")
                {
                    "\x1b[32mR\x1b[0m "
                } else {
                    "  "
                };
                inp.push_str(marker);
                for (j, val) in rows[i].iter().enumerate() {
                    inp.push_str(&format!("{}:{}", field_names[j], output::escape_tsv(val)));
                    if j < rows[i].len() - 1 {
                        inp.push('\t');
                    }
                }
                inp.push('\n');
            }
            let count = visible_fields.len();
            (inp, format!("--with-nth=2..{}", count + 2))
        }
        PickerFormat::ResumeLtsv => {
            let field_names: Vec<String> = visible_fields
                .iter()
                .map(|f| f.name().to_string())
                .collect();
            // Lossless encoder for the round-tripped `path:` key; simple
            // encoder for visible columns (otherwise fields like `title`
            // containing `C:\foo` would render with doubled backslashes in
            // the picker).
            let inp = build_ltsv_input(
                "path",
                &keys,
                &rows,
                &field_names,
                output::escape_tsv_lossless,
                output::escape_tsv,
            );
            let count = visible_fields.len();
            (inp, format!("--with-nth=2..{}", count + 1))
        }
        PickerFormat::Columns => {
            let widths = compute_column_widths(&rows);
            let colors: Vec<&str> = visible_fields
                .iter()
                .map(|f| output::field_color(f))
                .collect();
            let mut inp = String::new();
            for (i, key) in keys.iter().enumerate() {
                inp.push_str(key);
                inp.push('\t');
                let marker = if sessions[i]
                    .fields
                    .get(&Field::Running)
                    .is_some_and(|v| v == "true")
                {
                    "\x1b[32mR\x1b[0m "
                } else {
                    "  "
                };
                inp.push_str(marker);
                inp.push_str(&format_columns(&rows[i], &widths, &colors));
                inp.push('\n');
            }
            (inp, "--with-nth=2..".to_string())
        }
    }
}

fn pick_session(
    ia: &InteractiveArgs,
    sessions: &[Session],
    display_fields: &[Field],
    format: PickerFormat,
) -> Result<Option<String>, String> {
    let selector = resolve_selector(ia);
    let preview = use_preview(ia, &selector);
    let ltsv = !matches!(format, PickerFormat::Columns);
    let (input, with_nth) = picker_input(sessions, display_fields, format);
    let mut selector_args: Vec<String> = vec![
        "--ansi".to_string(),
        "--no-sort".to_string(),
        "--delimiter=\t".to_string(),
        with_nth,
    ];

    if preview {
        let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("ai-history"));
        let exe_quoted = shell_quote(&exe.to_string_lossy());
        selector_args.push(format!(
            "--preview={}",
            preview_sh(
                true,
                ltsv,
                "path",
                &format!("{} get --color \"$p\"", exe_quoted)
            )
        ));
        selector_args.push("--preview-window=right:60%:wrap".to_string());
        push_preview_search_binds(&mut selector_args, &exe_quoted, ltsv, "path", &selector);
    }

    let selected = match run_selector(&selector, &selector_args, &input)? {
        Some(s) => s,
        None => return Ok(None),
    };

    let first = selected.split('\t').next().unwrap_or("");
    let quoted = first.strip_prefix("path:").unwrap_or(first);
    // In LTSV mode the `path:` value was `escape_tsv`d before being fed to
    // the selector (paths with literal tabs/newlines could otherwise break
    // the row); decode it back here so the recovered path matches what
    // exists on disk.
    let path = if ltsv {
        strip_shell_quote(&output::unescape_tsv(quoted))
    } else {
        strip_shell_quote(quoted)
    };
    if path.is_empty() {
        return Ok(None);
    }
    Ok(Some(path))
}
pub fn run_list(args: &ListArgs, ia: &InteractiveArgs, filter: &FilterArgs) -> Result<(), String> {
    let default_display = || {
        vec![
            Field::Agent,
            Field::Project,
            Field::ModifiedAt,
            Field::Title,
        ]
    };

    let output_fields = match args.common.parse_fields()? {
        Some(fields) if fields.is_empty() => {
            return Err(
                "-o/--fields requires at least one field name (got empty list)".to_string(),
            );
        }
        Some(fields) => Some(crate::cli::hoist_path_first(fields)),
        None => None,
    };

    // Display columns come from --interactive-display only. We deliberately
    // do NOT fall back to `-o` here: doing so would force the candidate
    // pipeline to resolve heavy fields (`transcript`, `messages`, `matched`,
    // …) for every session before fzf even opens, and `matched` in particular
    // would be silently empty (the picker pipeline uses
    // `default_with_title_limit(30)` rather than the query-aware opts), which
    // drops every candidate. Keep the picker showing the cheap default
    // columns and let the user opt in via --interactive-display.
    // list -i picker uses default_with_title_limit(30) (not query-aware), so
    // matched would always be empty — disallow.
    let display_fields = ia
        .parse_display_fields(false)?
        .unwrap_or_else(default_display);

    let sort_field = args.sort_field()?;
    let mut resolve_fields = vec![Field::Path, Field::Id];
    for f in &display_fields {
        if *f != Field::Path && *f != Field::Id {
            resolve_fields.push(*f);
        }
    }
    // Don't pre-resolve `output_fields` here: doing so would force every
    // candidate session to be parsed for heavy fields like `transcript` /
    // `messages` / `responses` *before* fzf even opens. The selected session
    // is re-resolved with the full output field set in print_session_fields.
    if !resolve_fields.contains(&sort_field) {
        resolve_fields.push(sort_field);
    }

    let query = filter.query.clone().unwrap_or_default();
    let result = pipeline::run_pipeline(&pipeline::PipelineParams {
        resolve_fields: resolve_fields.clone(),
        resolve_opts: resolver::ResolveOpts::default_with_title_limit(30),
        filters: filter.to_filters(),
        title_re: filter.title_regex()?,
        all_words: filter.all_words,
        since: filter.since_time()?,
        until: filter.until_time()?,
        query,
        search_mode: filter.search_mode(),
        sort_field,
        sort_order: SortOrder::Desc,
        collect_limit: filter.scan,
        canonical_first: false,
        running: filter.running,
        require_resume_cmd: false,
    })?;
    let mut sessions = result.sessions;

    remote::merge_into_sessions(
        &mut sessions,
        filter,
        &resolve_fields,
        sort_field,
        SortOrder::Desc,
    )?;

    // `list --limit` caps the picker's candidates too: `list -i --limit N`
    // selects among the same N rows the plain listing would print.
    if args.limit > 0 && sessions.len() > args.limit {
        sessions.truncate(args.limit);
    }

    if sessions.is_empty() {
        return Err("No sessions found.".to_string());
    }

    let format = if args.ltsv() {
        PickerFormat::ListLtsv
    } else {
        PickerFormat::Columns
    };
    let Some(path) = pick_session(ia, &sessions, &display_fields, format)? else {
        return Ok(());
    };
    match &output_fields {
        Some(fields) => {
            // Remote picks (tagged `name:/path` by `merge_into_sessions`) are
            // not local files; forward via SSH and re-tag the path column.
            if let Some((remote_def, remote_path)) = remote::parse_remote_path(&path) {
                remote::run_remote_get_meta(remote_def, remote_path, fields, filter)?;
            } else {
                print_session_fields(
                    &path,
                    fields,
                    &filter.query.clone().unwrap_or_default(),
                    filter.search_mode(),
                )?;
            }
        }
        None => println!("{}", path),
    }
    Ok(())
}

pub fn run_get(args: &GetArgs, ia: &InteractiveArgs, filter: &FilterArgs) -> Result<(), String> {
    let meta_fields = args.meta_fields()?;

    let default_display = || {
        vec![
            Field::Agent,
            Field::Project,
            Field::ModifiedAt,
            Field::Title,
        ]
    };

    // get -i pipeline uses query-aware ResolveOpts below, so matched
    // populates correctly here — allow it in --interactive-display.
    let display_fields = ia
        .parse_display_fields(true)?
        .unwrap_or_else(default_display);

    let mut resolve_fields = vec![Field::Path, Field::Id, Field::ModifiedAt];
    for f in &display_fields {
        if !resolve_fields.contains(f) {
            resolve_fields.push(*f);
        }
    }
    // Don't pre-resolve `meta_fields` for the selector pass — heavy fields
    // would slow down `ai-history get -i -o transcript` significantly. The selected
    // session is re-resolved in print_session_fields.

    let query = filter.query.clone().unwrap_or_default();
    let resolve_opts =
        resolver::ResolveOpts::new(&query, 500, 30).with_search_mode(filter.search_mode());
    let result = pipeline::run_pipeline(&pipeline::PipelineParams {
        resolve_fields: resolve_fields.clone(),
        resolve_opts,
        filters: filter.to_filters(),
        title_re: filter.title_regex()?,
        all_words: filter.all_words,
        since: filter.since_time()?,
        until: filter.until_time()?,
        query,
        search_mode: filter.search_mode(),
        sort_field: Field::ModifiedAt,
        sort_order: SortOrder::Desc,
        collect_limit: filter.scan,
        canonical_first: false,
        running: filter.running,
        require_resume_cmd: false,
    })?;
    let mut sessions = result.sessions;

    remote::merge_into_sessions(
        &mut sessions,
        filter,
        &resolve_fields,
        Field::ModifiedAt,
        SortOrder::Desc,
    )?;

    if sessions.is_empty() {
        return Err("No sessions found.".to_string());
    }

    let Some(path_str) = pick_session(ia, &sessions, &display_fields, PickerFormat::Columns)?
    else {
        return Ok(());
    };
    if let Some(ref fields) = meta_fields {
        // Remote picks (tagged `remote:path` by `merge_into_sessions`) need
        // SSH forwarding; the local resolver can't read remote files.
        if let Some((remote_def, remote_path)) = remote::parse_remote_path(&path_str) {
            return remote::run_remote_get_meta(remote_def, remote_path, fields, filter);
        }
        let query = filter.query.clone().unwrap_or_default();
        return print_session_fields(&path_str, fields, &query, filter.search_mode());
    }

    let mut get_args = GetArgs::with_session(args.head, Some(path_str), args.highlight.clone());
    get_args.at = args.at.clone();
    get_args.context = args.context;
    crate::get::run(get_args, filter)
}

// ── Resume (interactive) ──

pub fn run_resume(
    args: &ResumeArgs,
    ia: &InteractiveArgs,
    filter: &FilterArgs,
) -> Result<(), String> {
    use crate::resume;

    let display_fields = args.common.parse_fields()?.unwrap_or_else(|| {
        vec![
            Field::Agent,
            Field::Project,
            Field::ModifiedAt,
            Field::Title,
        ]
    });
    let mut resolve_fields = vec![Field::Path, Field::Id, Field::ResumeCmd, Field::ModifiedAt];
    for f in &display_fields {
        if !resolve_fields.contains(f) {
            resolve_fields.push(*f);
        }
    }

    let result = pipeline::run_pipeline(&pipeline::PipelineParams {
        resolve_fields: resolve_fields.clone(),
        resolve_opts: resolver::ResolveOpts::default_with_title_limit(30),
        filters: filter.to_filters(),
        title_re: filter.title_regex()?,
        all_words: filter.all_words,
        since: filter.since_time()?,
        until: filter.until_time()?,
        query: filter.query.clone().unwrap_or_default(),
        search_mode: filter.search_mode(),
        sort_field: Field::ModifiedAt,
        sort_order: SortOrder::Desc,
        collect_limit: filter.scan,
        canonical_first: false,
        running: filter.running,
        require_resume_cmd: true,
    })?;
    let mut sessions = result.sessions;

    // Remote sessions get resume_cmd from remote ai-history, so require_resume_cmd
    // filtering is already done on the remote side.
    remote::merge_into_sessions(
        &mut sessions,
        filter,
        &resolve_fields,
        Field::ModifiedAt,
        SortOrder::Desc,
    )?;

    if sessions.is_empty() {
        return Err("No resumable sessions found.".to_string());
    }

    let format = if args.ltsv {
        PickerFormat::ResumeLtsv
    } else {
        PickerFormat::Columns
    };
    let Some(path_str) = pick_session(ia, &sessions, &display_fields, format)? else {
        return Ok(());
    };
    resume::run_with_session(Some(path_str), args, filter)
}
