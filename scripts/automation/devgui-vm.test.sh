#!/usr/bin/env bash
# devgui-vm.test.sh — exercise install-devgui-vm.sh, clean-devgui-vm.sh and stop-vm.sh, the steps that put
# a task's dev GUI in the verification VM, take it out again and stop the VM, without reaching GitHub or the VM.
#
# Each case builds a worktree of its own on a task branch, with a bare repository beside it as origin,
# so `git` is the real one and nothing leaves the machine. The scripts and step-lib.sh are copied
# into a checkout of their own, with a stand-in watch-ci.sh, and stand-in `gh`, `devtool` and `make`
# come first on PATH. They answer from files in $STUB and write every call they get to $STUB/calls,
# which is what a case reads.
#
# Usage: scripts/automation/devgui-vm.test.sh
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
export GIT_AUTHOR_NAME=Alice GIT_AUTHOR_EMAIL=alice@example.com
export GIT_COMMITTER_NAME=Alice GIT_COMMITTER_EMAIL=alice@example.com
export AMENBO_CI_REPO=example/repo AMENBO_DEVGUI_FIND_TRIES=2 AMENBO_DEVGUI_FIND_SECONDS=0
export AMENBO_DEVGUI_RERUN_SECONDS=0

branch=task/7

mkdir "$work/bin"
# build-result: how the attempt the build is on ended — its line of $STUB/results, the last line
# standing for every attempt past it: `green`, `no-runner`, `failed` or `replaced`.
cat > "$work/bin/build-result" <<'EOF'
#!/usr/bin/env bash
head -n "$(cat "$STUB/attempt")" "$STUB/results" | tail -n 1
EOF
# gh: the dispatched runs from $STUB/runs.json, and from $STUB/runs-later.json once they were listed if
# it is there; the branch's pull request state from $STUB/pr-state (none when it is missing); the
# build's jobs and their annotations as build-result says. A re-run starts the next attempt at once.
cat > "$work/bin/gh" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
echo "gh $*" >> "$STUB/calls"
case "$1 $2" in
    "workflow run") ;;
    "run list")
        cat "$STUB/runs.json"
        [ ! -f "$STUB/runs-later.json" ] || mv "$STUB/runs-later.json" "$STUB/runs.json"
        ;;
    "run rerun") echo $(($(cat "$STUB/attempt") + 1)) > "$STUB/attempt" ;;
    "run view")
        [ "${*: -1}" != --log-failed ] || { echo "the failed log"; exit 0; }
        case "$(build-result)" in
            green) run=success job=success ;;
            no-runner) run=failure job=cancelled ;;
            failed) run=failure job=failure ;;
            replaced) run=cancelled job=cancelled ;;
        esac
        jq -n --argjson attempt "$(cat "$STUB/attempt")" --arg run "$run" --arg job "$job" \
            '{attempt: $attempt, status: "completed", conclusion: $run,
              jobs: [{databaseId: 70, name: "dev GUI", conclusion: $job}]}' | jq -r "${*: -1}"
        ;;
    "api repos/example/repo/check-runs/70/annotations")
        case "$(build-result)" in
            no-runner) message="The job was not acquired by Runner of type hosted even after multiple attempts" ;;
            replaced) message="The operation was canceled." ;;
            *) message="Process completed with exit code 2." ;;
        esac
        jq -n --arg m "$message" '[{message: $m}]' | jq -r "${*: -1}"
        ;;
    "pr view")
        [ -f "$STUB/pr-state" ] || { echo "no pull requests found" >&2; exit 1; }
        cat "$STUB/pr-state"
        ;;
    *) echo "gh stand-in: no answer for: $*" >&2; exit 1 ;;
esac
EOF
# devtool: `devgui rm --vm` answers as $STUB/vm says (`down` for a VM not running), and `vm stop` ends with
# the exit code in $STUB/vm-stop.
cat > "$work/bin/devtool" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
echo "devtool $*" >> "$STUB/calls"
if [ "$1 $2" = "devgui rm" ] && [ "$(cat "$STUB/vm" 2>/dev/null)" = down ]; then
    echo "devtool: amenbo-vm is not running — \`devtool vm up\` raises it" >&2
    exit 1
fi
if [ "$1 $2" = "vm stop" ]; then
    echo "devtool: what vm stop said" >&2
    exit "$(cat "$STUB/vm-stop")"
