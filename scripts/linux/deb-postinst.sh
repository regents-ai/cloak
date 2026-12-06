#!/bin/sh
# Post-install hook for Regents Cloak Debian packages.
# Reloads the bundled AppArmor userns profile so bubblewrap (`bwrap --unshare-net`)
# works immediately on Ubuntu 24.04+ without waiting for a reboot.
set -e

if [ "$1" = "configure" ] && command -v apparmor_parser >/dev/null 2>&1; then
    if [ -f /etc/apparmor.d/regents-cloak ]; then
        apparmor_parser -r -W /etc/apparmor.d/regents-cloak || true
    fi
    if [ -f /etc/apparmor.d/bwrap ]; then
        apparmor_parser -r -W /etc/apparmor.d/bwrap || true
    fi
fi

exit 0
