mod agents;
mod cli;
mod cli_spec;
mod collector;
mod color;
mod config;
mod fts;
mod fuzzy;
mod get;
mod location;
mod man;
mod memory;
mod output;
mod pager;
mod pipeline;
mod projects;
mod remote;
mod resolver;
mod resume;
mod search;
mod search_hits;
mod session;
mod subcmd;
mod title;
mod view;

mod inventory;

use clap::{CommandFactory, Parser};

use agents::common::canonical_home;
use cli::{Args, Cli, Commands, Field, ProjectsResolvedArgs};
use cli_spec::CliError;
use color::{BOLD, DIM, RESET};

/// Report a command failure through the shared CLI error contract.
fn fail(error: String) -> ! {
    CliError::from_message(error).report()
}

/// Report a failure of a command that scans session files. An empty result
/// under a scan cap points at `--scan`/`-n` instead of only at the filters:
/// the cap is what decides how many files were ever looked at.
fn fail_scanned(error: String, filter: &cli::FilterArgs) -> ! {
    let mut failure = CliError::from_message(error);
    if failure.kind == cli_spec::ErrorType::NotFound && filter.scan > 0 {
        failure = failure.with_suggestion(cli_spec::SCAN_LIMIT_SUGGESTION);
    }
    failure.report()
}

fn main() {
    // Suppress broken pipe panics (e.g. `ai-history list | head`)
    // SAFETY: Restoring default SIGPIPE behavior so that piping to `head` etc.
    // doesn't cause a panic on broken pipe. This is standard practice for CLI tools.
    #[cfg(unix)]
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }

    let home = canonical_home();
    config::init(&home);

    // `try_parse` keeps `--help` / `--version` on stdout with code 0, and
    // turns usage errors into a `param_error` envelope (exit code 2).
    let argv: Vec<String> = std::env::args().collect();
    let mut cli = match Cli::try_parse_from(&argv) {
        Ok(cli) => cli,
        Err(err) => cli_spec::exit_on_parse_error(err),
    };
    // `--format` is the global spelling of each command's output flags.
    if let Err(error) = cli_spec::apply_format_alias(&mut cli.command) {
        error.report();
    }

    let mut filter = cli.filter;

    // -A: expand to -a + all configured remotes (union with any explicit --remote)
    if filter.all_remote {
        filter.all = true;
        let all_names: Vec<String> = config::remotes().iter().map(|r| r.name.clone()).collect();
        if all_names.is_empty() && filter.remote.is_empty() {
            eprintln!(
                "Warning: -A specified but no remotes are configured in ~/.ai-historyrc. \
                 Add a [remotes.<name>] section to enable remote aggregation."
            );
        }
        for name in all_names {
            if !filter.remote.contains(&name) {
                filter.remote.push(name);
            }
        }
    }
    let ia = cli.ia;
    color::init_color(filter.color, filter.no_color);
    color::init_debug(filter.debug);
    collector::init_exclude_archived(filter.no_archived);
    collector::init_include_subagents(filter.subagents);

    // --interactive-display only applies to `list -i` and `get -i`. Reject
    // it on commands that ignore it so users find out about the typo
    // immediately instead of silently getting default columns.
    if ia.interactive_display.is_some()
        && !matches!(&cli.command, Commands::List(_) | Commands::Get(_))
    {
        CliError::param(
            "--interactive-display is only supported for `ai-history list -i` and `ai-history get -i`.",
        )
        .report();
    }
    // Validate the display field list up front so even short-circuit paths
    // like `ai-history list -i --list-fields` surface invalid field names instead of
    // silently ignoring them.
    // Up-front sanity check (catches typos / empty / `path` / etc. before
    // short-circuit paths like `--list-fields`). Pick the same
    // `allow_matched` setting the dispatched command would use, so the early
    // path doesn't silently accept invalid combinations: list = false (its
    // picker uses display-only resolve opts), get = true (query-aware).
    let allow_matched_here = matches!(&cli.command, Commands::Get(_));
    if let Err(e) = ia.parse_display_fields(allow_matched_here) {
        fail(e);
    }

    // Set up pager before command dispatch (must be after color init).
    // The _pager guard keeps the pager child alive; it's waited on drop.
    let _pager = if !filter.no_pager && !ia.interactive {
        match &cli.command {
            Commands::List(args) if args.wants_pager() => pager::setup(false),
            Commands::Search(args) if !args.json && !args.tsv => pager::setup(false),
            Commands::Get(args) if args.wants_pager() => pager::setup(false),
            Commands::Projects(args) if args.wants_pager() => pager::setup(false),
            Commands::Memory(args) if args.wants_pager() => pager::setup(false),
            Commands::Agents(args) if args.wants_pager() => pager::setup(false),
            _ => None,
        }
    } else {
        None
    };

    dispatch(cli.command, filter, ia);
}

