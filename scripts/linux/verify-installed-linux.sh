#!/usr/bin/env bash
# Real-Linux desktop runtime verification for an installed Regents Cloak `.deb`
# (and optional `.AppImage`) under D-Bus + Xvfb + gnome-keyring-daemon + AppArmor.
set -euo pipefail

APPIMAGE_PATH=""
REPORT_PATH="linux-installed-smoke-report.json"
while [[ $# -gt 0 ]]; do
  case "$1" in
    --appimage) APPIMAGE_PATH="$2"; shift 2 ;;
    --report)   REPORT_PATH="$2"; shift 2 ;;
    *) echo "Unknown option: $1" >&2; exit 2 ;;
  esac
done

fail() { echo "[FAIL] $*" >&2; exit 1; }
log()  { echo "[verify-linux] $*"; }

log "1. Verifying installed .deb package layout..."
for exe in /usr/bin/regents-cloak /usr/bin/cloak /usr/bin/cloak-share-worker; do [[ -x "${exe}" ]] || fail "${exe} missing or not executable"; done
for cfg in /etc/apparmor.d/regents-cloak /usr/share/polkit-1/actions/sh.regents.cloak.policy; do [[ -f "${cfg}" ]] || fail "${cfg} missing"; done
grep -q 'sh.regents.cloak.reveal-key' /usr/share/polkit-1/actions/sh.regents.cloak.policy || fail "Polkit policy missing reveal-key"
grep -q 'auth_self' /usr/share/polkit-1/actions/sh.regents.cloak.policy || fail "Polkit policy missing auth_self"

# Verify glibc symbol floor (<= 2.39) so binaries run across Ubuntu 26.04/24.04, Debian 13, Mint 22.x, Pop!_OS 24.04, Fedora 44/45, and Arch.
MAX_GLIBC="$(python3 -c '
import re, subprocess
vers = []
for b in ("/usr/bin/regents-cloak", "/usr/bin/cloak", "/usr/bin/cloak-share-worker"):
    out = subprocess.check_output(["objdump", "-T", b], text=True, errors="ignore")
    vers.extend(tuple(map(int, m.groups())) for m in re.finditer(r"GLIBC_(\d+)\.(\d+)", out))
top = max(vers) if vers else (0, 0)
assert top <= (2, 39), f"Binary requires GLIBC_{top[0]}.{top[1]} (> 2.39 baseline)"
print(f"{top[0]}.{top[1]}")
')"
log "Verified max required glibc: ${MAX_GLIBC} (<= 2.39)"

RESOURCE_ROOT=""
for candidate in "/usr/lib/Regents Cloak" "/usr/lib/regents-cloak"; do
  if [[ -f "${candidate}/binaries/tor" && -f "${candidate}/llama-runtime/llama-server" ]]; then RESOURCE_ROOT="${candidate}"; break; fi
done
[[ -n "${RESOURCE_ROOT}" ]] || { dpkg -L regents-cloak >&2 || true; fail "Could not locate installed sidecars"; }
for rel in binaries/tor binaries/cloak-near binaries/cloak-sender binaries/cloak-wallet llama-runtime/llama-server; do
  [[ -f "${RESOURCE_ROOT}/${rel}" ]] || fail "Missing resource: ${RESOURCE_ROOT}/${rel}"
done
if [[ -f "${RESOURCE_ROOT}/binaries/cloak-zcash-wallet" ]]; then
  [[ -x "${RESOURCE_ROOT}/binaries/cloak-zcash-wallet" ]] || fail "cloak-zcash-wallet is not executable"
  log "Verified staged Zcash helper: ${RESOURCE_ROOT}/binaries/cloak-zcash-wallet"
