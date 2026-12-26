#!/usr/bin/env bash
# Tests full, separate and read-only disks. They are small, kept in memory, and
# only exist inside this script.
set -euo pipefail
cd "$(dirname "$0")/.."
test=$(cargo test --locked -p breadbin-core --test disks --no-run --message-format=json |
    python3 -c 'import json,sys
for line in sys.stdin:
    made = json.loads(line)
    if made.get("executable") and made["target"]["name"] == "disks": print(made["executable"])')
[ -x "$test" ]
# Root only in here, or real root where that is not allowed, as on GitHub.
alone=(unshare --map-root-user --mount)
"${alone[@]}" mount -t tmpfs none /mnt 2>/dev/null || alone=(sudo unshare --mount)
"${alone[@]}" bash -euc '
    top=$(mktemp -d)
    trap "umount -R \"$top\"; rmdir \"$top\"" EXIT
    mount -t tmpfs none "$top"
    mkdir "$top"/{big,small,other,fixed,around}
    mount -t tmpfs -o size=64m none "$top/big"
    mount -t tmpfs -o size=4m none "$top/small"
    mount -t tmpfs -o size=4m none "$top/other"
    mount -t tmpfs -o size=4m none "$top/fixed"
    printf cd > "$top/fixed/cd"
    mount -o remount,bind,ro "$top/fixed"
    mkdir "$top/around/disk"
    mount -t tmpfs -o size=4m none "$top/around/disk"
    printf keep > "$top/around/disk/keep"
    BREADBIN_DISKS=$top "$1" --ignored --test-threads=1
' _ "$test"
