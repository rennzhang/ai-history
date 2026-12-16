# AI History

Find a decision in a past coding session, read the turns around it, and pick up where you left off. AI History searches your local session files directly.

AI History is an independently maintained fork of [Agent History (`ah`) v0.6.0](https://github.com/nihen/ah/tree/v0.6.0). Thanks to [Masahiro Chiba (@nihen)](https://github.com/nihen) and the `ah` contributors for making it possible to search, read and resume sessions across coding agents from a single CLI.

This fork focuses on long conversations. You can skim an outline of the questions and answers, then open just the few turns that explain a decision. It also reads linked Codex Desktop session files together and adds support for OMP.

```sh
ai-history list --since 2w --limit 10
ai-history search "retry budget" --max-matches 5
ai-history get SESSION_ID --outline --turns 10
ai-history get SESSION_ID --turn 3 --md
```

Run these commands in your project. Replace `SESSION_ID` with an ID from the list. Use `-a` on list or search to include other projects. For a search result, copy its position into `ai-history get SESSION_ID --at POSITION -C 3`.

## Install

Prebuilt binaries are available for macOS and Linux on arm64 and x86-64. You need Git, Bash and curl. No Rust toolchain or agent framework is required.

```sh
git clone --depth 1 --branch v0.7.0 https://github.com/rennzhang/ai-history.git
cd ai-history
bash scripts/install.sh --version v0.7.0
export PATH="$HOME/.local/bin:$PATH"
ai-history --version
ai-history doctor --format json
```

For upgrades, run `bash scripts/install.sh --version vX.Y.Z` from that checkout with a tag from [Releases](https://github.com/rennzhang/ai-history/releases). The installer checks the SHA-256 digest before running the downloaded file. It keeps versioned executables in `~/.ai-history/bin` and links `~/.local/bin/ai-history` to the active version. Install a previous tag to roll back. Existing session files and `~/.ai-historyrc` stay in place.

### Build from source

From a source checkout with a native Rust toolchain, a C compiler and Bash, run these commands at the repository root.

```sh
bash scripts/release.sh
bash scripts/install.sh --from-dir dist
export PATH="$HOME/.local/bin:$PATH"
ai-history --version
ai-history doctor --format json
```

To build from source, use Rust 1.89 or later and run `cargo build --release --locked`. Keep development builds separate if you already installed a release of the same version. The installer rejects a different executable under an existing version.

## How to read a long session

- Start with `get SESSION_ID --outline`. Each line includes a turn number and previews of the question and answer. A turn begins with a user message. Codex can record a delegated task as user input, so turn counts include those tasks.
- Read a range with `get SESSION_ID --from-turn 4 --to-turn 6 --md`. Add `--full` only when you need the complete text of the selected turns.
- For scripts, use `--json`. List, search and transcript results are JSON Lines. A record with `type: "diagnostic"` describes omitted output and how to retrieve it. A single message can exceed `--budget`. Check `budget_exceeded` before forwarding results.
- If a session ID or prefix matches several sessions, narrow it with `--agent` or use the full session path. Search results include the path and a position for `get --at`.
- Search covers user and assistant messages by default. Use `--kind tool-input,tool-output` only when needed. Tool records may contain credentials or private content.

## Agents and privacy

Run `ai-history agents` to see the providers detected locally. Parsers include Claude Code, Codex, Gemini CLI, Cursor, GitHub Copilot CLI, Antigravity CLI, Grok CLI, OpenCode and OMP. Available metadata varies by provider. Codex Desktop histories may span several files. AI History reads plain and Zstandard-compressed rollouts (`.jsonl.zst`) together, including archived segments. Missing segments can limit what is recoverable. When a Codex session contains only metadata or host instructions, use `get SESSION_ID --raw` to inspect its source records.

Search reads session files directly by default. The optional `search --index` mode stores conversation text in a local SQLite cache at `~/.ai-history/fts.db`. Compressed and multi-file Codex sessions are scanned directly even with `--index`, keeping decoded text out of the cache. Treat that file as private. The installer leaves this cache untouched.

Use `search -a` to find conversations across projects. The separate `memory` command reads up to 8 MiB per instruction or memory file. Project links can reach files outside the repository only when the agent's global sources already list them. Project OpenCode configurations can use relative globs within the project. Global OpenCode configurations can also specify external globs.

Inspect a resume command with `ai-history resume SESSION_ID --print`. Running `resume` without that flag starts an agent. Remote sources require separate configuration. Review excerpts before sharing them. A local search does not make the returned content safe to publish.

The optional [AI History skill](skills/ai-history/SKILL.md) teaches an agent how to choose a window and verify a result. Copy the `skills/ai-history` folder into your agent’s skills directory. The skill uses the installed CLI.

## Development

```sh
cargo test --locked
bash scripts/release.sh
bash scripts/test-install.sh
```

Run `scripts/release.sh` on each target host to produce a native binary and its checksum. The script packages files locally. For a release, collect the platform binaries and corresponding checksum lines into one `SHA256SUMS` file. Supported packaging targets are macOS and Linux on arm64 and amd64. `smoke` is a stricter integration check requiring multi-turn Codex and OMP samples. Use `doctor` for a general installation check.

See the [upstream history and command reference](UPSTREAM.md) and the original [MIT license](LICENSE).