fi
TOR_VER="$(LD_LIBRARY_PATH="${RESOURCE_ROOT}/binaries${LD_LIBRARY_PATH:+:${LD_LIBRARY_PATH}}" "${RESOURCE_ROOT}/binaries/tor" --version | head -n 1)"
log "Bundled Tor (${RESOURCE_ROOT}): ${TOR_VER}"
LLAMA_VER="$(LD_LIBRARY_PATH="${RESOURCE_ROOT}/llama-runtime${LD_LIBRARY_PATH:+:${LD_LIBRARY_PATH}}" "${RESOURCE_ROOT}/llama-runtime/llama-server" --version 2>&1 | head -n 1)"
log "Bundled llama-server (${RESOURCE_ROOT}): ${LLAMA_VER}"

APPARMOR_PROFILE_LOADED="unknown"
if command -v aa-status >/dev/null 2>&1 && sudo -n aa-status >/dev/null 2>&1; then
  sudo -n aa-status 2>/dev/null | grep -q 'regents-cloak' && APPARMOR_PROFILE_LOADED="true" || APPARMOR_PROFILE_LOADED="false"
elif [[ -r /sys/kernel/security/apparmor/profiles ]]; then
  grep -q '^regents-cloak ' /sys/kernel/security/apparmor/profiles 2>/dev/null && APPARMOR_PROFILE_LOADED="true" || APPARMOR_PROFILE_LOADED="false"
fi

set +e
HOST_BWRAP_OUT="$(bwrap --unshare-net --ro-bind / / --dev /dev --proc /proc -- /bin/true 2>&1)"
HOST_BWRAP_CODE=$?
set -e
[[ "${HOST_BWRAP_CODE}" -eq 0 ]] && { HOST_BWRAP_OK="true"; HOST_BWRAP_DETAIL="passed"; } || { HOST_BWRAP_OK="false"; HOST_BWRAP_DETAIL="${HOST_BWRAP_OUT}"; }
log "AppArmor loaded=${APPARMOR_PROFILE_LOADED}, host bwrap=${HOST_BWRAP_OK}"
if [[ "${HOST_BWRAP_OK}" != "true" && "${APPARMOR_PROFILE_LOADED}" != "true" ]]; then
  fail "Host bubblewrap --unshare-net check failed and regents-cloak AppArmor profile is not loaded: ${HOST_BWRAP_DETAIL}"
fi

WORK_ROOT="$(mktemp -d /tmp/cloak-linux-smoke.XXXXXX)"
trap 'rm -rf "${WORK_ROOT}"' EXIT
export TEST_HOME="${WORK_ROOT}/home" TEST_RUNTIME="${WORK_ROOT}/runtime" TEST_CONFIG="${WORK_ROOT}/config" \
       TEST_DATA="${WORK_ROOT}/data" TEST_CACHE="${WORK_ROOT}/cache" TEST_LOG_DIR="${WORK_ROOT}/logs"
mkdir -p "${TEST_HOME}" "${TEST_RUNTIME}" "${TEST_CONFIG}" "${TEST_DATA}" "${TEST_CACHE}" "${TEST_LOG_DIR}"
chmod 700 "${TEST_RUNTIME}"

# The installed app must find its peer-to-peer transfer helper and report it confined on this kernel.
SHARE_JSON="$(/usr/bin/cloak models share-status --json --data-dir "${WORK_ROOT}/share-data")"
python3 -c '
import json, sys
s = json.loads(sys.argv[1])
assert s["workerBinaryAvailable"] is True, f"installed app cannot find cloak-share-worker: {s}"
posture = s["posture"]
assert posture["sandboxEnforced"] is True, f"model-sharing helper is not confined here: {posture}"
' "${SHARE_JSON}" || fail "Model-sharing helper check failed: ${SHARE_JSON}"
log "Model sharing: helper found, confinement $(python3 -c 'import json,sys; print(json.loads(sys.argv[1])["posture"]["sandboxMode"])' "${SHARE_JSON}")"

