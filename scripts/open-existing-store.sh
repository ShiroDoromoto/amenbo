#!/usr/bin/env bash
# open-existing-store.sh — refuse to publish a build that cannot open the store people already have.
#
# What it guards:
#   Every other gate (make test / CI / GUI e2e) creates its store from scratch, so all of them are
#   blind to the one thing a release can break irreversibly: a store written by the *previous*
#   version.
#
#   So: take the binary this release actually ships (extracted from the built .pkg, not a local
#   `cargo build`), point it at a *copy* of the real app-data, and make it open that store and read
#   it back.
#
#   The question is not whether some migration step runs — it is the one underneath it: **can the
#   build we are about to ship open the store that is already out there?** A column whose type
#   changed, a table the read layer now needs — nothing in the suite sees those, because every other
#   store it opens was made by this same build. If any step
#   fails, the release stops here.
#
# It never touches the real store: everything happens in a clone under a throwaway AMENBO_HOME.
#
# Usage: scripts/open-existing-store.sh <pkg> [app-data-dir]
#   KEEP=1  keep the clone (and the extracted binary) for inspection
#
# Exit code 75 means the store could not be cloned, so the build was never tried on it. Every other
# failure ends with another non-zero code.
set -euo pipefail

PKG="${1:?usage: open-existing-store.sh <pkg> [app-data-dir]}"
PROD_HOME="${2:-$HOME/Library/Application Support/work.amenbo.amenbo}"

[ "$(uname -s)" = "Darwin" ] || { echo "✗ open-existing-store.sh is macOS-only (the release runs on the mac)"; exit 1; }
[ -f "$PKG" ] || { echo "✗ installer not found: ${PKG} (run 'make dist-gui-mac' first)"; exit 1; }

if [ ! -d "$PROD_HOME" ]; then
    echo "→ existing-store check: prod store $PROD_HOME is absent, so nothing to do (no store on this machine to open)"
    exit 0
fi

WORK="$(mktemp -d)"
# A folder that will not go is said, never failed on: the verdict is already decided by the time this
# runs, and under `set -e` a failing `rm` here would turn a ✓ into a non-zero exit.
cleanup() {
    if [ "${KEEP:-0}" = "1" ]; then
        echo "  (KEEP=1: left $WORK in place)"
    elif ! rm -rf "$WORK" 2>/dev/null; then
        echo "  (could not remove $WORK; it is left behind)"
    fi
}
trap cleanup EXIT

# The binary the users will get, not the one this checkout can build: the .pkg carries the CLI as a
# sidecar inside the .app (build-pkg-mac.sh). It is taken out as a bare binary, with no Amenbo.app
# left on the machine — why that matters is in extract-shipped-cli.sh.
echo "→ existing-store check: extract the shipped CLI from $PKG"
CLI="$WORK/amenbo"
"$(dirname "$0")/extract-shipped-cli.sh" "$PKG" "$CLI"

# Clone the real app-data. logs/ and the archives are not store state — they are large and nothing
# here reads them — but everything the store *is* comes across as-is: the point is to hand this build
# the exact shape that is out there.
#
# runs/ (the automations' run logs, the one directly under the app-data) is left out for the same
# reason and one more: it is gigabytes, so copying it takes minutes, and the running Amenbo deletes old
# runs meanwhile. rsync exits 23 on a file that vanishes under it, which stopped a healthy release.
CLONE="$WORK/home"
echo "→ clone the prod store: $PROD_HOME → $CLONE"
mkdir -p "$CLONE"
rsync -a --exclude 'logs/' --exclude 'backups/' --exclude '*.amenbo-backup' --exclude '/runs/' "$PROD_HOME/" "$CLONE/" || {
    echo "✗ could not clone the prod store (rsync exit code $?). The shipped build was not tried on it"
    exit 75
}

# AMENBO_UPDATE_CHECK=0: this must not reach the network, and its cache is not AMENBO_HOME-scoped, so
# a check here would write into the real one.
#
# AMENBO_VIEWER_SEND=0: the clone brings the real Viewer's settings and queue with it, so a carrier set
# off here would send to the real Viewer, and keep writing logs/viewer-send.log into the clone while it
# is being removed.
#
# --actor human, stated on every call rather than left to the caller: this asks whether *the build* can
# open the store people already have, which is the release operator's question, not an agent's. An AI's
# reach is its folder's binding, so running the readback as `ai` makes the verdict turn on where the
# release happened to be invoked from — a bound repo passes, an unbound worktree fails with
# `out_of_reach`, and the script reads that as a broken store and stops a healthy release. The gate
# must judge the store, not the caller's CWD. (Nothing of the store's content is seen either way: the
# readback's output goes to /dev/null.)
run() {
    AMENBO_HOME="$CLONE" AMENBO_UPDATE_CHECK=0 AMENBO_VIEWER_SEND=0 "$CLI" "$@" --actor human
}

# Every CLI command takes the **write-path** open (`Store::open()`), so these three already exercise
# the open that stamps `format_version` and the queries the read layer feeds on: `doctor` walks the
# whole store, `status` and `project list` go through the ordinary read model. A column whose type
# moved, a table the read layer now needs — any of that surfaces here.
echo "→ open the prod store with the shipped build and read it back (doctor / status / project list)"
for cmd in doctor status "project list"; do
    # shellcheck disable=SC2086  # intentionally unquoted so the argument splits
    run $cmd >/dev/null || {
        echo "✗ the shipped build cannot open / read back the prod store (amenbo $cmd). **Stop the release** (shipping it makes every user unable to launch — the same failure as 0.1.7)"
        exit 1
    }
done

echo "✓ existing-store check: the shipped build opens the store now out in the wild and reads it back"
