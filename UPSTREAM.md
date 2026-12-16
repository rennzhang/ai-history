# Origin and command reference

AI History is an independent fork of [nihen/ah](https://github.com/nihen/ah) v0.6.0, based on commit `dd4cdde`. The original [MIT license](LICENSE) is preserved. The package, binary and configuration names changed to `ai-history`, `AI_HISTORY_*` and `~/.ai-historyrc`.

This fork adds OMP support, reconstruction of segmented Codex Desktop conversations, turn windows, transcript budgets and machine-readable diagnostics. The upstream commands `log`, `show`, `project` and `agent` correspond to `list`, `get`, `projects` and `agents` here.

## CLI reference

### `ai-history search --help`

```
Show matching passages from conversations and tool input/output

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
On TTY: one block per session — "<agent>  <project>  <modified_at>  <title>", then
"  <short-id> · <kind> · <snippet>" and a "└ 展开：" line naming the get command
that opens it; auto-pager. Piped: plain TSV, one line per occurrence.
--verbose adds the log path and the fragment/byte positions to TTY blocks, where
"text #N" counts nonempty search fragments, not transcript messages. --verbose
and --color never change JSON or TSV output.
TSV columns: path, agent, project, id, text_index, match_start, match_end, snippet, kind, position, context.
JSON keeps those keys and adds "context": the session header line above the block.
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
  --since / --until <SPEC>  Time range ("2026-03-20", "3d", "1w", "2m")
  --running               Show only currently running sessions
  --no-archived           Hide sessions the agent has archived (Codex)
  --subagents             Include subagent sessions
  --remote <NAME>         Include sessions from remote host (see ~/.ai-historyrc)
  --no-color, --no-pager, --debug    Output and diagnostic switches

Run `ai-history --help` for all global options, output formats and exit codes.
```

### `ai-history get --help`

```
Read one session transcript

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
  --json                  Output normalized JSON Lines ({"role":"user","text":"..."})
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
  --since / --until <SPEC>  Time range ("2026-03-20", "3d", "1w", "2m")
  --running               Show only currently running sessions
  --no-archived           Hide sessions the agent has archived (Codex)
  --subagents             Include subagent sessions
  --remote <NAME>         Include sessions from remote host (see ~/.ai-historyrc)
  --no-color, --no-pager, --debug    Output and diagnostic switches

Run `ai-history --help` for all global options, output formats and exit codes.
```
