#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
source scripts/platform.sh
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
export HOME="$work/home"
mkdir -p "$HOME/.local/bin"
ln -s /absent/legacy "$HOME/.local/bin/ai-history"
if bash scripts/install.sh --from-dir dist 2>/dev/null; then exit 1; fi
[[ "$(readlink "$HOME/.local/bin/ai-history")" == /absent/legacy ]]
bash scripts/install.sh --from-dir dist --replace-link /absent/legacy
bash scripts/install.sh --from-dir dist
export PATH="$HOME/.local/bin:$PATH"
[[ "$(command -v ai-history)" == "$HOME/.local/bin/ai-history" ]]
active="$(readlink "$HOME/.ai-history/bin/ai-history")"
cmp "dist/$active" "$HOME/.ai-history/bin/$active"
mkdir "$work/bad"
cp dist/SHA256SUMS "$work/bad/"
printf 'bad content\n' > "$work/bad/$active"
if bash scripts/install.sh --from-dir "$work/bad" 2>/dev/null; then exit 1; fi
[[ "$(readlink "$HOME/.ai-history/bin/ai-history")" == "$active" ]]
ai-history --version
export CODEX_HOME="$HOME/.codex"
sessions="$CODEX_HOME/sessions/2026/10/09"
mkdir -p "$sessions"
cp tests/fixtures/codex_session.jsonl "$sessions/rollout-2026-10-09T09-00-00-codex-sess-001.jsonl"
ai-history get "$sessions/rollout-2026-10-09T09-00-00-codex-sess-001.jsonl" --turns 2 --json > "$work/result"
grep -q '"role"' "$work/result"
echo "Installer checks passed"
