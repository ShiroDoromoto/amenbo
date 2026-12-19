#!/usr/bin/env bash
# collect-version-evidence.sh — a script step: gather what the size of a release's version bump is judged
# from, and settle it where no judgement is needed.
#
# It compares the worktree's HEAD with the version the latest release serves. A store format that changed
# is a major bump whatever else did, so that is settled here. Otherwise it writes the diffs of SURFACES,
# the files whose removals and renames break somebody, and the subjects of the commits since, to a file
# beside output.json, for the next step to judge.
#
# The step names its ways out and ports in Japanese, so the names below are the ones written in the code:
#
#   the store format changed   hands on the size of the bump, MAJOR
#   done                       hands on the evidence file
#
# Input, from AMENBO_INPUT's `ins`: the worktree's folder (required).
#
# The way out is decided by output.json, never by this script's exit code. Anything it cannot read — no
# worktree, no latest release, a file of SURFACES that is no longer there — ends it by its error way out,
# with the reason as its report.
#
# Amenbo starts a script step in no particular folder, so it moves to the checkout it sits in to read its
# helpers, then works in the worktree.
set -euo pipefail

MIGRATIONS=crates/amenbo-core/src/store_engine/migrate.rs
SURFACES=(
    crates/amenbo-core/src/agent.rs
    crates/amenbo-cli/src/cli.rs
    crates/amenbo-core/src/config.rs
)
EVIDENCE_FILE="版の材料.md"

cd "$(dirname "$0")/../.."
# shellcheck source=scripts/automation/step-lib.sh
. scripts/automation/step-lib.sh

worktree=$(input_worktree)
cd "$worktree"
resolve_repo
released=$(released_version)
from="v$released"
git fetch -q origin "refs/tags/$from:refs/tags/$from" || die "タグ $from を fetch できませんでした"

# The store format a commit writes: the version its newest migration step goes to.
store_format() {
    local to
    to=$(git show "$1:$MIGRATIONS" | sed -nE 's/^        to: ([0-9]+),$/\1/p' | sort -n | tail -n 1)
    [ -n "$to" ] || die "$1 の $MIGRATIONS からストアの形式を読めませんでした"
    echo "$to"
}

before=$(store_format "$from")
after=$(store_format HEAD)
if [ "$before" != "$after" ]; then
    leave "ストアの形式が変わった" '{"上げ幅": "MAJOR"}' "$from からストアの形式が $before → $after に変わったので、MAJOR です"
fi

for path in "${SURFACES[@]}"; do
    git cat-file -e "HEAD:$path" 2>/dev/null || die "$path がありません。collect-version-evidence.sh の SURFACES を直してください"
done

{
    echo "# $from..$(git rev-parse --short HEAD)"
    echo
    echo "## Commits"
    echo
    git log --no-merges --format='- %s' "$from..HEAD"
    for path in "${SURFACES[@]}"; do
        echo
        echo "## $path"
        echo
        git diff "$from..HEAD" -- "$path" | sed 's/^/    /' | grep . || echo "(no change)"
    done
} > "$out_dir/$EVIDENCE_FILE"

leave 完了 "$(jq -n --arg f "$EVIDENCE_FILE" '{"材料": $f}')" "ストアの形式は $after のままです。$from からの差分を材料に書き出しました"
