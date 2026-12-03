#!/usr/bin/env bash
# release-gates.test.sh — exercise run-full-ci.sh and push-tag.sh, the two gates a release passes
# before its tag's run, without reaching GitHub.
#
# Each case builds a checkout of its own, with a bare repository beside it as origin, so `git` is the
# real one and nothing leaves the machine. The two scripts and step-lib.sh are copied into it, beside a
# stand-in scripts/watch-ci.sh, and a stand-in `gh` comes first on PATH. Both answer from files in
# $STUB and write every call they get to $STUB/calls, which is what a case reads to tell a run that was
# dispatched or a tag that was pushed from one that was taken as it was.
#
# Usage: scripts/automation/release-gates.test.sh
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# The checkouts are made with no user or system git config, so a signing or hook setting there
# changes nothing here.
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
export GIT_AUTHOR_NAME=Alice GIT_AUTHOR_EMAIL=alice@example.com
export GIT_COMMITTER_NAME=Alice GIT_COMMITTER_EMAIL=alice@example.com

mkdir "$work/bin"
# gh: main's head from $STUB/head, the runs of ci-full-manual.yml from $STUB/runs.json, a release from
# $STUB/release (none when it is missing), and a run's verdict from $STUB/verdict.
cat > "$work/bin/gh" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
echo "gh $*" >> "$STUB/calls"
case "$1 $2" in
    "api repos/"*) cat "$STUB/head" ;;
    "run list") cat "$STUB/runs.json" ;;
    "workflow run") ;;
    "release view")
        [ -f "$STUB/release" ] || { echo "release not found" >&2; exit 1; }
        cat "$STUB/release"
        ;;
    "run view")
        case "$*" in
            *status,conclusion*) cat "$STUB/verdict" ;;
            *jobs*) echo "build (failure)" ;;
            *) echo "the failed log" ;;
        esac
        ;;
    *) echo "gh stand-in: no answer for: $*" >&2; exit 1 ;;
esac
EOF
# watch-ci.sh: `--print-id dispatch …` answers 900, `--print-id tag …` answers $STUB/tag-run, and
# `run <id>` ends with the exit code in $STUB/watch-<id> (0, green, when it is missing).
cat > "$work/watch-ci.sh" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
echo "watch-ci.sh $*" >> "$STUB/calls"
case "$1 $2" in
    "--print-id dispatch") echo 900 ;;
    "--print-id tag") cat "$STUB/tag-run" ;;
    "run "*) exit "$(cat "$STUB/watch-$2" 2>/dev/null || echo 0)" ;;
    *) echo "watch-ci.sh stand-in: no answer for: $*" >&2; exit 1 ;;
esac
EOF
chmod +x "$work/bin/gh" "$work/watch-ci.sh"

failed=0
fail() { echo "FAIL $name: $*"; sed 's/^/     | /' "$STUB/calls" "$STUB/err" "$STUB/output.json" 2>/dev/null; failed=1; }

# new_case <name> — a fresh checkout on main with one commit, pushed to a fresh bare origin.
new_case() {
    name="$1"
    STUB=$(mktemp -d "$work/case.XXXXXX")
    export STUB
    git init -q --bare -b main "$STUB/origin.git"
    git init -q -b main "$STUB/repo"
    mkdir -p "$STUB/repo/scripts/automation"
    cp "$here/run-full-ci.sh" "$here/push-tag.sh" "$here/step-lib.sh" "$STUB/repo/scripts/automation/"
    cp "$work/watch-ci.sh" "$STUB/repo/scripts/"
    git -C "$STUB/repo" commit -q --allow-empty -m first
    git -C "$STUB/repo" remote add origin "$STUB/origin.git"
    git -C "$STUB/repo" push -q -u origin main
    git -C "$STUB/repo" rev-parse HEAD > "$STUB/head"
    echo '[]' > "$STUB/runs.json"
    echo '{"version": 1, "ins": {"版": "1.2.3"}}' > "$STUB/input.json"
    : > "$STUB/calls"
}

# another_commit — main moves on by one commit, on origin too.
another_commit() {
    git -C "$STUB/repo" commit -q --allow-empty -m second
    git -C "$STUB/repo" push -q origin main
    git -C "$STUB/repo" rev-parse HEAD > "$STUB/head"
}

# step <script> — run one of the copied scripts as Amenbo runs a script step.
step() {
    set +e
    PATH="$work/bin:$PATH" AMENBO_CI_REPO=example/repo AMENBO_INPUT="$STUB/input.json" \
        AMENBO_OUTPUT="$STUB/output.json" "$STUB/repo/scripts/automation/$1" > /dev/null 2> "$STUB/err"
    set -e
}

# expect <way out> [<run handed on>] — the way out output.json names, and the `run` in its outs.
expect() {
    local way run
    way=$(jq -r .exit "$STUB/output.json")
    [ "$way" = "$1" ] || { fail "left through \"$way\" (want \"$1\")"; return; }
    if [ -n "${2:-}" ]; then
        run=$(jq -r '.outs.run // empty' "$STUB/output.json")
        [ "$run" = "$2" ] || { fail "handed on run \"$run\" (want \"$2\")"; return; }
    fi
    echo "ok   $name"
}

