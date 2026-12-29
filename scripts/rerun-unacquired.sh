#!/usr/bin/env bash
# rerun-unacquired.sh — re-run the failed jobs of a finished run that GitHub had no runner for, and
# keep at it until none is left like that or the run has had its attempts.
#
# One job no runner took is enough, whatever else is red beside it: `gh run rerun --failed` re-runs
# the real failures too, and they simply come back red. With none, nothing is re-run.
#
# Such a job reads `cancelled`, as does one a person or a newer run cancelled. What tells them apart
# is the annotation GitHub leaves on it, so that is what is read.
#
# It waits each re-run out itself rather than leaving the next one to a new `workflow_run` event:
# GitHub documents that what GITHUB_TOKEN sets off starts no workflow run, and `workflow_run` is not
# among the exceptions. Should an event arrive after all, nothing is counted twice, because the
# attempt is read from the run and not from the event.
#
# A run is left alone once its workflow has a newer one: the two may share a concurrency group, and
# the re-run would cancel the newer.
#
# Exit codes: 0 = the run is green, or there is nothing (more) to re-run, and the last line says
# which. 1 = something could not be read or done. The run's own red is never this script's: the run
# already shows it.
#
# Usage: scripts/rerun-unacquired.sh <run-id>
#
#   AMENBO_CI_REPO — OWNER/REPO the run is in (default: the repository of the CWD)
#   AMENBO_RERUN_MAX_ATTEMPTS — attempts a run may have, its first one included
#   AMENBO_RERUN_SECONDS — seconds waited before each re-run, for a runner to come free
#   AMENBO_RERUN_POLL — seconds between tries of a failed read, and between looks for the new attempt
#
# AMENBO_CI_POLL and the rest of watch-ci.sh's settings reach the wait for the run to finish.
set -euo pipefail

MAX_ATTEMPTS="${AMENBO_RERUN_MAX_ATTEMPTS:-4}"
RERUN_SECONDS="${AMENBO_RERUN_SECONDS:-300}"
POLL_SECONDS="${AMENBO_RERUN_POLL:-10}"

here=$(cd "$(dirname "$0")" && pwd)

die() { echo "✗ $*" >&2; exit 1; }

[ $# -eq 1 ] || die "usage: rerun-unacquired.sh <run-id>"
id="$1"

# Read through `gh`, trying three times: a single 5xx should not cost the night its re-run.
read_gh() {
    local tries=1 out
    until out=$(gh "$@"); do
        [ "$tries" -lt 3 ] || return 1
        tries=$((tries + 1))
        sleep "$POLL_SECONDS"
    done
    printf '%s\n' "$out"
}

repo="${AMENBO_CI_REPO:-}"
[ -n "$repo" ] || repo=$(read_gh repo view --json nameWithOwner --jq .nameWithOwner) ||
    die "no repository: run this inside a checkout, or set AMENBO_CI_REPO=OWNER/REPO"
export AMENBO_CI_REPO="$repo"

# The name of the first job in a run's jobs that no runner took, or nothing when there is none.
unacquired_job() {
    local cancelled job name messages
    cancelled=$(jq -r '.jobs[] | select(.conclusion == "cancelled") | "\(.databaseId) \(.name)"' <<< "$1") || return 1
    [ -n "$cancelled" ] || return 0
    while read -r job name; do
        messages=$(read_gh api "repos/$repo/check-runs/$job/annotations" --jq '.[].message') || return 1
        if [[ "$messages" == *"was not acquired by Runner"* ]]; then
            echo "$name"
            return 0
        fi
    done <<< "$cancelled"
}

while :; do
    # Its exit code is 1 both for a red run and for a watch that broke, so what it left is read below.
    watched=0
    "$here/watch-ci.sh" run "$id" || watched=$?
    [ "$watched" -ne 0 ] || { echo "run $id is green"; exit 0; }

    run=$(read_gh run view "$id" -R "$repo" --json attempt,status,workflowDatabaseId,jobs) ||
        die "could not read run $id"
    [ "$(jq -r .status <<< "$run")" = completed ] || die "run $id did not finish while it was watched"
    attempt=$(jq -r .attempt <<< "$run")

    job=$(unacquired_job "$run") || die "could not read why the jobs of run $id were cancelled"
    [ -n "$job" ] || { echo "run $id: no job was cancelled for want of a runner; not re-running"; exit 0; }
    echo "run $id, attempt $attempt: no runner took \"$job\""
    [ "$attempt" -lt "$MAX_ATTEMPTS" ] ||
        { echo "run $id has had its $MAX_ATTEMPTS attempts; not re-running"; exit 0; }

    sleep "$RERUN_SECONDS"
    newest=$(read_gh run list -R "$repo" --workflow "$(jq -r .workflowDatabaseId <<< "$run")" --limit 1 \
        --json databaseId --jq '.[0].databaseId') || die "could not read the newest run of run $id's workflow"
    [ "$newest" = "$id" ] || { echo "run $newest is newer than run $id; not re-running"; exit 0; }

    echo "re-running the failed jobs of run $id"
    gh run rerun "$id" -R "$repo" --failed || die "could not re-run the failed jobs of run $id"
    # Until GitHub registers the re-run, the run reads its previous attempt and that attempt's verdict.
    tries=0
    until now=$(gh run view "$id" -R "$repo" --json attempt --jq .attempt) && [ "$now" -gt "$attempt" ]; do
        tries=$((tries + 1))
        [ "$tries" -lt 60 ] || die "the re-run of run $id never started"
        sleep "$POLL_SECONDS"
    done
done
