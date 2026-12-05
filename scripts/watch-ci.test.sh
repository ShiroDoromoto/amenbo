#!/usr/bin/env bash
# watch-ci.test.sh — exercise watch-ci.sh's `run` and `pr` modes against a stand-in `gh`.
#
# Each case writes what `gh` answers, and checks the exit code watch-ci.sh ends with.
#
# For `run`, the answers `gh run view` gives are one file per call: the stand-in answers its Nth
# call with call-N.json, and every call after the last file with the last one.
#
# For `pr`, the stand-in keeps the pull request as files — state, merge-state, head, auto (the
# auto-merge method, empty when it is off) and checks — and answers each call from them.
# A head-now file is the head a `--jq .headRefOid` read gives, as if a push came in between.
# `gh pr merge` changes `auto` as GitHub would, fails to turn it on when arm-fails exists, and
# every call is written to merges.
#
# Intervals are shrunk through the environment, so nothing here waits out the real ones.
#
# Usage: scripts/watch-ci.test.sh
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

mkdir "$work/bin"
cat > "$work/bin/gh" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
pr_file() { cat "$GH_STUB/$1"; }
case "$1 $2" in
    "pr view")
        if [[ " $* " == *" --jq "* ]]; then
            if [ -f "$GH_STUB/head-now" ]; then pr_file head-now; else pr_file head; fi
        else
            jq -n --arg s "$(pr_file state)" --arg m "$(pr_file merge-state)" --arg h "$(pr_file head)" \
                --arg a "$(pr_file auto)" '{state: $s, mergeStateStatus: $m, headRefOid: $h,
                autoMergeRequest: (if $a == "" then null else {mergeMethod: $a} end)}'
        fi
        exit 0
        ;;
    "pr checks") pr_file checks; exit 0 ;;
    "run list") echo '[{"status": "completed"}]'; exit 0 ;;
    "pr merge")
        echo "${*:3}" >> "$GH_STUB/merges"
        if [[ " $* " == *" --disable-auto "* ]]; then
            : > "$GH_STUB/auto"
        elif [ -f "$GH_STUB/arm-fails" ]; then
            echo "could not enable auto-merge" >&2
            exit 1
        else
            echo MERGE > "$GH_STUB/auto"
        fi
        exit 0
        ;;
esac
n=$(( $(cat "$GH_STUB/calls" 2>/dev/null || echo 0) + 1 ))
echo "$n" > "$GH_STUB/calls"
answer="$GH_STUB/call-$n.json"
# The files are numbered from 1 with no gaps, so the last one is call-<how many there are>.
[ -f "$answer" ] || answer="$GH_STUB/call-$(find "$GH_STUB" -name 'call-*.json' | wc -l | tr -d ' ').json"
cat "$answer"
EOF
chmod +x "$work/bin/gh"

failed=0

# run_case <name> <expected exit code> <expected least calls> — with the case's call-N.json in $GH_STUB.
run_case() {
    local name="$1" want="$2" least="$3" got calls
    set +e
    PATH="$work/bin:$PATH" AMENBO_CI_REPO=example/repo AMENBO_CI_POLL=0.1 \
        "$here/watch-ci.sh" run 1 > "$GH_STUB/out" 2> "$GH_STUB/err"
    got=$?
    set -e
    calls=$(cat "$GH_STUB/calls")
    if [ "$got" -eq "$want" ] && [ "$calls" -ge "$least" ]; then
        echo "ok   $name"
    else
        echo "FAIL $name: exit code $got (want $want), $calls calls (want at least $least)"
        sed 's/^/     | /' "$GH_STUB/out" "$GH_STUB/err"
        failed=1
    fi
}

# run_pr_case <name> <expected exit code> — watch-ci.sh pr 7, with the pull request's files in $GH_STUB.
run_pr_case() {
    local name="$1" want="$2" got
    set +e
    PATH="$work/bin:$PATH" AMENBO_CI_REPO=example/repo AMENBO_CI_POLL=0.1 \
        "$here/watch-ci.sh" pr 7 > "$GH_STUB/out" 2> "$GH_STUB/err"
    got=$?
    set -e
    if [ "$got" -eq "$want" ]; then
        echo "ok   $name"
    else
        echo "FAIL $name: exit code $got (want $want)"
        sed 's/^/     | /' "$GH_STUB/out" "$GH_STUB/err"
        failed=1
    fi
}