called() { grep -qF -- "$1" "$STUB/calls"; }
reported() { grep -qF -- "$1" < <(jq -r .report "$STUB/output.json"); }
tag_object() { git -C "$STUB/origin.git" rev-parse "refs/tags/v1.2.3"; }

# A full-CI run object for runs.json.
full_run() { printf '{"databaseId": %s, "status": "%s", "conclusion": "%s", "createdAt": "%s"}' "$@"; }

# --- run-full-ci.sh ---

new_case "full CI with no run on main's head: dispatched and waited for"
step run-full-ci.sh
called "gh workflow run ci-full-manual.yml" || fail "nothing was dispatched"
called "watch-ci.sh run 900" || fail "the dispatched run was not waited for"
called "--commit $(cat "$STUB/head")" || fail "the runs were not read for main's head"
expect 完了

new_case "full CI with only a red run on main's head: dispatched again"
echo "[$(full_run 400 completed failure 2026-01-01T00:00:00Z)]" > "$STUB/runs.json"
step run-full-ci.sh
called "gh workflow run ci-full-manual.yml" || fail "nothing was dispatched"
expect 完了

new_case "full CI with a green run on main's head: taken, nothing dispatched"
echo "[$(full_run 400 completed failure 2026-01-01T00:00:00Z), $(full_run 500 completed success 2026-01-02T00:00:00Z)]" > "$STUB/runs.json"
step run-full-ci.sh
! called "gh workflow run" || fail "a run was dispatched"
! called "watch-ci.sh" || fail "a run was watched"
reported "actions/runs/500" || fail "the report does not name run 500"
reported "使い回しました" || fail "the report does not say the run was taken as it was"
expect 完了

new_case "full CI with a run still going on main's head: waited for, nothing dispatched"
echo "[$(full_run 600 in_progress "" 2026-01-02T00:00:00Z)]" > "$STUB/runs.json"
step run-full-ci.sh
! called "gh workflow run" || fail "a run was dispatched"
called "watch-ci.sh run 600" || fail "run 600 was not waited for"
expect 完了

new_case "full CI whose waited-for run ends red: the error way out"
echo "[$(full_run 600 in_progress "" 2026-01-02T00:00:00Z)]" > "$STUB/runs.json"
echo 1 > "$STUB/watch-600"
echo "completed failure" > "$STUB/verdict"
step run-full-ci.sh
expect "*"

# --- push-tag.sh ---

new_case "no tag: tagged, pushed, and its run is green"
echo 700 > "$STUB/tag-run"
step push-tag.sh
git -C "$STUB/origin.git" rev-parse -q --verify "refs/tags/v1.2.3" > /dev/null || fail "the tag was not pushed"
! called "gh release view" || fail "a release was read for a tag that was not there"
expect 完了 700

new_case "no tag: tagged, pushed, and its run is red"
echo 700 > "$STUB/tag-run"
echo 1 > "$STUB/watch-700"
echo "completed failure" > "$STUB/verdict"
step push-tag.sh
git -C "$STUB/origin.git" rev-parse -q --verify "refs/tags/v1.2.3" > /dev/null || fail "the tag was not pushed"
expect "CI が赤" 700

# tag_head — v1.2.3 on main's head, on origin; the checkout gets it from the step's own fetch.
tag_head() {
    git -C "$STUB/repo" tag -a v1.2.3 -m "amenbo 1.2.3"
    git -C "$STUB/repo" push -q origin v1.2.3
    git -C "$STUB/repo" tag -d v1.2.3 > /dev/null
}

new_case "a tag on main's head with a prerelease: taken, and its run is green"
tag_head
before=$(tag_object)
echo true > "$STUB/release"
echo 710 > "$STUB/tag-run"
step push-tag.sh
[ "$(tag_object)" = "$before" ] || fail "the tag was made again"
called "watch-ci.sh --print-id tag v1.2.3" || fail "the tag's run was not read"
reported "使い回しました" || fail "the report does not say the tag was taken as it was"
expect 完了 710

new_case "a tag on main's head with a prerelease: taken, and its run is red"
tag_head
before=$(tag_object)
echo true > "$STUB/release"
echo 710 > "$STUB/tag-run"
echo 1 > "$STUB/watch-710"
echo "completed failure" > "$STUB/verdict"
step push-tag.sh
[ "$(tag_object)" = "$before" ] || fail "the tag was made again"
expect "CI が赤" 710

new_case "a tag on main's head with no release yet: taken"
tag_head
before=$(tag_object)
echo 720 > "$STUB/tag-run"
step push-tag.sh
[ "$(tag_object)" = "$before" ] || fail "the tag was made again"
expect 完了 720

new_case "a tag on another commit: stops as before"
tag_head
tagged=$(cat "$STUB/head")
another_commit
echo true > "$STUB/release"
step push-tag.sh
! called "watch-ci.sh" || fail "a run was watched"
reported "タグ v1.2.3 は既にあります" || fail "the report does not say the tag is there"
reported "$tagged" || fail "the report does not name the tag's commit"
expect "*"

new_case "a tag on main's head whose release is promoted: stops as before"
tag_head
echo false > "$STUB/release"
step push-tag.sh
! called "watch-ci.sh" || fail "a run was watched"
reported "タグ v1.2.3 は既にあります" || fail "the report does not say the tag is there"
reported "isPrerelease=false" || fail "the report does not name the release's state"
expect "*"

exit "$failed"
