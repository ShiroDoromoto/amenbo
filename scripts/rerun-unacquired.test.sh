#!/usr/bin/env bash
# rerun-unacquired.test.sh — exercise rerun-unacquired.sh against a stand-in `gh`.
#
# The stand-in keeps the run as files. `attempt` is the attempt it is on, and attempt-N holds how
# attempt N ended, one word per job: `short` for a job no runner took, `stopped` for one cancelled
# for any other reason, `failure`, or `success`. An attempt with no file ends as the last one that
# has. `newest` is the workflow's newest run. A re-run moves the attempt on and is written to reruns.
# A file named fail-<command>, as in fail-annotations, makes that command fail every time.
#
# Usage: scripts/rerun-unacquired.test.sh
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

mkdir "$work/bin"
cat > "$work/bin/gh" <<'STUB'
#!/usr/bin/env bash
set -euo pipefail
attempt=$(cat "$GH_STUB/attempt")
n=$attempt
until [ -f "$GH_STUB/attempt-$n" ]; do n=$((n - 1)); done
read -ra ends < "$GH_STUB/attempt-$n"

fail_if_asked() {
    [ ! -f "$GH_STUB/fail-$1" ] || { echo "HTTP 502" >&2; exit 1; }
}

# Print an answer, through the caller's --jq when it gave one.
answer() {
    local json="$1" filter=.
    shift
    while [ $# -gt 0 ]; do
        [ "$1" != --jq ] || filter="$2"
        shift
    done
    jq -r "$filter" <<< "$json"
}

case "$1 $2" in
    "run view")
        fail_if_asked view
        jobs=$(printf '%s\n' "${ends[@]}" | jq -R . | jq -s 'to_entries | map({databaseId: .key,
            name: "job \(.key)", status: "completed",
            conclusion: (if .value == "short" or .value == "stopped" then "cancelled" else .value end)})')
        answer "$(jq -n --argjson a "$attempt" --argjson j "$jobs" '{attempt: $a, status: "completed",
            conclusion: (if all($j[]; .conclusion == "success") then "success" else "failure" end),
            workflowDatabaseId: 9, jobs: $j}')" "$@"
        ;;
    "run list")
        fail_if_asked list
        answer "[{\"databaseId\": $(cat "$GH_STUB/newest")}]" "$@"
        ;;
    "run rerun")
        fail_if_asked rerun
        echo "${*:3}" >> "$GH_STUB/reruns"
        echo $((attempt + 1)) > "$GH_STUB/attempt"
        ;;
    "api repos/example/repo/check-runs/"*)
        fail_if_asked annotations
        job=${2%/annotations}
        message="The operation was canceled."
        [ "${ends[${job##*/}]}" != short ] ||
            message="The job was not acquired by Runner of type hosted even after multiple attempts"
        answer "$(jq -n --arg m "$message" '[{message: "Runners are busy"}, {message: $m}]')" "$@"
        ;;
    *) echo "unexpected: gh $*" >&2; exit 1 ;;
esac
STUB
chmod +x "$work/bin/gh"

failed=0

# new_case <attempt> <how each attempt from there on ended>... — a run 1 nothing is newer than.
new_case() {
    local n="$1" ends
    GH_STUB=$(mktemp -d "$work/case.XXXXXX")
    export GH_STUB
    echo "$n" > "$GH_STUB/attempt"
    echo 1 > "$GH_STUB/newest"
    : > "$GH_STUB/reruns"
    shift
    for ends in "$@"; do
        echo "$ends" > "$GH_STUB/attempt-$n"
        n=$((n + 1))
    done
}

# check <name> <expected exit code> <expected re-runs> <words expected in the output>
check() {
    local name="$1" want="$2" reruns="$3" words="$4" got=0 count
    PATH="$work/bin:$PATH" AMENBO_CI_REPO=example/repo AMENBO_CI_POLL=0 AMENBO_RERUN_SECONDS=0 \
        AMENBO_RERUN_POLL=0 "$here/rerun-unacquired.sh" 1 > "$GH_STUB/out" 2>&1 || got=$?
    count=$(grep -cx -- '1 -R example/repo --failed' "$GH_STUB/reruns" || true)
    if [ "$got" -eq "$want" ] && [ "$count" -eq "$reruns" ] && grep -qF -- "$words" "$GH_STUB/out"; then
        echo "ok   $name"
    else
        echo "FAIL $name: exit code $got (want $want), $count re-runs (want $reruns), want \"$words\" in:"
        sed 's/^/     | /' "$GH_STUB/out"
        failed=1
    fi
}

# The job that folds the others' results reads `failure` even when a shortage is all there was.
new_case 1 "success short short failure" "success success success success"
check "only a shortage is re-run, and a green re-run ends it" 0 1 "run 1 is green"

new_case 1 "success failure failure"
check "only real failures are left alone" 0 0 "no job was cancelled for want of a runner"

new_case 1 "success stopped failure"
check "a job cancelled for another reason is left alone" 0 0 "no job was cancelled for want of a runner"

new_case 1 "failure stopped short failure" "failure success success failure"
check "a shortage beside a real failure is re-run, and the failure alone is not" 0 1 "no job was cancelled for want of a runner"

new_case 1 "short failure"
check "a shortage that stays is re-run up to four attempts" 0 3 "has had its 4 attempts"

new_case 4 "short failure"
check "a run already on its fourth attempt is not re-run" 0 0 "has had its 4 attempts"

new_case 1 "short failure"
echo 2 > "$GH_STUB/newest"
check "a run with a newer one behind it is not re-run" 0 0 "run 2 is newer than run 1"

new_case 1 "short failure"
touch "$GH_STUB/fail-view"
check "a run that cannot be read is an error" 1 0 "could not read run 1"

new_case 1 "short failure"
touch "$GH_STUB/fail-annotations"
check "an annotation that cannot be read is an error, not a missing shortage" 1 0 "could not read why"

new_case 1 "short failure"
touch "$GH_STUB/fail-list"
check "a newest run that cannot be read is an error" 1 0 "could not read the newest run"

new_case 1 "short failure"
touch "$GH_STUB/fail-rerun"
check "a re-run GitHub turns down is an error" 1 0 "could not re-run"

exit "$failed"