fi
EOF
cat > "$work/bin/make" <<'EOF'
#!/usr/bin/env bash
echo "make $*" >> "$STUB/calls"
echo "app_name=amenbo-dev-7"
echo "product_name=amenbo (dev 7)"
EOF
chmod +x "$work/bin/build-result" "$work/bin/gh" "$work/bin/devtool" "$work/bin/make"

failed=0
fail() { echo "FAIL $name: $*"; sed 's/^/     | /' "$STUB/calls" "$STUB/err" "$STUB/output.json" 2>/dev/null; failed=1; }

new_case() {
    name="$1"
    STUB=$(mktemp -d "$work/case.XXXXXX")
    export STUB
    mkdir -p "$STUB/tools/scripts/automation"
    cp "$here/install-devgui-vm.sh" "$here/clean-devgui-vm.sh" "$here/stop-vm.sh" "$here/step-lib.sh" "$STUB/tools/scripts/automation/"
    cat > "$STUB/tools/scripts/watch-ci.sh" <<'EOF'
#!/usr/bin/env bash
echo "watch-ci $*" >> "$STUB/calls"
[ "$(build-result)" = green ]
EOF
    chmod +x "$STUB/tools/scripts/watch-ci.sh"
    git init -q --bare -b main "$STUB/origin.git"
    git init -q -b main "$STUB/repo"
    git -C "$STUB/repo" commit -q --allow-empty -m first
    git -C "$STUB/repo" remote add origin "$STUB/origin.git"
    git -C "$STUB/repo" push -q -u origin main
    git -C "$STUB/repo" switch -q -c "$branch"
    git -C "$STUB/repo" commit -q --allow-empty -m "the task's change"
    jq -n --arg w "$STUB/repo" '{version: 1, ins: {worktree: $w}}' > "$STUB/input.json"
    echo '[]' > "$STUB/runs.json"
    echo 1 > "$STUB/attempt"
    echo green > "$STUB/results"
    echo 0 > "$STUB/vm-stop"
    : > "$STUB/calls"
}

# runs <json> — the dispatched runs `gh run list` answers with.
runs() { echo "$1" > "$STUB/runs.json"; }

# results <result>… — how each attempt of the build ends, in order.
results() { printf '%s\n' "$@" > "$STUB/results"; }

# reran <n> — the build was re-run n times, and the step's report says so when it did not end done.
reran() {
    local n
    n=$(grep -cF "gh run rerun 10 -R example/repo --failed" "$STUB/calls" || true)
    [ "$n" = "$1" ] || fail "the build was re-run $n time(s) (want $1)"
    [ "$(jq -r .exit "$STUB/output.json")" = 完了 ] ||
        grep -qF "再実行 $1 回" <<< "$(jq -r .report "$STUB/output.json")" || fail "the report does not say it was re-run $1 time(s)"
}

step() {
    local script="$1"; shift
    set +e
    PATH="$work/bin:$PATH" AMENBO_INPUT="$STUB/input.json" AMENBO_OUTPUT="$STUB/output.json" \
        "$STUB/tools/scripts/automation/$script" "$@" > /dev/null 2> "$STUB/err"
    set -e
}

# expect <way out> — the way out output.json names.
expect() {
    local way
    way=$(jq -r .exit "$STUB/output.json")
    [ "$way" = "$1" ] || { fail "left through \"$way\" (want \"$1\")"; return; }
    echo "ok   $name"
}

called() { grep -qF -- "$1" "$STUB/calls"; }
on_origin() { git -C "$STUB/origin.git" rev-parse --verify -q "refs/heads/$branch" || true; }
head_of() { git -C "$STUB/repo" rev-parse HEAD; }

future=2999-01-01T00:00:00Z