# merges_are <case name> <expected lines> — the `gh pr merge` calls the case made, in order.
merges_are() {
    local got
    got=$(cat "$GH_STUB/merges" 2>/dev/null || :)
    [ "$got" = "$2" ] || {
        echo "FAIL $1: gh pr merge was called with:"
        sed 's/^/     | /' "$GH_STUB/merges" 2>/dev/null || echo "     | (nothing)"
        failed=1
    }
}

# open_pr <auto-merge method, empty for off> — a fresh case: open, CLEAN, head abc123, all green.
open_pr() {
    new_case
    echo OPEN > "$GH_STUB/state"
    echo CLEAN > "$GH_STUB/merge-state"
    echo abc123 > "$GH_STUB/head"
    echo "$1" > "$GH_STUB/auto"
    echo '[{"name": "ci / all green", "bucket": "pass"}]' > "$GH_STUB/checks"
}

# new_case — a fresh directory for the next case's answers.
new_case() {
    GH_STUB=$(mktemp -d "$work/case.XXXXXX")
    export GH_STUB
}

job() { printf '{"name": "%s", "status": "%s", "conclusion": %s}' "$1" "$2" "$3"; }
run() { printf '{"status": "%s", "conclusion": %s, "jobs": [%s]}' "$1" "$2" "$3"; }

# A finished run whose job GitHub reports as in_progress with a conclusion: the job is over.
new_case
run completed '"success"' "$(job "ci / detect changed paths" in_progress '"success"')" > "$GH_STUB/call-1.json"
run_case "a job with a conclusion is over, whatever its status says" 0 1

# The window right after a re-run: the run still reads completed, its job is queued with no
# conclusion. It is waited out, and the run's next verdict is the one reported.
new_case
for n in 1 2 3; do
    run completed '"failure"' "$(job build queued null)" > "$GH_STUB/call-$n.json"
done
run completed '"success"' "$(job build completed '"success"')" > "$GH_STUB/call-4.json"
run_case "a re-run's queued job is waited out" 0 4

# The same window that never closes ends once AMENBO_CI_RERUN_LIMIT runs out.
new_case
run completed '"success"' "$(job build queued null)" > "$GH_STUB/call-1.json"
AMENBO_CI_RERUN_LIMIT=1 run_case "a completed run that keeps a job with no conclusion stops" 7 2
grep -q "build: queued" "$GH_STUB/out" || { echo "FAIL the job left without a conclusion is not named"; failed=1; }

# A pull request that stays CLEAN with auto-merge on is re-armed once, on the head it read and
# with the method it had, and then left to AMENBO_CI_STALL.
open_pr MERGE
AMENBO_CI_REARM_AFTER=1 AMENBO_CI_STALL=3 run_pr_case "a CLEAN pull request is re-armed once, then stalls" 5
merges_are "re-armed once" "7 -R example/repo --disable-auto
7 -R example/repo --auto --merge --match-head-commit abc123"
grep -qx "re-armed auto-merge on abc123" "$GH_STUB/out" || { echo "FAIL the re-arm is not said"; failed=1; }

# Without AMENBO_CI_REARM_AFTER, it is waited on as before.
open_pr MERGE
AMENBO_CI_STALL=2 run_pr_case "without AMENBO_CI_REARM_AFTER nothing is re-armed" 5
merges_are "nothing re-armed without AMENBO_CI_REARM_AFTER" ""

# Auto-merge that is off is not turned on.
open_pr ""
AMENBO_CI_REARM_AFTER=0 run_pr_case "a pull request without auto-merge is left alone" 4
merges_are "auto-merge is not turned on" ""

# A head that has moved since it was read is not re-armed.
open_pr MERGE
echo def456 > "$GH_STUB/head-now"
AMENBO_CI_REARM_AFTER=0 AMENBO_CI_STALL=2 run_pr_case "a head that has moved is not re-armed" 5
merges_are "nothing re-armed on a moved head" ""

# Turning it on again fails and leaves it off: the watch ends with exit code 4, not a silent wait.
open_pr MERGE
touch "$GH_STUB/arm-fails"
AMENBO_CI_REARM_AFTER=0 AMENBO_CI_STALL=30 run_pr_case "a re-arm that leaves auto-merge off ends the watch" 4
merges_are "the failed re-arm" "7 -R example/repo --disable-auto
7 -R example/repo --auto --merge --match-head-commit abc123"

exit "$failed"
