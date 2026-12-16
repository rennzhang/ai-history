use const_format::concatcp;

pub(super) const TOP_HELP_TEXT: &str = r#"Search, inspect, and resume coding-agent sessions from one CLI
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

pub(super) const DOCTOR_HELP_TEXT: &str = r#"Check session roots, counts and dependencies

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

pub(super) const SMOKE_HELP_TEXT: &str = r#"Run a real list-sessions + read-one-session round trip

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

pub(super) const MATCH_SEARCH_HELP_TEXT: &str = concatcp!(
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

pub(super) const LIST_HELP_TEXT: &str = concatcp!(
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

pub(super) const GET_HELP_TEXT: &str = concatcp!(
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

pub(super) const RESUME_HELP_TEXT: &str = concatcp!(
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

pub(super) const PROJECTS_HELP_TEXT: &str = concatcp!(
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

pub(super) const AGENTS_HELP_TEXT: &str = concatcp!(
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

pub(super) const MEMORY_HELP_TEXT: &str = concatcp!(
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

pub(super) const COMPLETION_HELP_TEXT: &str = r#"Generate shell completion script

Usage:
  ai-history completion <SHELL>

Supported shells:
  bash, zsh, fish, elvish, powershell

Setup:
  zsh:  mkdir -p ~/.zfunc && ai-history completion zsh > ~/.zfunc/_ai-history
        # Add to .zshrc: fpath=(~/.zfunc $fpath); autoload -Uz compinit && compinit
  bash: ai-history completion bash > ~/.local/share/bash-completion/completions/ai-history
  fish: ai-history completion fish > ~/.config/fish/completions/ai-history.fish"#;

pub(super) const MAN_HELP_TEXT: &str = r#"Generate man page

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