new_case "install: pushed, its own run found among another task's, installed and named"
runs "[{\"databaseId\": 11, \"createdAt\": \"$future\", \"displayTitle\": \"dev GUI for task 8 (task/8)\"},
       {\"databaseId\": 10, \"createdAt\": \"$future\", \"displayTitle\": \"dev GUI for task 7 ($branch)\"}]"
step install-devgui-vm.sh
[ "$(on_origin)" = "$(head_of)" ] || fail "origin's $branch is not the worktree's head"
called "gh workflow run devgui-build-manual.yml -R example/repo --ref main -f task=7" || fail "the build was not dispatched"
called "watch-ci run 10" || fail "run 10 was not watched"
called "devtool devgui install 7 --vm --from-run 10" || fail "run 10's bundle was not installed"
[ "$(jq -r '.outs["dev アプリ"]' "$STUB/output.json")" = "amenbo (dev 7)" ] || fail "the app's name was not handed on"
expect 完了

new_case "install: a run of the same task from before the dispatch is not taken"
runs "[{\"databaseId\": 9, \"createdAt\": \"2000-01-01T00:00:00Z\", \"displayTitle\": \"dev GUI for task 7 ($branch)\"}]"
step install-devgui-vm.sh
! called "devtool devgui install" || fail "an old run was installed"
expect "*"

own_run="{\"databaseId\": 10, \"createdAt\": \"$future\", \"displayTitle\": \"dev GUI for task 7 ($branch)\"}"

new_case "install: a build no runner took is re-run, and installed once green"
runs "[$own_run]"
results no-runner no-runner green
step install-devgui-vm.sh
reran 2
called "devtool devgui install 7 --vm --from-run 10" || fail "run 10's bundle was not installed"
expect 完了

new_case "install: a build no runner takes is given up after five re-runs"
runs "[$own_run]"
results no-runner
step install-devgui-vm.sh
reran 5
! called "devtool devgui install" || fail "a build that never ran was installed"
expect "*"

new_case "install: a build that failed is not re-run"
runs "[$own_run]"
results failed
step install-devgui-vm.sh
reran 0
! called "devtool devgui install" || fail "a failed build was installed"
expect "*"

new_case "install: a build cancelled by a newer one is not re-run"
runs "[$own_run]"
results replaced
step install-devgui-vm.sh
reran 0
! called "devtool devgui install" || fail "a cancelled build was installed"
expect "*"

new_case "install: a build no runner took is not re-run once a newer one for the task stands"
runs "[$own_run]"
echo "[$own_run, {\"databaseId\": 12, \"createdAt\": \"2999-01-02T00:00:00Z\", \"displayTitle\": \"dev GUI for task 7 ($branch)\"}]" \
    > "$STUB/runs-later.json"
results no-runner
step install-devgui-vm.sh
reran 0
expect "*"

new_case "install: changes not committed stop it before anything is pushed"
touch "$STUB/repo/loose"
step install-devgui-vm.sh
[ -z "$(on_origin)" ] || fail "$branch was pushed"
! called "gh workflow run" || fail "the build was dispatched"
expect "*"

new_case "clean: the instance removed, the branch left without --delete-branch"
git -C "$STUB/repo" push -q -u origin "$branch"
step clean-devgui-vm.sh
called "devtool devgui rm 7 --vm" || fail "the instance was not removed"
[ -n "$(on_origin)" ] || fail "$branch was deleted"
expect 完了

new_case "clean: with --delete-branch, the branch deleted off origin"
git -C "$STUB/repo" push -q -u origin "$branch"
step clean-devgui-vm.sh --delete-branch
[ -z "$(on_origin)" ] || fail "$branch is still on origin"
expect 完了

new_case "clean: a VM not running is nothing to remove"
echo down > "$STUB/vm"
step clean-devgui-vm.sh --delete-branch
called "devtool vm stop" || fail "devtool vm stop was not run"
expect 完了

new_case "clean: a branch with an open pull request is not deleted"
git -C "$STUB/repo" push -q -u origin "$branch"
echo OPEN > "$STUB/pr-state"
step clean-devgui-vm.sh --delete-branch
[ -n "$(on_origin)" ] || fail "$branch was deleted"
expect "*"

for ended in "0 止まっています" "3 使用中なので" "1 止められませんでした"; do
    new_case "clean: vm stop ending ${ended%% *} after the instance is removed is reported, and the step is done"
    echo "${ended%% *}" > "$STUB/vm-stop"
    step clean-devgui-vm.sh
    [ "$(grep '^devtool ' "$STUB/calls")" = "devtool devgui rm 7 --vm"$'\n'"devtool vm stop" ] || fail "the VM was not stopped after the instance was removed"
    grep -qF "${ended#* }" <<< "$(jq -r .report "$STUB/output.json")" || fail "the report does not say ${ended#* }"
    expect 完了
done

# Each way `vm stop` can end leaves by the same way out, and only the report tells them apart.
for ended in "0 止まっています" "3 使用中なので" "1 止められませんでした"; do
    new_case "stop: vm stop ending ${ended%% *} is reported, and the release goes on"
    echo "${ended%% *}" > "$STUB/vm-stop"
    step stop-vm.sh
    called "devtool vm stop" || fail "devtool vm stop was not run"
    grep -qF "${ended#* }" <<< "$(jq -r .report "$STUB/output.json")" || fail "the report does not say ${ended#* }"
    expect 完了
done

exit "$failed"
