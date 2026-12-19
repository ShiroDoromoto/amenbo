#!/usr/bin/env bash
# stop-vm.sh — a script step: stop the verification VM once a release is through with it.
#
# It runs `devtool vm stop`, which leaves the VM running while somebody is using it and says so with
# exit code 3. It takes no input and has one way out, done, whatever came of it — stopped, not running,
# in use, or a stop that failed: the release is already out, and a VM left running is not a reason to
# call a person. The report says which it was.
#
# Amenbo starts a script step in no particular folder, so it moves to the checkout it sits in, which is
# where devtool reads the standing worktrees from.
set -euo pipefail

cd "$(dirname "$0")/../.."
# shellcheck source=scripts/automation/step-lib.sh
. scripts/automation/step-lib.sh

code=0
said=$(devtool vm stop 2>&1) || code=$?
echo "$said" >&2
last=$(tail -n 1 <<< "$said")

case "$code" in
    0) leave 完了 '{}' "検証用の VM は止まっています：$last" ;;
    3) leave 完了 '{}' "検証用の VM は使用中なので、止めませんでした：$last" ;;
    *) leave 完了 '{}' "検証用の VM を止められませんでした（devtool vm stop の終了コード ${code}）。動いたままなら、手で \`devtool vm stop\` を打ってください：$last" ;;
esac
