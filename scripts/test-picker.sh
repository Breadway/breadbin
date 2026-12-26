#!/usr/bin/env bash
# Chooses files for other programs through the real xdg-desktop-portal, in a
# hidden Knead with a home folder and a bus of its own.
# Usage: KNEAD_REPO=PATH scripts/test-picker.sh [SCREENSHOT_DIR]
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
: "${KNEAD_REPO:?is the Knead checkout}"
export KNEAD_REPO BREADBIN=${BREADBIN:-$here/../target/debug/breadbin}
BREADBIN=$(realpath "$BREADBIN")
unset KNEAD_SHELL
export KNEAD_LOCKER=/bin/true
exec "$KNEAD_REPO/scripts/hidden.sh" "$here/picker.sh" "$@"
