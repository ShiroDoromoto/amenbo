#!/usr/bin/env bash
# install-devgui-vm.sh — a script step: build the task branch's own dev GUI on CI and put it in the
# verification VM, so a later step can drive it there.
#
# It pushes the worktree's branch, dispatches devgui-build-manual.yml for the task, finds the run that
# dispatch started by its run name, waits for it, and hands the bundle to `devtool devgui install
# --vm --from-run`, which refuses a build of any commit but the worktree's HEAD. The task's number is
# read off the branch, `task/<number>`.
#
# The run is found by its name rather than by `watch-ci.sh dispatch`, which takes the newest dispatched
# run on main: every task's build is dispatched on main, and with several seats building at once the
# newest one can be another task's.
#
# A build GitHub cancelled because it had no macOS runner for it is re-run, the same run again, after a
# wait, up to RERUN_TRIES times. No other red is: a build that failed, or one cancelled by a person or
# by a newer dispatch for the task. Nor is the run re-run once a newer one for the task stands, since
# the two share a concurrency group and the re-run could cancel the newer.
#
# The step names its ways out and ports in Japanese, so the names below are the ones written in the
# code. It has one way out, done, which hands on the name of the app it put in the VM.
# Input, from AMENBO_INPUT's `ins`: the worktree's folder (required).
#
# The way out is decided by output.json, never by this script's exit code. Anything it cannot read or
# do — no worktree, a branch that is not a task's, changes not committed, a push, a dispatch or a build
# that failed, an install devtool turned down — ends it by its error way out, with the reason as its
# report.
#
# Amenbo starts a script step in no particular folder, so it moves to the checkout it sits in to read
# its helpers, then works in the worktree, which is where `git`, `gh` and devtool read the repository
# from.
set -euo pipefail

cd "$(dirname "$0")/../.."
# shellcheck source=scripts/automation/step-lib.sh
. scripts/automation/step-lib.sh

WORKFLOW=devgui-build-manual.yml
# How many times, and how many seconds apart, the dispatched run is looked for before giving up.
FIND_TRIES="${AMENBO_DEVGUI_FIND_TRIES:-30}"
FIND_SECONDS="${AMENBO_DEVGUI_FIND_SECONDS:-10}"
# How many times a build no runner took is re-run, and how many seconds are waited before each.
RERUN_TRIES="${AMENBO_DEVGUI_RERUN_TRIES:-5}"
RERUN_SECONDS="${AMENBO_DEVGUI_RERUN_SECONDS:-300}"

worktree=$(input worktree)
[ -n "$worktree" ] && [ -d "$worktree" ] || die "入力に worktree のフォルダがありません：\"$worktree\""
cd "$worktree"

branch=$(git branch --show-current)
[[ "$branch" =~ ^task/([0-9]+)$ ]] || die "worktree $worktree のブランチ \"$branch\" は task/<番号> ではありません"
id="${BASH_REMATCH[1]}"
[ -z "$(git status --porcelain)" ] ||
    die "worktree $worktree にコミットしていない変更があります。CI のビルドには入らないので、コミットしてから進めてください"

resolve_repo

# Fetched first so the lease is taken against where origin's branch is now: a branch deleted on origin
# since the last fetch would otherwise turn the push down as stale info.
git fetch --prune origin -q || die "origin を fetch できませんでした"
git push -q --force-with-lease -u origin "$branch" || die "$branch を push できませんでした"

stamp=$(now_utc)
gh workflow run "$WORKFLOW" -R "$repo" --ref main -f task="$id" ||
    die "$WORKFLOW をタスク $id で起動できませんでした"

# The run-name devgui-build-manual.yml gives a dispatch: `dev GUI for task <id> (<branch>)`.
title="dev GUI for task $id ($branch)"

# The newest run of that name since the dispatch, or nothing.
newest_run() {
    gh run list -R "$repo" --workflow "$WORKFLOW" --event workflow_dispatch --limit 50 \
        --json databaseId,createdAt,displayTitle |
        jq -r --arg t "$title" --arg s "$stamp" \
            '[.[] | select(.displayTitle == $t and .createdAt >= $s)] | sort_by(.createdAt) | last | .databaseId // empty' ||
        die "$WORKFLOW の run を読めませんでした"
}

run=""
for _ in $(seq "$FIND_TRIES"); do
    run=$(newest_run)
    [ -z "$run" ] || break
    sleep "$FIND_SECONDS"
done
[ -n "$run" ] || die "起動した $WORKFLOW の run（\"$title\"）が見つかりませんでした"

reruns=0
while :; do
    verdict=$(watch_run "$run")
    [ "$verdict" != green ] || break
    reason="dev アプリのビルドが赤です"
    if lacked_runner "$run"; then
        if [ "$reruns" -lt "$RERUN_TRIES" ]; then
            echo "run $run got no runner; re-running it in $RERUN_SECONDS seconds" >&2
            sleep "$RERUN_SECONDS"
            newest=$(newest_run)
            [ "${newest:-$run}" = "$run" ] ||
                die "ランナー不足でキャンセルされた run $run は、同じタスクの新しいビルド（run ${newest}）があるので再実行しませんでした（再実行 ${reruns} 回）：$(run_url "$run")"
            rerun_failed "$run" >&2
            reruns=$((reruns + 1))
            continue
        fi
        reason="dev アプリのビルドが、GitHub のランナー不足でキャンセルされました"
    fi
    write_red_run "$run" >&2
    die "${reason}（再実行 ${reruns} 回）。run ${run}（$(failed_jobs "$run")）：$(run_url "$run")"
done

devtool devgui install "$id" --vm --from-run "$run" >&2 ||
    die "devtool devgui install $id --vm --from-run $run が失敗しました"

app=$(make -s gui-dev-names AMB-T-ID="$id" | sed -n 's/^product_name=//p')
[ -n "$app" ] || die "タスク $id の dev アプリの名前を make gui-dev-names から読めませんでした"

leave 完了 "$(jq -n --arg a "$app" '{"dev アプリ": $a}')" \
    "$branch を CI でビルドし、VM に「${app}」を置きました：$(run_url "$run")"
