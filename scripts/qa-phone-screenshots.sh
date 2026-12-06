#!/bin/sh
# Run an isolated Cloak phone host for the simulator on loopback port 18654.
# Use an empty run directory. The private invitation is in invitation.txt.
# Create "share" in the run directory to grant the folder, remove it to unshare.
# Create "disable-library" to remove the Library approval, or "revoke" to unpair.
set -eu
umask 077
[ "$#" -eq 3 ] || { echo "usage: $0 FIXTURE_FOLDER QVAC_PACK EMPTY_RUN_DIRECTORY" >&2; exit 2; }
fixture=$(cd "$1" && pwd -P)
pack=$(cd "$2" && pwd -P)
mkdir -p "$3"
work=$(cd "$3" && pwd -P)
[ -z "$(ls -A "$work")" ] || { echo "Use an empty run directory." >&2; exit 1; }
cd "$(dirname "$0")/.."
(cd handoff && CGO_ENABLED=0 go build -trimpath -ldflags '-X main.listenPort=18654' -o "$work/cloak-handoff" .)
export CLOAK_WORKSPACE_AGENT=1
lockf /tmp/cloak-build.lock nice -n 10 swift build --package-path app --build-system xcode --product PhoneScreenshotQualification -j 2 >&2
bin=$(swift build --package-path app --build-system xcode --show-bin-path)
exec "$bin/PhoneScreenshotQualification" "$fixture" "$pack" "$work" "$work/cloak-handoff"
