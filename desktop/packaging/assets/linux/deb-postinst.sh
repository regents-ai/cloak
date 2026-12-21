#!/bin/sh
# Reload bundled AppArmor userns profile so bubblewrap works immediately on Ubuntu 24.04+.
set -e
if [ "$1" = "configure" ] && command -v apparmor_parser >/dev/null 2>&1; then
    for p in /etc/apparmor.d/regents-cloak /etc/apparmor.d/bwrap; do
        [ -f "$p" ] && apparmor_parser -r -W "$p" || true
    done
fi
exit 0
