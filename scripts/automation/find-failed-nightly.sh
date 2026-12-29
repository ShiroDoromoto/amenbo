#!/usr/bin/env bash
# find-failed-nightly.sh — a trigger's --if-script: find the jobs that really failed in the newest run of
# a scheduled workflow on main, and hand on the task that files them.
#
# Usage: find-failed-nightly.sh OWNER/REPO WORKFLOW
#
#   OWNER/REPO  the repository to read, as a trigger's folder need not be a checkout of it
#   WORKFLOW    the workflow's file name, such as ci-full-nightly.yml
#
# Both come from the trigger's --script-arg. A run still going is left for a later fire. In one that
# ended red, every job that did not end green or skipped counts, but for two kinds: a job cancelled
# because GitHub had no runner for it, told by the annotation left on it, and `all green`, which only
# folds the others' results.
#
# A trigger that files a task does not use its key to tell one fire from another, so the titles of the
# tasks already there do. A run whose id is in the title of any task, done and rejected ones included, is
# not filed again: after a fix, that run stays the newest until the next night. A job named in the title
# of a task not closed is left out. Only titles are read, so a task that mentions the run in its notes
# holds nothing back.
#
# It writes AMENBO_OUTPUT as a trigger's script does: {"version":2,"start":false} when no job is left,
# else {"version":2,"start":true,"title":…,"notes":…}, its notes holding only what GitHub answered: the
# run's URL, and each failed job's name, conclusion, URL and failed steps.
#
# A trigger's script is not started in the project's folder, and `amenbo` answers an AI only in a folder
# linked to a project, so the tasks are read from the checkout this script is in.
#
# The exit code says only whether it ran to the end. A `gh` or `amenbo` call that failed, or arguments
# it cannot use, end it with exit code 1 and output.json not written, the reason on stderr.
set -euo pipefail

fail() {
    echo "✗ $*" >&2
    exit 1
}

start_none() {
    jq -n '{version: 2, start: false}' > "$AMENBO_OUTPUT"
    exit 0
}

[ -n "${AMENBO_OUTPUT:-}" ] || fail "きっかけのスクリプトとして動かしてください：AMENBO_OUTPUT が設定されていません"
[ "$#" = 2 ] || fail "使い方：$(basename "$0") OWNER/REPO WORKFLOW"
repo="$1"
workflow="$2"
[[ "$repo" =~ ^[^/[:space:]]+/[^/[:space:]]+$ ]] || fail "リポジトリは OWNER/REPO の形で渡してください：\"$repo\""
[[ "$workflow" =~ ^[^/[:space:]]+\.ya?ml$ ]] || fail "ワークフローはファイル名で渡してください：\"$workflow\""

run=$(gh run list -R "$repo" --workflow "$workflow" --branch main --limit 1 --json databaseId,status,conclusion,url |
    jq -c '.[0] // empty') ||
    fail "$workflow の最新の run を読めませんでした：$repo"
[ -n "$run" ] || start_none
[ "$(jq -r .status <<< "$run")" = completed ] || start_none
[ "$(jq -r .conclusion <<< "$run")" != success ] || start_none
id=$(jq -r .databaseId <<< "$run")

# One JSON object per page, so the pages are read together.
red=$(gh api --paginate "repos/$repo/actions/runs/$id/jobs?per_page=100" | jq -cs '
    [.[].jobs[]
     | select(.conclusion != "success" and .conclusion != "skipped")
     | select(.name != "all green" and (.name | endswith(" / all green") | not))]') ||
    fail "run $id のジョブを読めませんでした：$repo"

# A job cancelled by a person or by a newer run reads `cancelled` too, so the annotation tells them apart.
failed='[]'
while IFS= read -r job; do
    [ -n "$job" ] || continue
    if [ "$(jq -r .conclusion <<< "$job")" = cancelled ]; then
        job_id=$(jq -r .id <<< "$job")
        lacked=$(gh api --paginate "repos/$repo/check-runs/$job_id/annotations" |
            jq -s 'any(.[][]; (.message // "") | contains("was not acquired by Runner"))') ||
            fail "ジョブ $job_id の注記を読めませんでした：$repo"
        [ "$lacked" = false ] || continue
    fi
    failed=$(jq -c --argjson job "$job" '. + [$job]' <<< "$failed")
done < <(jq -c '.[]' <<< "$red")
[ "$failed" != '[]' ] || start_none

# The titles go through stdin: every task there is would not fit in an argument. A job's name can open
# another's (`cargo test`, `cargo test (macos-latest 1/3)`) or close one (`full / cargo test`), so it is
# matched as plain text that no longer name goes on from.
left=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && amenbo task list --json --actor ai | jq -c --arg id "$id" --argjson failed "$failed" '
    def names($name):
        split($name) as $parts
        | any(range(1; $parts | length);
            ($parts[. - 1] | test("([A-Za-z0-9_-]|/ ?)$") | not)
            and ($parts[.] | test("^([A-Za-z0-9_-]| ?[(/])") | not));
    .tasks
    | if any(.[].title; test("(^|[^0-9])" + $id + "([^0-9]|$)")) then []
      else
        [.[] | select(.status != "done" and .status != "rejected") | .title] as $open
        | [$failed[] | . as $job | select(any($open[]; names($job.name)) | not)]
      end') ||
    fail "タスクを読めませんでした"
[ "$left" != '[]' ] || start_none

task=$(jq --argjson run "$run" --arg workflow "$workflow" '{
    version: 2,
    start: true,
    title: "\($workflow) の run \($run.databaseId) で落ちたジョブを直す（\(map(.name) | join("、"))）",
    notes: ("- run: \($run.url)\n\n" + (map(
        "## \(.name)\n\n- 結論: \(.conclusion)\n- URL: \(.html_url)\n"
        + ([.steps[]? | select(.conclusion != null and .conclusion != "success" and .conclusion != "skipped")
            | "- 落ちたステップ: \(.name)\n"] | join(""))
    ) | join("\n")))
}' <<< "$left") || fail "run $id のタスクの内容を組み立てられませんでした"
printf '%s\n' "$task" > "$AMENBO_OUTPUT"
