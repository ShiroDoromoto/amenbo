#!/usr/bin/env bash
# find-stuck-dependabot.test.sh — exercise find-stuck-dependabot.sh, the trigger's script that files a
# task for Dependabot's pull requests left red, without reaching GitHub or Amenbo.
#
# A stand-in `gh` and `amenbo` come first on PATH. They answer from files in $STUB and write every call
# they get to $STUB/calls. A case reads the output.json the script wrote, and its exit code.
#
# Usage: scripts/automation/find-stuck-dependabot.test.sh
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

repo=example/repo
LINKED=$(cd "$here/../.." && pwd -P)
export LINKED

mkdir "$work/bin"
# gh: the open pull requests from $STUB/prs.json (a failed call when it is missing), the required
# checks of pull request N from $STUB/checks-N.json, exiting 1 when one of them failed, as gh does, and
# the time of its head commit from $STUB/head-N (a failed call when it is missing).
cat > "$work/bin/gh" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
echo "gh $*" >> "$STUB/calls"
case "$1 $2" in
    "pr list")
        [ -f "$STUB/prs.json" ] || { echo "HTTP 502: Bad Gateway" >&2; exit 1; }
        cat "$STUB/prs.json"
        ;;
    "pr checks")
        f="$STUB/checks-$3.json"
        [ -f "$f" ] || { echo "no required checks reported on the 'dependabot/x' branch"; exit 1; }
        cat "$f"
        if jq -e 'any(.[]; .bucket == "fail" or .bucket == "cancel")' "$f" > /dev/null; then exit 1; fi
        ;;
    "pr view")
        [ -f "$STUB/head-$3" ] || { echo "HTTP 502: Bad Gateway" >&2; exit 1; }
        cat "$STUB/head-$3"
        ;;
    *) echo "gh stand-in: no answer for: $*" >&2; exit 1 ;;
esac
EOF
# amenbo: the tasks not done from $STUB/tasks.json, refused outside the checkout, as amenbo refuses a
# folder not linked to a project.
cat > "$work/bin/amenbo" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
echo "amenbo $*" >> "$STUB/calls"
case "$1 $2" in
    "task list")
        [ "$(pwd -P)" = "$LINKED" ] || { echo "no_pointer: $(pwd -P)" >&2; exit 1; }
        cat "$STUB/tasks.json"
        ;;
    *) echo "amenbo stand-in: no answer for: $*" >&2; exit 1 ;;
esac
EOF
chmod +x "$work/bin/gh" "$work/bin/amenbo"

failed=0
fail() { echo "FAIL $name: $*"; sed 's/^/     | /' "$STUB/calls" "$STUB/err" "$STUB/output.json" 2>/dev/null; failed=1; }

long_ago=2026-01-01T00:00:00Z
just_now=$(date -u +%Y-%m-%dT%H:%M:%SZ)

new_case() {
    name="$1"
    STUB=$(mktemp -d "$work/case.XXXXXX")
    export STUB
    echo '[]' > "$STUB/prs.json"
    echo '{"tasks": []}' > "$STUB/tasks.json"
    : > "$STUB/calls"
}

# pr <number> — an open Dependabot pull request.
pr() {
    jq --argjson n "$1" '. + [{number: $n, url: "https://github.com/example/repo/pull/\($n)"}]' \
        "$STUB/prs.json" > "$STUB/prs.next"
    mv "$STUB/prs.next" "$STUB/prs.json"
}

# check <number> <name> <bucket> <completedAt> — a required check of that pull request.
check() {
    local f="$STUB/checks-$1.json"
    [ -f "$f" ] || echo '[]' > "$f"
    jq --arg n "$2" --arg b "$3" --arg t "$4" \
        '. + [{name: $n, bucket: $b, completedAt: $t, link: "https://github.com/example/repo/actions/runs/9/job/1"}]' \
        "$f" > "$f.next"
    mv "$f.next" "$f"
}

# head <number> <committedDate> — the time of that pull request's head commit.
head() {
    echo "$2" > "$STUB/head-$1"
}

# task <title> — a task not done.
task() {
    jq --arg t "$1" '.tasks += [{ref: "AMB-T-1", title: $t}]' "$STUB/tasks.json" > "$STUB/tasks.next"
    mv "$STUB/tasks.next" "$STUB/tasks.json"
}

# run — the script, as a trigger runs it: from a folder that is not the checkout, with the repository
# and 60 minutes as its arguments.
run() {
    code=0
    (cd "$STUB" && PATH="$work/bin:$PATH" AMENBO_OUTPUT="$STUB/output.json" \
        "$here/find-stuck-dependabot.sh" "$repo" 60 > /dev/null 2> "$STUB/err") || code=$?
}

