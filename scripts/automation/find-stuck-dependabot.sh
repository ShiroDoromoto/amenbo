#!/usr/bin/env bash
# find-stuck-dependabot.sh — a trigger's --if-script: find Dependabot's open pull requests whose
# required checks failed a while ago and are still red, or never reported at all, and hand on the task
# that files them.
#
# Usage: find-stuck-dependabot.sh OWNER/REPO MINUTES
#
#   OWNER/REPO  the repository to read, as a trigger's folder need not be a checkout of it
#   MINUTES     how long a required check must have been red, or the head commit gone with no required
#               check reported, before its pull request counts, so one the Dependabot repair job or CI
#               is still working on is left to it
#
# Both come from the trigger's --script-arg. A pull request counts when a required check of its head
# (`gh pr checks --required`) is failed or cancelled, and the newest of those finished MINUTES or more
# ago. It counts too when no required check has reported on its head and the head commit was made
# MINUTES or more ago: CI never ran on it, so auto-merge waits for ever and nothing turns red. One already named in the title of a task not done (`#<number>`) is left out, as a trigger that
# files a task does not use its key to tell one fire from another.
#
# It writes AMENBO_OUTPUT as a trigger's script does: {"version":2,"start":false} when none is left,
# else {"version":2,"start":true,"title":…,"notes":…} with every pull request left in one task, its
# notes holding only what GitHub answered: the number, the URL, and each failed check's name, state,
# finish time and link, or for one with no check reported, the time of its head commit.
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

[ -n "${AMENBO_OUTPUT:-}" ] || fail "きっかけのスクリプトとして動かしてください：AMENBO_OUTPUT が設定されていません"
[ "$#" = 2 ] || fail "使い方：$(basename "$0") OWNER/REPO MINUTES"
repo="$1"
minutes="$2"
[[ "$repo" =~ ^[^/[:space:]]+/[^/[:space:]]+$ ]] || fail "リポジトリは OWNER/REPO の形で渡してください：\"$repo\""
[[ "$minutes" =~ ^[0-9]+$ ]] || fail "分数は 0 以上の整数で渡してください：\"$minutes\""

prs=$(gh pr list -R "$repo" --author app/dependabot --state open --limit 200 --json number,url) ||
    fail "Dependabot のプルリクエストを読めませんでした：$repo"

# One JSON object per pull request stuck long enough: its number, URL and failed checks, or, when no
# required check reported, the time of its head commit (`unchecked`).
stuck='[]'
while IFS=$'\t' read -r number url; do
    [ -n "$number" ] || continue
    # `gh pr checks` exits non-zero when a check failed or is pending, so its output is what is read. A
    # head no required check has reported on has none to be red: it counts once its commit is old enough.
    checks=$(gh pr checks "$number" -R "$repo" --required --json name,bucket,completedAt,link 2>&1) || :
    if grep -qiE '^no (required )?checks reported' <<< "$checks"; then
        head=$(gh pr view "$number" -R "$repo" --json commits --jq '.commits[-1].committedDate') ||
            fail "プルリクエスト $number の head のコミットを読めませんでした：$url"
        old=$(jq -n --arg t "$head" --argjson m "$minutes" '($t | fromdateiso8601) <= (now - $m * 60)') ||
            fail "プルリクエスト $number の head のコミット時刻を読めませんでした：${url}：$head"
        [ "$old" = true ] || continue
        stuck=$(jq -c --argjson n "$number" --arg u "$url" --arg h "$head" '. + [{number: $n, url: $u, unchecked: $h}]' <<< "$stuck")
        continue
    fi
    failed=$(jq -c '[.[] | select(.bucket == "fail" or .bucket == "cancel")]' <<< "$checks" 2>/dev/null) ||
        fail "プルリクエスト $number のチェックを読めませんでした：${url}：$checks"
    old=$(jq --argjson m "$minutes" \
        'length > 0 and (map(.completedAt | fromdateiso8601) | max) <= (now - $m * 60)' <<< "$failed") ||
        fail "プルリクエスト $number のチェックの時刻を読めませんでした：${url}：$failed"
    [ "$old" = true ] || continue
    stuck=$(jq -c --argjson n "$number" --arg u "$url" --argjson f "$failed" '. + [{number: $n, url: $u, failed: $f}]' <<< "$stuck")
done < <(jq -r '.[] | [.number, .url] | @tsv' <<< "$prs")

if [ "$(jq length <<< "$stuck")" -gt 0 ]; then
    open=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && amenbo task list --filter "done:false" --json --actor ai | jq -c '[.tasks[].title]') ||
        fail "未完了のタスクを読めませんでした"
    stuck=$(jq -c --argjson titles "$open" \
        '[.[] | . as $pr | select(any($titles[]; test("#\($pr.number)([^0-9]|$)")) | not)]' <<< "$stuck")
fi

if [ "$(jq length <<< "$stuck")" = 0 ]; then
    jq -n '{version: 2, start: false}' > "$AMENBO_OUTPUT"
    exit 0
fi

jq '{
    version: 2,
    start: true,
    title: "CI が落ちたか走らないまま止まっている Dependabot のプルリクエストを直す（\(map("#\(.number)") | join("、"))）",
    notes: (map(
        "## #\(.number)\n\n- URL: \(.url)\n"
        + if has("unchecked") then
            "- 必須チェックが一つも報告されていない。head のコミット時刻: \(.unchecked)\n"
          else
            (.failed | map("- 落ちたチェック: \(.name)（\(.bucket)）、落ちた時刻: \(.completedAt)、\(.link)\n") | join(""))
          end
    ) | join("\n"))
}' <<< "$stuck" > "$AMENBO_OUTPUT"