# The AppImage must carry the same helper, byte for byte, as the installed package.
if [[ -n "${APPIMAGE_PATH}" && -f "${APPIMAGE_PATH}" ]]; then
  APPIMAGE_PATH="$(realpath "${APPIMAGE_PATH}")"
  chmod +x "${APPIMAGE_PATH}"
  (cd "${WORK_ROOT}" && "${APPIMAGE_PATH}" --appimage-extract usr/bin/cloak-share-worker >/dev/null && "${APPIMAGE_PATH}" --appimage-extract usr/bin/cloak >/dev/null)
  [[ -x "${WORK_ROOT}/squashfs-root/usr/bin/cloak-share-worker" ]] || fail "AppImage is missing usr/bin/cloak-share-worker"
  cmp -s /usr/bin/cloak-share-worker "${WORK_ROOT}/squashfs-root/usr/bin/cloak-share-worker" || fail "AppImage cloak-share-worker differs from the installed one"
  [[ -x "${WORK_ROOT}/squashfs-root/usr/bin/cloak" ]] || fail "AppImage is missing usr/bin/cloak"
  cmp -s /usr/bin/cloak "${WORK_ROOT}/squashfs-root/usr/bin/cloak" || fail "AppImage cloak CLI differs from the installed one"
  log "AppImage carries identical cloak and cloak-share-worker binaries"
fi

INNER_SCRIPT="${WORK_ROOT}/run-in-session.sh"
cat > "${INNER_SCRIPT}" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
export WEBKIT_DISABLE_DMABUF_RENDERER=1 GDK_BACKEND=x11

log()  { echo "[verify-linux:session] $*"; }
fail() {
  echo "[FAIL] $*" >&2
  for f in deb-app.log appimage-app.log; do if [[ -f "${TEST_LOG_DIR}/${f}" ]]; then echo "--- ${f} ---" >&2; cat "${TEST_LOG_DIR}/${f}" >&2 || true; fi; done
  exit 1
}

wait_for_socket() {
  local sock="$1" pid="$2" label="$3"
  for _ in $(seq 1 120); do
    kill -0 "${pid}" 2>/dev/null || fail "${label} exited before control socket ready"
    [[ -S "${sock}" ]] && /usr/bin/cloak status --json >/dev/null 2>&1 && return 0
    sleep 0.25
  done
  fail "Timed out waiting for ${label} at ${sock}"
}

stop_pid() {
  local pid="$1"
  kill -TERM "${pid}" 2>/dev/null || true
  for _ in $(seq 1 40); do kill -0 "${pid}" 2>/dev/null || break; sleep 0.2; done
  kill -9 "${pid}" 2>/dev/null || true
  wait "${pid}" 2>/dev/null || true
}

assert_doctor_json() {
  python3 -c '
import json, sys
findings = {f["name"]: f for f in json.loads(sys.argv[1]).get("findings", [])}
req = ["PC", "tor", "near", "sender", "worker"]
bad = [k for k in req if not findings.get(k, {}).get("passed")]
assert not bad, f"Doctor findings failed/missing: {bad}; got {findings}"
print("Doctor verified:", ", ".join(f"{k}=PASS" for k in req))
' "$1"
}

SECRET_SERVICE_OK=false
if command -v gnome-keyring-daemon >/dev/null 2>&1; then
  mkdir -p "${XDG_DATA_HOME}/keyrings"
  chmod 700 "${XDG_DATA_HOME}/keyrings"
  printf 'login' > "${XDG_DATA_HOME}/keyrings/default"
  cat > "${XDG_DATA_HOME}/keyrings/login.keyring" <<'KFILE'
[keyring]
display-name=Login
ctime=1700000000
mtime=1700000000
lock-on-idle=false
lock-after=false
KFILE
  chmod 600 "${XDG_DATA_HOME}/keyrings/login.keyring"
  eval "$(printf 'cloak-ci-keyring\n' | gnome-keyring-daemon --daemonize --replace --unlock --components=secrets 2>/dev/null || gnome-keyring-daemon --start --components=secrets 2>/dev/null || true)"
  if command -v gdbus >/dev/null 2>&1 && gdbus call --session --dest org.freedesktop.secrets --object-path /org/freedesktop/secrets --method org.freedesktop.DBus.Peer.Ping >/dev/null 2>&1; then SECRET_SERVICE_OK=true; fi
  [[ "${SECRET_SERVICE_OK}" == "true" ]] || fail "gnome-keyring-daemon is installed but org.freedesktop.secrets D-Bus ping failed"
  if command -v secret-tool >/dev/null 2>&1; then
    printf 'cloak-smoke-probe-token' | secret-tool store --label='Cloak Smoke Probe' application sh.regents.cloak purpose smoke-probe || fail "secret-tool store failed"
    PROBE_VAL="$(secret-tool lookup application sh.regents.cloak purpose smoke-probe || true)"
    secret-tool clear application sh.regents.cloak purpose smoke-probe >/dev/null 2>&1 || true
    [[ "${PROBE_VAL}" == "cloak-smoke-probe-token" ]] || fail "secret-tool round-trip failed (got '${PROBE_VAL}')"
  fi
