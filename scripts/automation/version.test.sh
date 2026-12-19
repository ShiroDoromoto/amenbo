#!/usr/bin/env bash
# version.test.sh — exercise collect-version-evidence.sh and bump-version.sh, the steps that settle a
# release's version, without reaching GitHub or resolving a crate.
#
# Each case builds a checkout of its own, released at 1.2.3, with a bare repository beside it as origin, so
# `git` is the real one and nothing leaves the machine. Stand-in `gh`, `cargo` and `make` come first on
# PATH: `gh` answers the latest release, and the other two touch the lock files they re-resolve.
#
# Usage: scripts/automation/version.test.sh
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
export GIT_AUTHOR_NAME=Alice GIT_AUTHOR_EMAIL=alice@example.com
export GIT_COMMITTER_NAME=Alice GIT_COMMITTER_EMAIL=alice@example.com

mkdir "$work/bin"
printf '#!/usr/bin/env bash\necho v1.2.3\n' > "$work/bin/gh"
printf '#!/usr/bin/env bash\necho moved >> Cargo.lock\n' > "$work/bin/cargo"
cat > "$work/bin/make" <<'EOF'
#!/usr/bin/env bash
echo moved >> app/src-tauri/Cargo.lock
echo moved >> verification/Cargo.lock
[ ! -f "$STUB/stray" ] || echo moved >> README.md
EOF
chmod +x "$work/bin/"*

failed=0
fail() { echo "FAIL $name: $*"; sed 's/^/     | /' "$STUB/err" "$STUB/output.json" 2>/dev/null; failed=1; }

# write_version <version> — the version in the three files that carry it.
write_version() {
    printf '[workspace]\nmembers = []\n\n[workspace.package]\nversion = "%s"\n\n[workspace.dependencies]\nserde = { version = "1.2.3" }\n' "$1" > "$repo/Cargo.toml"
    printf '[package]\nname = "app"\nversion = "%s"\n' "$1" > "$repo/app/src-tauri/Cargo.toml"
    printf '{\n  "productName": "app",\n  "version": "%s",\n  "identifier": "app"\n}\n' "$1" > "$repo/app/src-tauri/tauri.conf.json"
}

# write_format <n> — migration steps up to store format n.
write_format() {
    printf '    Step {\n        to: %s,\n    },\n' 8 "$1" > "$repo/crates/amenbo-core/src/store_engine/migrate.rs"
}

commit() { git -C "$repo" add -A; git -C "$repo" commit -qm "$1"; }

# new_case <name> — a checkout released at 1.2.3, on a task branch with nothing on it yet.
new_case() {
    name="$1"
    STUB=$(mktemp -d "$work/case.XXXXXX")
    export STUB
    repo="$STUB/repo"
    git init -q --bare -b main "$STUB/origin.git"
    git init -q -b main "$repo"
    mkdir -p "$repo/app/src-tauri" "$repo/verification" "$repo/crates/amenbo-core/src/store_engine" "$repo/crates/amenbo-cli/src"
    write_version 1.2.3
    touch "$repo/README.md" "$repo/Cargo.lock" "$repo/app/src-tauri/Cargo.lock" "$repo/verification/Cargo.lock"
    write_format 9
    echo agent > "$repo/crates/amenbo-core/src/agent.rs"
    echo config > "$repo/crates/amenbo-core/src/config.rs"
    echo cli > "$repo/crates/amenbo-cli/src/cli.rs"
    commit first
    git -C "$repo" remote add origin "$STUB/origin.git"
    git -C "$repo" tag v1.2.3
    git -C "$repo" push -q origin main v1.2.3
    git -C "$repo" switch -q -c task/7
}

# step <script> [<size>] — run a step on the checkout, as Amenbo runs a script step.
step() {
    jq -n --arg w "$repo" --arg s "${2:-}" '{version: 1, ins: {worktree: $w, "上げ幅": $s}}' > "$STUB/input.json"
    set +e
    PATH="$work/bin:$PATH" AMENBO_CI_REPO=example/repo AMENBO_INPUT="$STUB/input.json" \
        AMENBO_OUTPUT="$STUB/output.json" "$here/$1" > /dev/null 2> "$STUB/err"
    set -e
}

# expect <way out> [<output> <value>] — the way out output.json names, and one of its outs.
expect() {
    local way out
    way=$(jq -r .exit "$STUB/output.json")
    [ "$way" = "$1" ] || { fail "left through \"$way\" (want \"$1\")"; return; }
    if [ -n "${2:-}" ]; then
        out=$(jq -r --arg k "$2" '.outs[$k] // empty' "$STUB/output.json")
        [ "$out" = "$3" ] || { fail "handed on $2 \"$out\" (want \"$3\")"; return; }
    fi
    echo "ok   $name"
}

new_case "evidence: a store format that changed is MAJOR, with nothing left to judge"
write_format 10
commit "a new format"
step collect-version-evidence.sh
expect ストアの形式が変わった 上げ幅 MAJOR

new_case "evidence: otherwise the commits and the diffs are written out"
echo "cli, changed" > "$repo/crates/amenbo-cli/src/cli.rs"
commit "a flag renamed"
step collect-version-evidence.sh
grep -qF "a flag renamed" "$STUB/版の材料.md" || fail "the evidence lacks the commit"
grep -qF "+cli, changed" "$STUB/版の材料.md" || fail "the evidence lacks the diff"
expect 完了 材料 版の材料.md

new_case "evidence: a file it reads that is gone stops it"
git -C "$repo" rm -q crates/amenbo-core/src/config.rs
commit "config moved"
step collect-version-evidence.sh
expect "*"

for want in "MAJOR 2.0.0" "MINOR 1.3.0" "PATCH 1.2.4"; do
    new_case "bump: ${want% *} is committed as ${want#* }, with the lock files"
    step bump-version.sh "${want% *}"
    [ "$(git -C "$repo" show --name-only --format= HEAD | grep -c .)" = 6 ] || fail "the commit does not hold the six files"
    grep -qF 'serde = { version = "1.2.3" }' "$repo/Cargo.toml" || fail "a dependency's version was rewritten"
    [ -z "$(git -C "$repo" status --porcelain)" ] || fail "something was left uncommitted"
    expect 完了 版 "${want#* }"
done

new_case "bump: a version main already carries is kept, with nothing committed"
write_version 2.0.0
commit "chore: bump version to 2.0.0"
git -C "$repo" push -q origin task/7:main
step bump-version.sh MINOR
expect 既に上がっている 版 2.0.0

new_case "bump: a version main carries that is too low for the size is raised again"
write_version 1.2.4
commit "chore: bump version to 1.2.4"
git -C "$repo" push -q origin task/7:main
step bump-version.sh MAJOR
expect 完了 版 2.0.0

new_case "bump: a version this branch already carries is not raised twice"
step bump-version.sh MINOR
step bump-version.sh MINOR
expect 完了 版 1.3.0

new_case "bump: anything but the three sizes is turned down"
step bump-version.sh 2.0.0
expect "*"

new_case "bump: a file that has nothing to do with the version stops it"
touch "$STUB/stray"
step bump-version.sh PATCH
expect "*"

exit "$failed"
