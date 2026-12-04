#!/usr/bin/env bash
# check-tauri-versions.sh — keep the npm half of Tauri and the Rust half on the same major.minor.
#
# `tauri build` compares the two before it builds anything, and refuses when they have parted:
#
#   Found version mismatched Tauri packages. Make sure the NPM package and Rust crate versions are
#   on the same major/minor releases
#
# Nothing before a release tag runs `tauri build`, so a drift lands on main green and is first seen
# when every platform of the release goes red at once. It happened: the bot's `@tauri-apps/*` group
# took `@tauri-apps/api` to 2.13 while the crate stayed on 2.12, the PR merged itself, and the tag
# after it failed on all five legs. The npm and cargo halves are separate Dependabot entries, so the
# bot will open that PR again; this is what makes it red instead of merged.
#
# The pairs are the ones `tauri build` compares: `@tauri-apps/api` against the `tauri` crate, and
# every `@tauri-apps/plugin-<name>` the app depends on against `tauri-plugin-<name>`. Versions are
# read from the two lockfiles, because what is installed is what the build sees; a range in
# package.json or Cargo.toml says nothing about which version it resolved to.
#
# Usage: guards/check-tauri-versions.sh   (no args; reads app/package-lock.json and app/src-tauri/Cargo.lock)
# Exit codes: 0 = every pair is on one major.minor, 1 = one is not.
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
npm_lock=$root/app/package-lock.json
cargo_lock=$root/app/src-tauri/Cargo.lock

rc=0
fail() { echo "✗ tauri versions: $*" >&2; rc=1; }

for f in "$npm_lock" "$cargo_lock"; do
  [ -f "$f" ] || { fail "$f is missing — did the GUI project move?"; exit 1; }
done

# major.minor of a full version.
mm() { echo "$1" | cut -d. -f1-2; }

# The version of one crate in Cargo.lock, one line per copy in the graph.
crate_versions() {
  awk -v want="$1" '
    $0 == "name = \"" want "\"" { hit = 1; next }
    hit && /^version = / { gsub(/"/, "", $3); print $3; hit = 0 }
  ' "$cargo_lock"
}

# The npm packages to compare: the api, and every plugin the app installs directly.
packages=$(jq -r '
  .packages
  | to_entries[]
  | select(.key | test("^node_modules/@tauri-apps/(api|plugin-[^/]+)$"))
  | "\(.key | sub("^node_modules/"; ""))\t\(.value.version)"
' "$npm_lock")

[ -n "$packages" ] || fail "$npm_lock has no @tauri-apps/api — did the front end stop using Tauri?"

checked=0
while IFS=$'\t' read -r pkg npm_version; do
  [ -n "$pkg" ] || continue
  case "$pkg" in
    @tauri-apps/api) crate=tauri ;;
    @tauri-apps/plugin-*) crate=tauri-plugin-${pkg#@tauri-apps/plugin-} ;;
  esac
  crate_list=$(crate_versions "$crate")
  if [ -z "$crate_list" ]; then
    fail "$pkg $npm_version is installed, but $crate is not in $cargo_lock.
    An npm plugin without its crate calls commands the app does not register."
    continue
  fi
  while read -r crate_version; do
    if [ "$(mm "$npm_version")" != "$(mm "$crate_version")" ]; then
      fail "$pkg is $npm_version but $crate is $crate_version.
    tauri build refuses the pair. Move whichever side is behind so both are on one major.minor."
    fi
  done <<<"$crate_list"
  checked=$((checked + 1))
done <<<"$packages"

if [ "$rc" -eq 0 ]; then
  echo "✓ tauri versions: $checked npm package(s) on the same major.minor as their crates"
fi
exit "$rc"
