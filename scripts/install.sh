#!/usr/bin/env bash
set -euo pipefail
source "$(dirname "$0")/platform.sh"

usage() {
  echo "Usage: scripts/install.sh (--from-dir DIR | --version vX.Y.Z) [--replace-link OLD_TARGET]  (-h, --help)"
}
fail() { echo "ai-history: $*" >&2; exit 1; }

case "${1:-}" in
  -h|--help) usage; exit 0 ;;
  --version|--from-dir) mode="$1"; value="${2:?missing source}" ; shift 2 ;;
  *) usage >&2; exit 2 ;;
esac
expected_link=""
if [[ "$#" == 2 && "$1" == --replace-link ]]; then
  expected_link="${2:?missing old symlink target}"
elif [[ "$#" != 0 ]]; then
  usage >&2; exit 2
fi

platform_id="$(platform)"
bin_dir="$HOME/.ai-history/bin"
current="$bin_dir/ai-history"
link="$HOME/.local/bin/ai-history"
if [[ -L "$link" ]]; then
  old="$(readlink "$link")"
  [[ "$old" == "$current" || "$old" == "$expected_link" ]] || fail "Unexpected PATH link. Check $link first."
elif [[ -e "$link" ]]; then
  fail "Refusing to overwrite $link"
fi
if [[ -L "$current" ]]; then
  [[ "$(readlink "$current")" == ai-history-v*-"$platform_id" ]] || fail "Unexpected runtime link"
elif [[ -e "$current" ]]; then
  fail "Refusing to overwrite $current"
fi
mkdir -p "$bin_dir" "$HOME/.local/bin"
stage="$(mktemp -d "$bin_dir/.install.XXXXXX")"
link_stage=""
cleanup() {
  rm -rf "$stage"
  if [[ -n "$link_stage" ]]; then rm -rf "$link_stage"; fi
}
trap cleanup EXIT

if [[ "$mode" == --version ]]; then
  [[ "$value" =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]] || fail "Use a tag like v0.6.0"
  asset="ai-history-$value-$platform_id"
  base="https://github.com/rennzhang/ai-history/releases/download/$value"
  curl --proto '=https' -fsSL "$base/SHA256SUMS" -o "$stage/SHA256SUMS"
  curl --proto '=https' -fsSL "$base/$asset" -o "$stage/binary"
else
  cp "$value/SHA256SUMS" "$stage/SHA256SUMS"
  asset="$(awk -v suffix="-$platform_id" '$2 ~ (suffix "$") {print $2}' "$stage/SHA256SUMS")"
  [[ "$asset" =~ ^ai-history-v[0-9]+\.[0-9]+\.[0-9]+-${platform_id}$ ]] || fail "Expected one native build"
  cp "$value/$asset" "$stage/binary"
fi
expected="$(awk -v file="$asset" '$2 == file {print $1}' "$stage/SHA256SUMS")"
[[ "$expected" =~ ^[a-f0-9]{64}$ && "$(checksum "$stage/binary")" == "$expected" ]] || fail "SHA256 mismatch"
version="${asset#ai-history-v}"
version="${version%-$platform_id}"
chmod 755 "$stage/binary"
[[ "$("$stage/binary" --version)" == "ai-history $version" ]] || fail "Version mismatch"
if [[ -e "$bin_dir/$asset" || -L "$bin_dir/$asset" ]]; then
  [[ -f "$bin_dir/$asset" && ! -L "$bin_dir/$asset" && -x "$bin_dir/$asset" && "$(checksum "$bin_dir/$asset")" == "$expected" ]] || fail "Version already installed with different contents"
else
  mv "$stage/binary" "$bin_dir/$asset"
fi
link_stage="$(mktemp -d "$HOME/.local/bin/.ai-history.XXXXXX")"
ln -s "$current" "$link_stage/ai-history"
ln -s "$asset" "$stage/ai-history"
mv -f "$stage/ai-history" "$current"
mv -f "$link_stage/ai-history" "$link"
"$link" --version