fn dispatch(command: Commands, filter: cli::FilterArgs, ia: cli::InteractiveArgs) {
    match command {
        Commands::Search(args) => {
            if let Err(e) = search_hits::run(args, filter, &ia) {
                fail(e);
            }
        }
        Commands::List(args) => dispatch_list(args, &ia, &filter),
        Commands::Get(args) => {
            if ia.interactive {
                if let Err(e) = fuzzy::run_get(&args, &ia, &filter) {
                    fail(e);
                }
            } else if let Err(e) = get::run(args, &filter) {
                fail(e);
            }
        }
        Commands::Resume(args) => {
            if ia.interactive {
                if let Err(e) = fuzzy::run_resume(&args, &ia, &filter) {
                    fail(e);
                }
            } else if let Err(e) = resume::run(args, &filter) {
                fail(e);
            }
        }
        Commands::Doctor(_) => match cli_spec::doctor() {
            Ok(report) => println!("{report}"),
            Err(error) => error.report(),
        },
        Commands::Smoke(_) => match cli_spec::smoke() {
            Ok(report) => println!("{report}"),
            Err(error) => error.report(),
        },
        Commands::Completion(args) => {
            let mut cmd = Cli::command();
            clap_complete::generate(args.shell, &mut cmd, "ai-history", &mut std::io::stdout());
        }
        Commands::Man(args) => {
            if let Some(out_dir) = args.out_dir {
                man::generate_all(&out_dir).expect("Failed to generate man pages");
            } else {
                man::generate(&mut std::io::stdout(), args.subcommand.as_deref())
                    .expect("Failed to generate man page");
            }
        }
        Commands::Projects(args) => {
            if args.field_list {
                print_field_list(
                    cli::ProjectField::all()
                        .iter()
                        .map(|f| (f.name(), f.description(), f.example())),
                    args.json,
                );
                return;
            }
            if ia.interactive {
                if let Err(e) = fuzzy::run_projects(&args, &ia, &filter) {
                    fail_scanned(e, &filter);
                }
            } else {
                let resolved = match ProjectsResolvedArgs::from_args(args) {
                    Ok(r) => r,
                    Err(e) => {
                        fail(e);
                    }
                };
                if let Err(e) = run_projects(resolved, &filter) {
                    fail_scanned(e, &filter);
                }
            }
        }
        Commands::Memory(args) => {
            if args.field_list {
                print_field_list(
                    cli::MemoryField::all()
                        .iter()
                        .map(|f| (f.name(), f.description(), f.example())),
                    args.json,
                );
                return;
            }
            if ia.interactive {
                if let Err(e) = fuzzy::run_memory(&args, &ia, &filter) {
                    fail_scanned(e, &filter);
                }
            } else {
                let resolved = match cli::MemoryResolvedArgs::from_args(args) {
                    Ok(r) => r,
                    Err(e) => {
                        fail(e);
                    }
                };
                if let Err(e) = memory::run(resolved, &filter) {
                    fail_scanned(e, &filter);
                }
            }
        }
        Commands::Agents(args) => {
            if let Err(e) = inventory::run(&filter, args.output_format()) {
                fail_scanned(e, &filter);
            }
        }
    }
}

fn print_field_list<'a>(fields: impl Iterator<Item = (&'a str, &'a str, &'a str)>, json: bool) {
    if json {
        let arr: Vec<_> = fields
            .map(|(name, desc, example)| {
                serde_json::json!({
                    "name": name,
                    "description": desc,
                    "example": example,
                })
            })
            .collect();
        println!("{}", serde_json::to_string(&arr).unwrap());
    } else {
        let is_tty = color::use_color();
        for (name, desc, example) in fields {
            if is_tty {
                println!(
                    "{}{:<20}{} {}{:<48}{} eg: {}",
                    BOLD, name, RESET, DIM, desc, RESET, example
                );
            } else {
                println!("{:<20} {:<48} eg: {}", name, desc, example);
            }
        }
    }
}

fn run_list(args: Args, filter: &cli::FilterArgs) -> Result<(), String> {
    let params = pipeline::PipelineParams {
        resolve_fields: args.fields.clone(),
        resolve_opts: resolver::ResolveOpts::new(
            &args.query,
            args.transcript_limit,
            args.title_limit,
        )
        .with_search_mode(args.search_mode.clone()),
        filters: args.filters.clone(),
        title_re: args.title_re.clone(),
        all_words: args.all_words,
        since: args.since,
        until: args.until,
        query: args.query.clone(),
        search_mode: args.search_mode.clone(),
        sort_field: args.sort_field,
        sort_order: args.sort_order.clone(),
        collect_limit: args.scan,
        canonical_first: false,
        running: args.running,
        require_resume_cmd: false,
    };
    let result = pipeline::run_pipeline(&params)?;
    let mut sessions = result.sessions;

    let mut remote_fields = args.fields.clone();
    if !remote_fields.contains(&args.sort_field) {
        remote_fields.push(args.sort_field);
    }
    remote::merge_into_sessions(
        &mut sessions,
        filter,
        &remote_fields,
        args.sort_field,
        args.sort_order.clone(),
    )?;

    // `--limit` caps the rows handed to the caller, after filtering and
    // merging: rejected files never consume the budget, so a small
    // `--limit` still finds enough rows as long as `--scan` allows the
    // files to be read.
    if args.row_limit > 0 && sessions.len() > args.row_limit {
        sessions.truncate(args.row_limit);
    }

    if sessions.is_empty() {
        // An empty listing is a successful result, exactly like `search`:
        // stdout carries no rows (and no error envelope), while the hint that
        // names the filters — and what is worth loosening — goes to stderr.
        eprintln!("{}", no_sessions_hint(filter));
        return Ok(());
    }
    output::output_sessions(&sessions, &args.fields, &args.output_format, &args.query);
    Ok(())
}

