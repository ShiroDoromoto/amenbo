#!/usr/bin/env bash
# run-full-ci.sh — a script step: run the full CI on main before a release tag is pushed, and wait
# for it.
#
# A release that is tried again comes back here on the same commit, so the runs of ci-full-manual.yml
# already dispatched on main's head are read first. A green one is taken as it is, and nothing is
# dispatched. One still running is waited for with `watch-ci.sh run`. Only when every run there is red,
# or there is none, is ci-full-manual.yml dispatched on main and waited for with `watch-ci.sh
# dispatch`, then `watch-ci.sh run`.
#
# A run that is red only because GitHub had no runner for some of its jobs is re-run, the same run
# again, after a wait, up to RERUN_TRIES times, whether it was dispatched here or found running. No
# other red is: a job that failed, or a run cancelled by a person or by a newer one. Nor is the run
# re-run once a newer one stands on main, whatever its commit, since the two share a concurrency group
# and the re-run could cancel the newer.
#
# It takes no input. The step names its ways out in Japanese, so the name below is the one written in
# the code. It has one way out, done, taken when the run is green; its report carries the run's URL and
# how many times it was re-run, or says that the run was one already green.
#
# The way out is decided by output.json, never by this script's exit code. A run left red ends it by its
# error way out, the report naming the run, the jobs that failed and how many times it was re-run. So
# does anything it cannot read or do — a dispatch that failed, a watch that broke, a run that ended
# without a verdict.
#
# Amenbo starts a script step in no particular folder, so it moves to the checkout it sits in, which
# is where `gh` reads the repository from (AMENBO_CI_REPO overrides it, as in watch-ci.sh).
set -euo pipefail

cd "$(dirname "$0")/../.."
# shellcheck source=scripts/automation/step-lib.sh
. scripts/automation/step-lib.sh

# How many times a run no runner took is re-run, and how many seconds are waited before each.
RERUN_TRIES="${AMENBO_FULL_CI_RERUN_TRIES:-5}"
RERUN_SECONDS="${AMENBO_FULL_CI_RERUN_SECONDS:-300}"
# The job of _ci.yml that folds every other job's result into one check.
FOLD_JOB="ci / all green"

resolve_repo

head=$(gh api "repos/$repo/commits/main" --jq .sha) || die "$repo の main の先頭を読めませんでした"
runs=$(gh run list -R "$repo" --workflow ci-full-manual.yml --branch main --event workflow_dispatch \
    --commit "$head" --json databaseId,status,conclusion,createdAt) ||
    die "main の先頭 $head の ci-full-manual.yml の run を読めませんでした"
newest() { jq -r "[.[] | select($1)] | sort_by(.createdAt) | last | .databaseId // empty" <<< "$runs"; }

green=$(newest '.status == "completed" and .conclusion == "success"')
if [ -n "$green" ]; then
    leave 完了 '{}' "main のフル CI は緑です（main の先頭 $head で済んだ run を使い回しました）：$(run_url "$green")"
fi

id=$(newest '.status != "completed"')
taken=""
if [ -n "$id" ]; then
    echo "run $id is already running on main's head $head; waiting for it" >&2
    taken="（main の先頭 $head で実行中だった run を待ちました）"
else
    stamp=$(now_utc)
    gh workflow run ci-full-manual.yml -R "$repo" --ref main || die "main で ci-full-manual.yml を起動できませんでした"
    id=$(resolve_run dispatch ci-full-manual.yml main "$stamp")
fi

# The newest run on main, whatever its commit, or nothing.
newest_on_main() {
    gh run list -R "$repo" --workflow ci-full-manual.yml --branch main --event workflow_dispatch \
        --json databaseId,createdAt |
        jq -r 'sort_by(.createdAt) | last | .databaseId // empty' ||
        die "main の ci-full-manual.yml の run を読めませんでした"
}

reruns=0
while :; do
    verdict=$(watch_run "$id")
    [ "$verdict" != green ] || break
    reason="main のフル CI は赤です"
    if lacked_runner "$id" "$FOLD_JOB"; then
        if [ "$reruns" -lt "$RERUN_TRIES" ]; then
            echo "run $id got no runner; re-running it in $RERUN_SECONDS seconds" >&2
            sleep "$RERUN_SECONDS"
            latest=$(newest_on_main)
            [ "${latest:-$id}" = "$id" ] ||
                die "ランナー不足で赤になった run $id は、main に新しい run ${latest} があるので再実行しませんでした（再実行 ${reruns} 回）：$(run_url "$id")"
            rerun_failed "$id" >&2
            reruns=$((reruns + 1))
            continue
        fi
        reason="main のフル CI は、GitHub のランナー不足で赤のままです"
    fi
    write_red_run "$id" >&2
    die "${reason}（再実行 ${reruns} 回）。run ${id}（$(failed_jobs "$id")）：$(run_url "$id")"
done

leave 完了 '{}' "main のフル CI は緑です${taken}（再実行 ${reruns} 回）：$(run_url "$id")"
