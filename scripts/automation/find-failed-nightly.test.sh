#!/usr/bin/env bash
# find-failed-nightly.test.sh — exercise find-failed-nightly.sh, the trigger's script that files a task
# for the jobs that failed in the nightly run, without reaching GitHub or Amenbo.
#
# A stand-in `gh` and `amenbo` come first on PATH. They answer from files in $STUB and write every call
# they get to $STUB/calls. A case reads the output.json the script wrote, and its exit code.
#
# Usage: scripts/automation/find-failed-nightly.test.sh
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

repo=example/repo
workflow=ci-full-nightly.yml
run_id=900
run_url="https://github.com/$repo/actions/runs/$run_id"
LINKED=$(cd "$here/../.." && pwd -P)
export LINKED

mkdir "$work/bin"
# gh: the newest run from $STUB/runs.json, its jobs from $STUB/jobs.json, one page per job as
# --paginate prints them, and the annotations of job N from $STUB/annotations-N.json. A missing file is
# a failed call.
cat > "$work/bin/gh" <<'STAND_IN'
#!/usr/bin/env bash
set -euo pipefail
echo "gh $*" >> "$STUB/calls"
answer() {
    [ -f "$1" ] || { echo "HTTP 502: Bad Gateway" >&2; exit 1; }
    jq -c "$2" "$1"
}
case "$*" in
    "run list -R example/repo --workflow ci-full-nightly.yml --branch main --limit 1 "*)
        answer "$STUB/runs.json" . ;;
    "api --paginate repos/example/repo/actions/runs/900/jobs?per_page=100")
        answer "$STUB/jobs.json" '.[] | {jobs: [.]}' ;;
    "api --paginate repos/example/repo/check-runs/"*"/annotations")
        job="${3#repos/example/repo/check-runs/}"
        answer "$STUB/annotations-${job%/annotations}.json" . ;;
    *) echo "gh stand-in: no answer for: $*" >&2; exit 1 ;;
esac
STAND_IN
# amenbo: every task from $STUB/tasks.json (a failed call when it is missing), refused outside the
# checkout, as amenbo refuses a folder not linked to a project.
cat > "$work/bin/amenbo" <<'STAND_IN'
#!/usr/bin/env bash
set -euo pipefail
echo "amenbo $*" >> "$STUB/calls"
case "$*" in
    "task list --json --actor ai")
        [ "$(pwd -P)" = "$LINKED" ] || { echo "no_pointer: $(pwd -P)" >&2; exit 1; }
        cat "$STUB/tasks.json"
        ;;
    *) echo "amenbo stand-in: no answer for: $*" >&2; exit 1 ;;
esac
STAND_IN
chmod +x "$work/bin/gh" "$work/bin/amenbo"

failed=0
fail() { echo "FAIL $name: $*"; sed 's/^/     | /' "$STUB/calls" "$STUB/err" "$STUB/output.json" 2>/dev/null || :; failed=1; }

# new_case <name> <status> <conclusion> — a case whose newest run stands so, with no job and no task.
new_case() {
    name="$1"
    STUB=$(mktemp -d "$work/case.XXXXXX")
    export STUB
    jq -n --argjson id "$run_id" --arg s "$2" --arg c "$3" --arg u "$run_url" \
        '[{databaseId: $id, status: $s, conclusion: $c, url: $u}]' > "$STUB/runs.json"
    echo '[]' > "$STUB/jobs.json"
    echo '{"tasks": []}' > "$STUB/tasks.json"
    : > "$STUB/calls"
}

# job <id> <name> <conclusion> [<failed step>] — a job of the run, after a step that passed when it
# names a failed one.
job() {
    jq --argjson id "$1" --arg n "$2" --arg c "$3" --arg s "${4:-}" --arg u "$run_url/job/$1" '. + [{
        id: $id, name: $n, conclusion: $c, html_url: $u,
        steps: (if $s == "" then [] else [
            {name: "Set up job", conclusion: "success"},
            {name: $s, conclusion: "failure"},
            {name: "Upload", conclusion: "skipped"}] end)
    }]' "$STUB/jobs.json" > "$STUB/jobs.next"
    mv "$STUB/jobs.next" "$STUB/jobs.json"
}

# annotation <job id> <message> — the annotation left on that job.
annotation() {
    jq -n --arg m "$2" '[{message: $m}]' > "$STUB/annotations-$1.json"
}

# no_runner <id> <name> — a job GitHub had no runner for.
no_runner() {
    job "$1" "$2" cancelled
    annotation "$1" "The job was not acquired by Runner of type hosted even after multiple attempts"
}

# task <status> <title> — a task already there.
task() {
    jq --arg s "$1" --arg t "$2" '.tasks += [{ref: "AMB-T-1", status: $s, title: $t}]' \
        "$STUB/tasks.json" > "$STUB/tasks.next"
    mv "$STUB/tasks.next" "$STUB/tasks.json"
}

# run — the script, as a trigger runs it: from a folder that is not the checkout.
run() {
    code=0
    (cd "$STUB" && PATH="$work/bin:$PATH" AMENBO_OUTPUT="$STUB/output.json" \
        "$here/find-failed-nightly.sh" "$repo" "$workflow" > /dev/null 2> "$STUB/err") || code=$?
}

# expect_none — ran to the end and said not to start.
expect_none() {
    [ "$code" = 0 ] || { fail "exit code $code (want 0)"; return; }
    [ "$(jq -c . "$STUB/output.json")" = '{"version":2,"start":false}' ] || { fail "output.json is not start:false"; return; }
    echo "ok   $name"
}