fi

set +e; PRE_STATUS="$(/usr/bin/cloak status --json 2>&1)"; PRE_CODE=$?; set -e
[[ "${PRE_CODE}" -ne 0 ]] || fail "Expected non-zero cloak status before launch"
python3 -c 'import json,sys; d=json.loads(sys.argv[1]); assert any(k in d for k in ("error","reason","message"))' "${PRE_STATUS}" || fail "Invalid pre-launch JSON: ${PRE_STATUS}"

CONTROL_DIR="${XDG_RUNTIME_DIR}/regents-cloak"
CONTROL_SOCK="${CONTROL_DIR}/control.sock"
/usr/bin/regents-cloak --background >"${TEST_LOG_DIR}/deb-app.log" 2>&1 &
APP_PID=$!
wait_for_socket "${CONTROL_SOCK}" "${APP_PID}" "installed .deb regents-cloak"

DIR_MODE="$(stat -c '%a' "${CONTROL_DIR}")"
SOCK_MODE="$(stat -c '%a' "${CONTROL_SOCK}")"
[[ "${DIR_MODE}" == "700" && "${SOCK_MODE}" == "600" ]] || fail "Bad socket perms: dir=${DIR_MODE}, sock=${SOCK_MODE}"

STATUS_JSON="$(/usr/bin/cloak status --json)"
python3 -c 'import json,sys; assert json.loads(sys.argv[1])["status"]["state"] in ("paused","running","starting")' "${STATUS_JSON}" || fail "Unexpected status: ${STATUS_JSON}"
DOCTOR_JSON="$(/usr/bin/cloak doctor --json)"
assert_doctor_json "${DOCTOR_JSON}"
sleep 1
kill -0 "${APP_PID}" 2>/dev/null || fail "regents-cloak died after serving status/doctor"

# Hard kill (-9) + orphan check (via /proc/<pid>/cmdline to avoid Linux 15-char comm truncation) + stale-socket recovery
kill -9 "${APP_PID}" 2>/dev/null || true; wait "${APP_PID}" 2>/dev/null || true; sleep 1
LEFTOVER="$(python3 -c '
import os, pathlib
names = {"regents-cloak", "tor", "cloak-near", "cloak-sender", "cloak-wallet", "cloak-zcash-wallet", "cloak-share-worker", "cloak-handoff", "cloak-web", "cloak-agent", "llama-server", "firecracker"}
uid, me, found = os.getuid(), os.getpid(), []
for p in pathlib.Path("/proc").iterdir():
    if not p.name.isdigit() or int(p.name) == me: continue
    try:
        if p.stat().st_uid != uid: continue
        raw = (p / "cmdline").read_bytes().split(b"\0")
        argv0 = raw[0].decode("utf-8", "ignore") if raw else ""
        base = os.path.basename(argv0)
        if base in names: found.append(f"{p.name}:{base}")
    except OSError: continue
print(" ".join(found))
')"
[[ -z "${LEFTOVER}" ]] || fail "Orphaned processes after kill -9: ${LEFTOVER}"

/usr/bin/regents-cloak --background >"${TEST_LOG_DIR}/deb-app-relaunch.log" 2>&1 &
APP_PID2=$!
wait_for_socket "${CONTROL_SOCK}" "${APP_PID2}" "relaunched regents-cloak"
python3 -c 'import json,sys; assert "status" in json.loads(sys.argv[1])' "$(/usr/bin/cloak status --json)" || fail "Relaunch status failed"
stop_pid "${APP_PID2}"

