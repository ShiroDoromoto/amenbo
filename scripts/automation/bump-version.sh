#!/usr/bin/env bash
# bump-version.sh — a script step: raise the version in the task's worktree by the size it is handed, and
# commit it. It does not push.
#
# The new version is counted from the one the latest release serves. When the worktree already carries a
# version at least that high, left by a release tried before, that one is kept. The version is written to
# the three files that carry it, and the three lock files are re-resolved.
#
# The step names its ways out and ports in Japanese, so the names below are the ones written in the code:
#
#   done            the version is committed on the branch. Hands on the version
#   already raised  origin/main carries the version, so there is nothing to commit. Hands on the version
#
# Inputs, from AMENBO_INPUT's `ins`: the worktree's folder, and the size of the bump, MAJOR, MINOR or
# PATCH (both required).
#
# The way out is decided by output.json, never by this script's exit code. Anything it cannot read or do
# — another size, changes not committed, files that carry different versions, a change outside the six
# files — ends it by its error way out, with the reason as its report.
#
# Amenbo starts a script step in no particular folder, so it moves to the checkout it sits in to read its
# helpers, then works in the worktree.
set -euo pipefail

CARRIERS=(Cargo.toml app/src-tauri/Cargo.toml app/src-tauri/tauri.conf.json)
LOCKS=(Cargo.lock app/src-tauri/Cargo.lock verification/Cargo.lock)

cd "$(dirname "$0")/../.."
# shellcheck source=scripts/automation/step-lib.sh
. scripts/automation/step-lib.sh

worktree=$(input_worktree)
size=$(input 上げ幅)
cd "$worktree"
[ -z "$(git status --porcelain)" ] || die "worktree にコミットしていない変更があります：$worktree"
resolve_repo
released=$(released_version)

IFS=. read -r major minor patch <<< "$released"
case "$size" in
    MAJOR) target="$((major + 1)).0.0" ;;
    MINOR) target="$major.$((minor + 1)).0" ;;
    PATCH) target="$major.$minor.$((patch + 1))" ;;
    *) die "上げ幅が MAJOR・MINOR・PATCH のどれでもありません：\"$size\"" ;;
esac

# The version a file carries: its first `version = "…"` line, or `"version": "…"` in JSON.
carried() { sed -nE 's/^ *"?version"? *[=:] *"([0-9]+\.[0-9]+\.[0-9]+)",?$/\1/p' "$1" | head -n 1; }

current=$(carried "${CARRIERS[0]}")
[ -n "$current" ] || die "${CARRIERS[0]} からバージョンを読めませんでした"
for file in "${CARRIERS[@]}"; do
    [ "$(carried "$file")" = "$current" ] || die "$file のバージョンが ${CARRIERS[0]} の $current と違います：\"$(carried "$file")\""
done

if [ "$(printf '%s\n' "$current" "$target" | sort -V | tail -n 1)" = "$current" ]; then
    outs=$(jq -n --arg v "$current" '{"版": $v}')
    git fetch -q origin main || die "origin を fetch できませんでした"
    if git merge-base --is-ancestor HEAD origin/main; then
        leave 既に上がっている "$outs" "main は既に $current です（配布済みは ${released}、上げ幅は ${size}）"
    fi
    leave 完了 "$outs" "このブランチは既に $current に上がっています（配布済みは ${released}、上げ幅は ${size}）"
fi

for file in "${CARRIERS[@]}"; do
    FROM="$current" TO="$target" perl -0pi -e 's/^( *"?version"? *[=:] *")\Q$ENV{FROM}\E"/$1$ENV{TO}"/m' "$file"
    [ "$(carried "$file")" = "$target" ] || die "$file に $target を書けませんでした"
done
cargo metadata --format-version 1 > /dev/null || die "Cargo.lock を揃えられませんでした"
make lock >&2 || die "make lock が失敗しました"

expected=$(printf '%s\n' "${CARRIERS[@]}" "${LOCKS[@]}" | sort)
stray=$(comm -13 <(echo "$expected") <(git status --porcelain | cut -c4- | sort))
[ -z "$stray" ] || die "バージョンと関係のないファイルが変わりました：${stray//$'\n'/、}"

git commit -qam "chore: bump version to $target" >&2 || die "コミットできませんでした"
leave 完了 "$(jq -n --arg v "$target" '{"版": $v}')" "版を $current から $target に上げてコミットしました（配布済みは ${released}、上げ幅は ${size}）"