# expect_task <title> <notes> — ran to the end and handed on that task, and nothing else.
expect_task() {
    [ "$code" = 0 ] || { fail "exit code $code (want 0)"; return; }
    jq -e '.version == 2 and .start == true and (keys | length) == 4' "$STUB/output.json" > /dev/null ||
        { fail "output.json does not start"; return; }
    [ "$(jq -r .title "$STUB/output.json")" = "$1" ] || { fail "title is not \"$1\""; return; }
    [ "$(jq -r .notes "$STUB/output.json")" = "$2" ] || { fail "notes are not:"$'\n'"$2"; return; }
    echo "ok   $name"
}

# expect_error — did not run to the end, and wrote nothing.
expect_error() {
    [ "$code" != 0 ] || { fail "exit code 0"; return; }
    [ ! -e "$STUB/output.json" ] || { fail "output.json was written"; return; }
    echo "ok   $name"
}

audit="full / rot-gates / cargo audit (RustSec)"
audit_notes="- run: $run_url

## $audit

- 結論: failure
- URL: $run_url/job/2
- 落ちたステップ: Audit the Tauri host crate"

new_case "the newest run is green: start false" completed success
run
expect_none

new_case "the newest run is still going: start false" in_progress ""
job 2 "$audit" failure "Audit the Tauri host crate"
run
expect_none

new_case "the workflow has no run yet: start false" completed success
echo '[]' > "$STUB/runs.json"
run
expect_none

new_case "red only for want of a runner: start false" completed failure
job 1 "full / go" success
no_runner 3 "full / cargo test (macos-latest 1/3)"
job 4 "full / all green" failure "Fold"
run
expect_none
if grep -qF "amenbo" "$STUB/calls"; then fail "the tasks were read with nothing to file"; fi

new_case "a want of runners beside a real failure: only the failure filed" completed failure
job 1 "full / go" success
job 2 "$audit" failure "Audit the Tauri host crate"
no_runner 3 "full / cargo test (macos-latest 1/3)"
job 4 "full / all green" failure "Fold"
job 5 "full / scale" skipped
run
expect_task "$workflow の run $run_id で落ちたジョブを直す（${audit}）" "$audit_notes"

new_case "a job cancelled for another reason, beside a failure: both filed" completed failure
job 2 "$audit" failure "Audit the Tauri host crate"
job 6 "full / clippy (macos-latest)" cancelled
annotation 6 "The operation was canceled."
run
expect_task "$workflow の run $run_id で落ちたジョブを直す（${audit}、full / clippy (macos-latest)）" "$audit_notes

## full / clippy (macos-latest)

- 結論: cancelled
- URL: $run_url/job/6"

for status in 'done' rejected in_progress; do
    new_case "a task $status names the run: start false" completed failure
    job 2 "$audit" failure "Audit the Tauri host crate"
    task "$status" "$workflow の run $run_id で落ちたジョブを直す（full / go）"
    run
    expect_none
done

new_case "a longer number holds the run's id: filed" completed failure
job 2 "$audit" failure "Audit the Tauri host crate"
task 'done' "$workflow の run 1${run_id}2 で落ちたジョブを直す（${audit}）"
run
expect_task "$workflow の run $run_id で落ちたジョブを直す（${audit}）" "$audit_notes"

new_case "a task not closed names one job: only the other filed" completed failure
job 2 "$audit" failure "Audit the Tauri host crate"
job 7 "full / cargo test (CLI e2e, macos-latest 2/4)" failure "Test"
task todo "$workflow の run 800 で落ちたジョブを直す（full / go、full / cargo test (CLI e2e, macos-latest 2/4)）"
run
expect_task "$workflow の run $run_id で落ちたジョブを直す（${audit}）" "$audit_notes"

new_case "a task not closed names every job: start false" completed failure
job 2 "$audit" failure "Audit the Tauri host crate"
task in_progress "$workflow の run 800 で落ちたジョブを直す（${audit}）"
run
expect_none

new_case "closed tasks name the job in an earlier run: filed" completed failure
job 2 "$audit" failure "Audit the Tauri host crate"
task 'done' "$workflow の run 800 で落ちたジョブを直す（${audit}）"
task rejected "$workflow の run 801 で落ちたジョブを直す（${audit}）"
run
expect_task "$workflow の run $run_id で落ちたジョブを直す（${audit}）" "$audit_notes"

new_case "a task not closed names jobs whose names hold this one's: filed" completed failure
job 8 "full / cargo test" failure "Test"
task todo "$workflow の run 800 で落ちたジョブを直す（full / cargo test (macos-latest 1/3)、nightly / full / cargo test）"
run
expect_task "$workflow の run $run_id で落ちたジョブを直す（full / cargo test）" "- run: $run_url

## full / cargo test

- 結論: failure
- URL: $run_url/job/8
- 落ちたステップ: Test"

new_case "the run cannot be read: exit code not 0, nothing written" completed failure
rm "$STUB/runs.json"
run
expect_error

new_case "the jobs cannot be read: exit code not 0, nothing written" completed failure
rm "$STUB/jobs.json"
run
expect_error

new_case "the annotations cannot be read: exit code not 0, nothing written" completed failure
job 2 "$audit" failure "Audit the Tauri host crate"
job 6 "full / clippy (macos-latest)" cancelled
run
expect_error

new_case "the tasks cannot be read: exit code not 0, nothing written" completed failure
job 2 "$audit" failure "Audit the Tauri host crate"
rm "$STUB/tasks.json"
run
expect_error

exit "$failed"
