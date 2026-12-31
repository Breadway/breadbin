#!/usr/bin/env bash
# Replaces an installed breadbin under a running portal, then opens a picker.
# Uses only a private D-Bus session and a headless Sway display.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/.." && pwd)
BREADBIN=${BREADBIN:-$root/target/debug/breadbin}
if [ ! -x "$BREADBIN" ]; then
    echo "no breadbin at $BREADBIN: build it or set BREADBIN" >&2
    exit 2
fi
portal_bin=${XDG_DESKTOP_PORTAL:-$(command -v xdg-desktop-portal || true)}
for candidate in /usr/lib/xdg-desktop-portal /usr/libexec/xdg-desktop-portal; do
    if [ -z "$portal_bin" ] && [ -x "$candidate" ]; then portal_bin=$candidate; fi
done
if [ -z "$portal_bin" ] || [ ! -x "$portal_bin" ]; then
    echo "xdg-desktop-portal is not installed" >&2
    exit 2
fi
permission_store=$(command -v xdg-permission-store || true)
for candidate in /usr/lib/xdg-permission-store /usr/libexec/xdg-permission-store; do
    if [ -z "$permission_store" ] && [ -x "$candidate" ]; then permission_store=$candidate; fi
done
if ! command -v sway >/dev/null || ! command -v dbus-run-session >/dev/null; then
    echo "sway and dbus-run-session are needed for this test" >&2
    exit 2
fi

work=$(mktemp -d "${TMPDIR:-/tmp}/breadbin-portal.XXXXXX")
mkdir -m 700 "$work/display" "$work/runtime" "$work/home"
pids=()
cleanup() {
    for ((i=${#pids[@]}-1; i>=0; i--)); do kill "${pids[i]}" 2>/dev/null || true; done
    wait 2>/dev/null || true
    rm -rf "$work"
}
trap cleanup EXIT

unset WAYLAND_DISPLAY DISPLAY SWAYSOCK DBUS_SESSION_BUS_ADDRESS HYPRLAND_INSTANCE_SIGNATURE
cat > "$work/sway.conf" <<'CONF'
xwayland disable
output HEADLESS-1 resolution 1280x800
default_border none
CONF
renderer=pixman
drm=""
if [ -e /dev/dri/renderD128 ]; then renderer=gles2; drm=/dev/dri/renderD128; fi
env XDG_RUNTIME_DIR="$work/display" WLR_BACKENDS=headless WLR_RENDERER="$renderer" \
    ${drm:+WLR_RENDER_DRM_DEVICE="$drm"} WLR_LIBINPUT_NO_DEVICES=1 \
    sway -c "$work/sway.conf" > "$work/sway.log" 2>&1 &
pids+=($!)
for _ in $(seq 100); do
    [ -S "$work/display/wayland-1" ] && break
    sleep 0.05
done
if [ ! -S "$work/display/wayland-1" ]; then
    cat "$work/sway.log" >&2
    exit 1
fi
sway_sock=$(find "$work/display" -maxdepth 1 -name 'sway-ipc.*.sock' -print -quit)
if [ -z "$sway_sock" ]; then
    echo "sway did not create an IPC socket" >&2
    exit 1
fi

mkdir -p "$work/install"
cp "$BREADBIN" "$work/install/breadbin"
export HOME="$work/home"
export XDG_RUNTIME_DIR="$work/runtime"
export XDG_CONFIG_HOME="$work/home/.config"
export XDG_DATA_HOME="$work/home/.local/share"
export WAYLAND_DISPLAY="$work/display/wayland-1"
export SWAYSOCK="$sway_sock"
export XDG_CURRENT_DESKTOP=Knead
export GSETTINGS_BACKEND=memory
mkdir -p "$work/home/.config/xdg-desktop-portal" "$work/bin"
printf '[preferred]\ndefault=none\n' > "$work/home/.config/xdg-desktop-portal/knead-portals.conf"
printf '#!/bin/sh\nexit 1\n' > "$work/bin/systemctl"
chmod +x "$work/bin/systemctl"
env -u DBUS_SESSION_BUS_ADDRESS PATH="$work/bin:$PATH" "$work/install/breadbin" picker on

bus=$work/bus
mkdir -p "$bus/services"
service() {
    printf '[D-BUS Service]\nName=%s\nExec=%s\n' "$1" "$2" > "$bus/services/$1.service"
}
service org.freedesktop.portal.Desktop "$portal_bin"
if [ -n "$permission_store" ]; then
    service org.freedesktop.impl.portal.PermissionStore "$permission_store"
fi
cat > "$bus/session.conf" <<CONF
<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:path=$work/runtime/bus</listen>
  <servicedir>$bus/services</servicedir>
  <servicedir>$HOME/.local/share/dbus-1/services</servicedir>
  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>
CONF
unset DBUS_SESSION_BUS_ADDRESS DBUS_STARTER_ADDRESS DBUS_STARTER_BUS_TYPE
dbus-run-session --config-file="$bus/session.conf" -- \
    python3 "$here/portal-replace.py" "$work/install/breadbin" "$BREADBIN" "$work/portal.log"