/// The stderr hint for a `list` whose filters matched nothing: the filters
/// that were applied, then the ones worth loosening. A date window and a scan
/// cap both hide sessions for very different reasons, so both are named.
fn no_sessions_hint(filter: &cli::FilterArgs) -> String {
    let mut applied: Vec<String> = Vec::new();
    if !filter.all && !filter.all_remote {
        match filter.dir.as_deref() {
            Some(dir) => applied.push(format!("--dir {dir}")),
            None => applied.push("--dir <cwd>".to_string()),
        }
    }
    if let Some(agent) = &filter.agent {
        applied.push(format!("--agent {agent}"));
    }
    if let Some(project) = &filter.project {
        applied.push(format!("--project {project}"));
    }
    if let Some(query) = &filter.query {
        applied.push(format!("-q {query}"));
    }
    if let Some(since) = &filter.since {
        applied.push(format!("--since {since}"));
    }
    if let Some(until) = &filter.until {
        applied.push(format!("--until {until}"));
    }
    if filter.running {
        applied.push("--running".to_string());
    }
    if filter.no_archived {
        applied.push("--no-archived".to_string());
    }
    if filter.scan > 0 {
        applied.push(format!("--scan {}", filter.scan));
    }

    let mut tips: Vec<&str> = Vec::new();
    if filter.since.is_some() || filter.until.is_some() {
        tips.push("a wider window (--since 30d)");
    }
    if filter.agent.is_some() {
        tips.push("dropping --agent");
    }
    if filter.project.is_some() {
        tips.push("dropping --project");
    }
    if filter.query.is_some() {
        tips.push("dropping -q");
    }
    if !filter.all && !filter.all_remote {
        tips.push("adding -a");
    }
    if filter.no_archived {
        tips.push("including archived sessions");
    }
    if filter.scan > 0 {
        tips.push("raising --scan (-n)");
    }
    if tips.is_empty() {
        tips.push("loosening the filters");
    }
    let advice = match tips.as_slice() {
        [only] => (*only).to_string(),
        [head @ .., last] => format!("{}, or {last}", head.join(", ")),
        [] => unreachable!("at least one tip is always pushed"),
    };
    format!("No sessions matched {}. Try {advice}.", applied.join(" "))
}

fn run_projects(args: ProjectsResolvedArgs, filter: &cli::FilterArgs) -> Result<(), String> {
    let mut records = match projects::build_project_records(&args, filter) {
        Ok(r) => r,
        Err(e) if !filter.remote.is_empty() && is_empty_result_error(&e) => {
            if color::is_debug() {
                eprintln!("[debug] local projects: {}", e);
            }
            Vec::new()
        }
        Err(e) => return Err(e),
    };

    // Merge remote projects if --remote is specified
    if !filter.remote.is_empty() {
        let remotes = remote::resolve_remotes(&filter.remote)?;
        let mut remote_fields = args.fields.clone();
        if !remote_fields.contains(&args.sort_field) {
            remote_fields.push(args.sort_field);
        }
        let remote_records = remote::fetch_remote_projects(&remotes, &remote_fields, filter);
        records.extend(remote_records);

        // Re-sort after merging
        let sf = args.sort_field;
        let numeric = sf.is_numeric();
        match args.sort_order {
            cli::SortOrder::Desc => records
                .sort_by(|a, b| output::compare_field_values(b.get(&sf), a.get(&sf), numeric)),
            cli::SortOrder::Asc => records
                .sort_by(|a, b| output::compare_field_values(a.get(&sf), b.get(&sf), numeric)),
        }
    }

    if records.is_empty() {
        return Err("No projects found.".to_string());
    }

    output::output_projects(&records, &args.fields, &args.output_format);
    Ok(())
}

/// Check if an error message indicates an empty result (no data found)
/// vs a real error (invalid input, parse failure, etc.).
fn is_empty_result_error(msg: &str) -> bool {
    msg.starts_with("No ") && msg.ends_with(" found.")
}

fn dispatch_list(list_args: cli::ListArgs, ia: &cli::InteractiveArgs, filter: &cli::FilterArgs) {
    if list_args.field_list {
        print_field_list(
            Field::all()
                .iter()
                .map(|f| (f.name(), f.description(), f.example())),
            list_args.json,
        );
        return;
    }
    if ia.interactive {
        if let Err(e) = fuzzy::run_list(&list_args, ia, filter) {
            fail_scanned(e, filter);
        }
    } else {
        let args = match Args::from_list_args(list_args, filter) {
            Ok(a) => a,
            Err(e) => {
                fail(e);
            }
        };
        if let Err(e) = run_list(args, filter) {
            fail_scanned(e, filter);
        }
    }
}
