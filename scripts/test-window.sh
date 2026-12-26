#!/usr/bin/env bash
# Uses the window with real key and mouse events, in a hidden Knead with a home
# folder of its own. Needs a built Knead checkout.
# Usage: KNEAD_REPO=PATH scripts/test-window.sh [SCREENSHOT_DIR]
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
: "${KNEAD_REPO:?is the Knead checkout}"
export KNEAD_REPO BREADBIN=${BREADBIN:-$here/../target/debug/breadbin}
unset KNEAD_SHELL
export KNEAD_LOCKER=/bin/true
exec "$KNEAD_REPO/scripts/hidden.sh" "$here/window.py" "$@"
