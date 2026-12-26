#!/usr/bin/env bash
# clean-devgui-vm.sh — a script step: take the task's own dev GUI out of the verification VM and stop
# the VM, and with --delete-branch, take the task branch off origin too.
#
# The instance goes by `devtool devgui rm --vm`; a VM that is not running holds no instance, so that is
# taken as nothing to remove. `devtool vm stop` runs either way, since it is also what takes back this
# run's record of using the VM. It leaves the VM running while somebody else is using it. Whatever came
# of it the step goes on, and the report says which it was.
#
# The branch goes only when the step is placed with --delete-branch, which is for a branch pushed only
# to be built: a branch with an open pull request is left where it is, and the step stops, since that
# branch is still on its way to main. The task's number is read off the branch, `task/<number>`.
#
# The step names its ways out in Japanese, so the name below is the one written in the code. It has one
# way out, done. Input, from AMENBO_INPUT's `ins`: the worktree's folder (required).
#
# Usage, as the step's command: clean-devgui-vm.sh [--delete-branch]
#
# The way out is decided by output.json, never by this script's exit code. Anything it cannot read or
# do ends it by its error way out, with the reason as its report.
set -euo pipefail

cd "$(dirname "$0")/../.."
# shellcheck source=scripts/automation/step-lib.sh
. scripts/automation/step-lib.sh

delete_branch=""
case "${1:-}" in
    "") ;;
    --delete-branch) delete_branch=yes ;;
    *) die "知らない引数です：\"$1\"（使えるのは --delete-branch だけです）" ;;
esac

worktree=$(input worktree)
[ -n "$worktree" ] && [ -d "$worktree" ] || die "入力に worktree のフォルダがありません：\"$worktree\""
cd "$worktree"

branch=$(git branch --show-current)
[[ "$branch" =~ ^task/([0-9]+)$ ]] || die "worktree $worktree のブランチ \"$branch\" は task/<番号> ではありません"
id="${BASH_REMATCH[1]}"

said=()
if err=$(devtool devgui rm "$id" --vm 2>&1); then
    said+=("VM からタスク $id の dev アプリを片付けました")
elif grep -qF "is not running" <<< "$err"; then
    said+=("VM が動いていないので、片付ける dev アプリはありませんでした")
else
    echo "$err" >&2
    die "devtool devgui rm $id --vm が失敗しました：$(tail -n 1 <<< "$err")"
fi

code=0
stop=$(devtool vm stop 2>&1) || code=$?
echo "$stop" >&2
last=$(tail -n 1 <<< "$stop")
case "$code" in
    0) said+=("検証用の VM は止まっています：$last") ;;
    3) said+=("検証用の VM は使用中なので、止めませんでした：$last") ;;
    *) said+=("検証用の VM を止められませんでした（devtool vm stop の終了コード ${code}）。動いたままなら、手で \`devtool vm stop\` を打ってください：$last") ;;
esac

if [ -n "$delete_branch" ]; then
    if git ls-remote --exit-code --heads origin "$branch" > /dev/null 2>&1; then
        resolve_repo
        state=$(gh pr view "$branch" -R "$repo" --json state --jq .state 2>/dev/null) || state=""
        [ "$state" != OPEN ] || die "$branch にはプルリクエストが開いているので、origin のブランチを消しません"
        git push -q origin --delete "$branch" || die "origin の $branch を消せませんでした"
        said+=("origin の $branch を消しました")
    else
        said+=("origin に $branch はありませんでした")
    fi
fi

leave 完了 '{}' "$(IFS='。'; echo "${said[*]}")"
