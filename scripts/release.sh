#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
source scripts/platform.sh
if [[ "${1:-}" == -h || "${1:-}" == --help ]]; then
  echo "Usage: scripts/release.sh [vX.Y.Z]  (-h, --help)"
  exit 0
fi
[[ $# -le 1 ]] || exit 2
version="$(awk -F '"' '/^version = / {print $2;exit}' Cargo.toml)"
tag="v$version"
[[ "${1:-$tag}" == "$tag" ]] || { echo "Expected $tag" >&2; exit 2; }
cargo build --locked --release
binary="${CARGO_TARGET_DIR:-target}/release/ai-history"
[[ "$("$binary" --version)" == "ai-history $version" ]] || exit 1
asset="ai-history-$tag-$(platform)"
mkdir -p dist
install -m 755 "$binary" "dist/$asset"
cd dist
printf '%s  %s\n' "$(checksum "$asset")" "$asset" > SHA256SUMS
printf 'Built %s\n' "$asset"