APPIMAGE_OK="skipped" APPIMAGE_DOCTOR_JSON="null"
if [[ -n "${APPIMAGE_PATH}" && -f "${APPIMAGE_PATH}" ]]; then
  chmod +x "${APPIMAGE_PATH}"
  export XDG_RUNTIME_DIR="${WORK_ROOT}/runtime-appimage"
  mkdir -p "${XDG_RUNTIME_DIR}" && chmod 700 "${XDG_RUNTIME_DIR}"
  APPIMAGE_EXTRACT_AND_RUN=1 "${APPIMAGE_PATH}" --background >"${TEST_LOG_DIR}/appimage-app.log" 2>&1 &
  AI_PID=$!
  wait_for_socket "${XDG_RUNTIME_DIR}/regents-cloak/control.sock" "${AI_PID}" "AppImage regents-cloak"
  python3 -c 'import json,sys; assert "status" in json.loads(sys.argv[1])' "$(/usr/bin/cloak status --json)" || fail "AppImage status failed"
  APPIMAGE_DOCTOR_JSON="$(/usr/bin/cloak doctor --json)"
  assert_doctor_json "${APPIMAGE_DOCTOR_JSON}"
  APPIMAGE_OK="passed"
  stop_pid "${AI_PID}"
fi

python3 - "${REPORT_PATH}" "${RESOURCE_ROOT}" "${TOR_VER}" "${MAX_GLIBC}" "${SECRET_SERVICE_OK}" \
  "${APPARMOR_PROFILE_LOADED}" "${HOST_BWRAP_OK}" "${HOST_BWRAP_DETAIL}" "${DIR_MODE}" "${SOCK_MODE}" \
  "${STATUS_JSON}" "${DOCTOR_JSON}" "${APPIMAGE_OK}" "${APPIMAGE_DOCTOR_JSON}" "${SHARE_JSON}" <<'PY'
import json, sys
p, root, tor, glibc, sec, aa, bw_ok, bw_d, dm, sm, st, doc, ai_ok, ai_doc, share = sys.argv[1:]
with open(p, "w", encoding="utf-8") as fh:
    json.dump({
        "passed": True, "resourceRoot": root, "bundledTorVersion": tor, "maxGlibcVersion": glibc,
        "appArmorProfileLoaded": aa, "hostBwrapDirectPassed": bw_ok == "true", "hostBwrapDirectDetail": bw_d,
        "secretServicePingPassed": sec == "true", "controlDirMode": dm, "controlSockMode": sm,
        "debStatus": json.loads(st), "debDoctor": json.loads(doc), "staleSocketRecoveryPassed": True,
        "kill9OrphanCount": 0, "appImageSmoke": ai_ok, "appImageDoctor": None if ai_doc == "null" else json.loads(ai_doc),
        "modelShare": {k: json.loads(share)[k] for k in ("posture", "workerBinaryAvailable")},
    }, fh, indent=2)
print(f"Wrote verification report to {p}")
PY
EOF

chmod +x "${INNER_SCRIPT}"
export APPIMAGE_PATH REPORT_PATH RESOURCE_ROOT TOR_VER MAX_GLIBC WORK_ROOT APPARMOR_PROFILE_LOADED HOST_BWRAP_OK HOST_BWRAP_DETAIL SHARE_JSON
# D-Bus can start the keyring itself. Give it the same temporary home as the app before starting the session.
export HOME="${TEST_HOME}" XDG_RUNTIME_DIR="${TEST_RUNTIME}" XDG_CONFIG_HOME="${TEST_CONFIG}" \
       XDG_DATA_HOME="${TEST_DATA}" XDG_CACHE_HOME="${TEST_CACHE}"
xvfb-run -a -s "-screen 0 1280x800x24" -- dbus-run-session -- "${INNER_SCRIPT}"
log "ALL real-Linux installed runtime checks PASSED."
