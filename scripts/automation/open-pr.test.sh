#!/usr/bin/env bash
# open-pr.test.sh — exercise open-pr.sh, the step that opens a task branch's pull request, without
# reaching GitHub.
#
# Each case builds a worktree of its own on a task branch, with a bare repository beside it as origin,
# so `git` is the real one and nothing leaves the machine. open-pr.sh and step-lib.sh are copied into a
# checkout of their own, and a stand-in `gh` comes first on PATH. It answers from files in $STUB and
# writes every call it gets to $STUB/calls, which is what a case reads to tell a pull request that was
# opened from one that was taken as it was.
#
# Usage: scripts/automation/open-pr.test.sh
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# The checkouts are made with no user or system git config, so a signing or hook setting there
# changes nothing here.
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
export GIT_AUTHOR_NAME=Alice GIT_AUTHOR_EMAIL=alice@example.com
export GIT_COMMITTER_NAME=Alice GIT_COMMITTER_EMAIL=alice@example.com

branch=task/1

mkdir "$work/bin"
# gh: the branch's pull request from $STUB/pr.json (none when it is missing), and the number of the one
# `gh pr create` opens from $STUB/next-pr.
cat > "$work/bin/gh" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
echo "gh $*" >> "$STUB/calls"
case "$1 $2" in
    "pr view")
        [ -f "$STUB/pr.json" ] || { echo "no pull requests found" >&2; exit 1; }
        cat "$STUB/pr.json"
        ;;
    "pr create") echo "https://github.com/example/repo/pull/$(cat "$STUB/next-pr")" ;;
    "pr merge") ;;
    *) echo "gh stand-in: no answer for: $*" >&2; exit 1 ;;
esac
EOF
chmod +x "$work/bin/gh"

failed=0
fail() { echo "FAIL $name: $*"; sed 's/^/     | /' "$STUB/calls" "$STUB/err" "$STUB/output.json" 2>/dev/null; failed=1; }

# new_case <name> — a fresh worktree on $branch, one commit ahead of main, with main pushed to a fresh
# bare origin and the branch not pushed yet.
new_case() {
    name="$1"
    STUB=$(mktemp -d "$work/case.XXXXXX")
    export STUB
    mkdir -p "$STUB/tools/scripts/automation"
    cp "$here/open-pr.sh" "$here/step-lib.sh" "$STUB/tools/scripts/automation/"
    git init -q --bare -b main "$STUB/origin.git"
    git init -q -b main "$STUB/repo"
    git -C "$STUB/repo" commit -q --allow-empty -m first
    git -C "$STUB/repo" remote add origin "$STUB/origin.git"
    git -C "$STUB/repo" push -q -u origin main
    git -C "$STUB/repo" switch -q -c "$branch"
    git -C "$STUB/repo" commit -q --allow-empty -m "the task's change"
    echo 8 > "$STUB/next-pr"
    jq -n --arg w "$STUB/repo" '{version: 1, ins: {worktree: $w}}' > "$STUB/input.json"
    : > "$STUB/calls"
}

# pr <number> <state> — the pull request `gh pr view` answers for the branch.
pr() {
    jq -n --arg n "$1" --arg s "$2" \
        '{number: ($n | tonumber), state: $s, url: "https://github.com/example/repo/pull/\($n)"}' > "$STUB/pr.json"
}

# merged_and_deleted — the branch is pushed, its pull request is merged into main, and origin deletes
# the branch, as GitHub does after a merge. The worktree's remote-tracking ref of the branch is left
# where it was, as nothing here fetched since.
merged_and_deleted() {
    git -C "$STUB/repo" push -q -u origin "$branch"
    git -C "$STUB/repo" push -q origin "$branch:main"
    git -C "$STUB/origin.git" branch -q -D "$branch"
    pr 7 MERGED
}

# step — run open-pr.sh as Amenbo runs a script step.
step() {
    set +e
    PATH="$work/bin:$PATH" AMENBO_INPUT="$STUB/input.json" AMENBO_OUTPUT="$STUB/output.json" \
        "$STUB/tools/scripts/automation/open-pr.sh" > /dev/null 2> "$STUB/err"
    set -e
}

# expect <way out> [<PR handed on>] — the way out output.json names, and the `PR` in its outs.
expect() {
    local way pr
    way=$(jq -r .exit "$STUB/output.json")
    [ "$way" = "$1" ] || { fail "left through \"$way\" (want \"$1\")"; return; }
    if [ -n "${2:-}" ]; then
        pr=$(jq -r '.outs.PR // empty' "$STUB/output.json")
        [ "$pr" = "$2" ] || { fail "handed on PR \"$pr\" (want \"$2\")"; return; }
    fi
    echo "ok   $name"
}

called() { grep -qF -- "$1" "$STUB/calls"; }
head_of() { git -C "$STUB/repo" rev-parse HEAD; }
on_origin() { git -C "$STUB/origin.git" rev-parse --verify -q "refs/heads/$branch" || true; }

new_case "no pull request yet: pushed, opened and set to auto-merge"
step
[ "$(on_origin)" = "$(head_of)" ] || fail "origin's $branch is not the worktree's head"
called "gh pr create --fill --base main --head $branch" || fail "no pull request was opened"
called "gh pr merge 8 --merge --auto" || fail "auto-merge was not turned on"
expect 完了 8

new_case "the earlier pull request merged and its branch deleted, with new commits: a new one opened"
merged_and_deleted
git -C "$STUB/repo" rev-parse -q --verify "refs/remotes/origin/$branch" > /dev/null ||
    fail "the case did not leave the remote-tracking ref behind"
git -C "$STUB/repo" commit -q --allow-empty -m "the task's next change"
step
grep -qF "stale info" "$STUB/err" && fail "the push was turned down as stale info"
[ "$(on_origin)" = "$(head_of)" ] || fail "origin's $branch is not the worktree's head"
called "gh pr create --fill --base main --head $branch" || fail "no pull request was opened"
called "gh pr merge 8 --merge --auto" || fail "auto-merge was not turned on"
expect 完了 8

new_case "the earlier pull request merged, nothing new: nothing pushed or opened"
merged_and_deleted
step
[ -z "$(on_origin)" ] || fail "$branch was pushed again"
! called "gh pr create" || fail "a pull request was opened"
expect 完了 7

new_case "a pull request open, its commit amended: the branch pushed over it"
git -C "$STUB/repo" push -q -u origin "$branch"
pr 5 OPEN
git -C "$STUB/repo" commit -q --amend --allow-empty -m "the task's change, amended"
step
[ "$(on_origin)" = "$(head_of)" ] || fail "origin's $branch is not the worktree's head"
! called "gh pr create" || fail "a pull request was opened"
! called "gh pr merge" || fail "auto-merge was touched"
expect 完了 5

exit "$failed"
