#!/usr/bin/env bash
# Started by test-picker.sh: a bus that knows nothing but the portal.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
bus=$HOME/bus
conf=$HOME/.config/xdg-desktop-portal/knead-portals.conf
mkdir -p "$bus/services" "$(dirname "$conf")"
printf '[preferred]\ndefault=none\n' > "$conf"
# There is no systemd here, so it can only say that it counts from the next login.
mkdir "$bus/bin"
printf '#!/bin/sh\nexit 1\n' > "$bus/bin/systemctl"
chmod +x "$bus/bin/systemctl"
env -u DBUS_SESSION_BUS_ADDRESS PATH="$bus/bin:$PATH" "$BREADBIN" picker on
[ "$("$BREADBIN" picker)" = on ]
service() { printf '[D-BUS Service]\nName=%s\nExec=%s\n' "$1" "$2" > "$bus/services/$1.service"; }
service org.freedesktop.portal.Desktop /usr/lib/xdg-desktop-portal
service org.freedesktop.impl.portal.PermissionStore /usr/lib/xdg-permission-store
cat > "$bus/session.conf" <<CONF
<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:path=$XDG_RUNTIME_DIR/bus</listen>
  <servicedir>$bus/services</servicedir>
  <servicedir>$HOME/.local/share/dbus-1/services</servicedir>
  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>
CONF
export XDG_CURRENT_DESKTOP=Knead GSETTINGS_BACKEND=memory
unset DBUS_SESSION_BUS_ADDRESS DBUS_STARTER_ADDRESS DBUS_STARTER_BUS_TYPE
dbus-run-session --config-file="$bus/session.conf" -- python3 "$here/picker.py" "$@"