# expect_none — ran to the end and said not to start.
expect_none() {
    [ "$code" = 0 ] || { fail "exit code $code (want 0)"; return; }
    [ "$(jq -c . "$STUB/output.json")" = '{"version":2,"start":false}' ] || { fail "output.json is not start:false"; return; }
    echo "ok   $name"
}

# expect_task <title> <notes> — ran to the end and handed on that task.
expect_task() {
    [ "$code" = 0 ] || { fail "exit code $code (want 0)"; return; }
    jq -e '.version == 2 and .start == true' "$STUB/output.json" > /dev/null || { fail "output.json does not start"; return; }
    [ "$(jq -r .title "$STUB/output.json")" = "$1" ] || { fail "title is not \"$1\""; return; }
    [ "$(jq -r .notes "$STUB/output.json")" = "$2" ] || { fail "notes are not:"$'\n'"$2"; return; }
    echo "ok   $name"
}

new_case "no pull request red: start false"
pr 10
check 10 "ci / all green" pass "$long_ago"
run
expect_none

new_case "red only a moment ago, or with no checks reported on a new head: start false"
pr 11
check 11 "ci / all green" fail "$just_now"
pr 12
head 12 "$just_now"
run
expect_none
grep -qF "amenbo" "$STUB/calls" && fail "the tasks were read with nothing to file"

new_case "two red for long enough: one task naming both"
pr 21
check 21 "ci / all green" fail "$long_ago"
pr 22
check 22 "ci / all green" cancel "$long_ago"
pr 23
check 23 "ci / all green" pass "$long_ago"
run
expect_task "CI が落ちたか走らないまま止まっている Dependabot のプルリクエストを直す（#21、#22）" \
"## #21

- URL: https://github.com/example/repo/pull/21
- 落ちたチェック: ci / all green（fail）、落ちた時刻: ${long_ago}、https://github.com/example/repo/actions/runs/9/job/1

## #22

- URL: https://github.com/example/repo/pull/22
- 落ちたチェック: ci / all green（cancel）、落ちた時刻: ${long_ago}、https://github.com/example/repo/actions/runs/9/job/1"

new_case "a task not done already names one: only the other filed"
pr 31
check 31 "ci / all green" fail "$long_ago"
pr 3
check 3 "ci / all green" fail "$long_ago"
task "CI が落ちたか走らないまま止まっている Dependabot のプルリクエストを直す（#31）"
run
expect_task "CI が落ちたか走らないまま止まっている Dependabot のプルリクエストを直す（#3）" \
"## #3

- URL: https://github.com/example/repo/pull/3
- 落ちたチェック: ci / all green（fail）、落ちた時刻: ${long_ago}、https://github.com/example/repo/actions/runs/9/job/1"
grep -qF -- "amenbo task list --filter done:false --json --actor ai" "$STUB/calls" || fail "the tasks not done were not read"

new_case "every one red already named in a task not done: start false"
pr 41
check 41 "ci / all green" fail "$long_ago"
task "CI が落ちたか走らないまま止まっている Dependabot のプルリクエストを直す（#40、#41）"
run
expect_none

new_case "no checks reported on a head made long ago: filed with the head's time, beside one red"
pr 51
head 51 "$long_ago"
pr 52
check 52 "ci / all green" fail "$long_ago"
run
expect_task "CI が落ちたか走らないまま止まっている Dependabot のプルリクエストを直す（#51、#52）" \
"## #51

- URL: https://github.com/example/repo/pull/51
- 必須チェックが一つも報告されていない。head のコミット時刻: ${long_ago}

## #52

- URL: https://github.com/example/repo/pull/52
- 落ちたチェック: ci / all green（fail）、落ちた時刻: ${long_ago}、https://github.com/example/repo/actions/runs/9/job/1"

new_case "the head of one with no checks cannot be read: exit code not 0, nothing written"
pr 61
run
if [ "$code" = 0 ]; then fail "exit code 0"
elif [ -e "$STUB/output.json" ]; then fail "output.json was written"
else echo "ok   $name"; fi

new_case "gh fails: exit code not 0, nothing written"
rm "$STUB/prs.json"
run
if [ "$code" = 0 ]; then fail "exit code 0"
elif [ -e "$STUB/output.json" ]; then fail "output.json was written"
else echo "ok   $name"; fi

exit "$failed"
