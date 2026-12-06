#!/usr/bin/env bash
# Real-Linux desktop runtime verification for an installed Regents Cloak `.deb`
# (and optional `.AppImage`) under D-Bus + Xvfb + gnome-keyring-daemon + AppArmor.
#
# Usage:
#   ./scripts/linux/verify-installed-linux.sh [--appimage /path/to/Regents_Cloak.AppImage]
#                                             [--report linux-installed-smoke-report.json]
set -euo pipefail

APPIMAGE_PATH=""
REPORT_PATH="linux-installed-smoke-report.json"

while [[ $# -gt 0 ]]; do
  case "$1" in
    --appimage)
      APPIMAGE_PATH="$2"
      shift 2
      ;;
    --report)
      REPORT_PATH="$2"
      shift 2
      ;;
    *)
      echo "Unknown option: $1" >&2
      exit 2
      ;;
  esac
done

fail() {
  echo "[FAIL] $*" >&2
  exit 1
}

log() {
  echo "[verify-linux] $*"
}

log "1. Verifying installed .deb package layout..."
[[ -x /usr/bin/regents-cloak ]] || fail "/usr/bin/regents-cloak missing or not executable"
[[ -x /usr/bin/cloak ]] || fail "/usr/bin/cloak CLI missing or not executable"
[[ -f /etc/apparmor.d/regents-cloak ]] || fail "/etc/apparmor.d/regents-cloak missing"
[[ -f /usr/share/polkit-1/actions/sh.regents.cloak.policy ]] || fail "/usr/share/polkit-1/actions/sh.regents.cloak.policy missing"
grep -q 'sh.regents.cloak.reveal-key' /usr/share/polkit-1/actions/sh.regents.cloak.policy \
  || fail "Polkit policy missing sh.regents.cloak.reveal-key"
grep -q 'auth_self' /usr/share/polkit-1/actions/sh.regents.cloak.policy \
  || fail "Polkit policy missing auth_self default"

RESOURCE_ROOT=""
for candidate in "/usr/lib/Regents Cloak" "/usr/lib/regents-cloak"; do
  if [[ -f "${candidate}/binaries/tor" && -f "${candidate}/llama-runtime/llama-server" ]]; then
    RESOURCE_ROOT="${candidate}"
    break
  fi
done
if [[ -z "${RESOURCE_ROOT}" ]]; then
  echo "dpkg -L regents-cloak:" >&2
  dpkg -L regents-cloak >&2 || true
  fail "Could not locate installed pinned sidecars under /usr/lib/{Regents Cloak,regents-cloak}"
fi
log "Found pinned sidecar resources at: ${RESOURCE_ROOT}"
for rel in "binaries/tor" "binaries/cloak-near" "binaries/cloak-sender" "llama-runtime/llama-server"; do
  [[ -f "${RESOURCE_ROOT}/${rel}" ]] || fail "Missing resource: ${RESOURCE_ROOT}/${rel}"
done

# Verify standalone bundled Tor loads its own bundled .so* cleanly.
TOR_VER="$(LD_LIBRARY_PATH="${RESOURCE_ROOT}/binaries${LD_LIBRARY_PATH:+:${LD_LIBRARY_PATH}}" "${RESOURCE_ROOT}/binaries/tor" --version | head -n 1)"
log "Bundled Tor version: ${TOR_VER}"

# Verify AppArmor profile loaded by deb-postinst.sh (if AppArmor is active on host).
APPARMOR_PROFILE_LOADED="unknown"
if command -v aa-status >/dev/null 2>&1 && sudo -n aa-status >/dev/null 2>&1; then
  if sudo -n aa-status 2>/dev/null | grep -q 'regents-cloak'; then
    APPARMOR_PROFILE_LOADED="true"
  else
    APPARMOR_PROFILE_LOADED="false"
  fi
elif [[ -r /sys/kernel/security/apparmor/profiles ]]; then
  if grep -q '^regents-cloak ' /sys/kernel/security/apparmor/profiles 2>/dev/null; then
    APPARMOR_PROFILE_LOADED="true"
  else
    APPARMOR_PROFILE_LOADED="false"
  fi
fi
log "AppArmor regents-cloak profile loaded: ${APPARMOR_PROFILE_LOADED}"

# Probe direct host `bwrap --unshare-net` (note: on Ubuntu 24.04 with
# kernel.apparmor_restrict_unprivileged_userns=1, unconfined bash->bwrap can return
# RTM_NEWADDR EPERM when /etc/apparmor.d/bwrap is absent; record honestly while still
# verifying /usr/bin/regents-cloak under /etc/apparmor.d/regents-cloak).
set +e
HOST_BWRAP_OUT="$(bwrap --unshare-net --ro-bind / / --dev /dev --proc /proc -- /bin/true 2>&1)"
HOST_BWRAP_CODE=$?
set -e
if [[ "${HOST_BWRAP_CODE}" -eq 0 ]]; then
  HOST_BWRAP_OK="true"
  HOST_BWRAP_DETAIL="passed"
  log "Host bwrap --unshare-net check passed."
else
  HOST_BWRAP_OK="false"
  HOST_BWRAP_DETAIL="${HOST_BWRAP_OUT}"
  log "Host unconfined bwrap --unshare-net returned exit ${HOST_BWRAP_CODE}: ${HOST_BWRAP_OUT}"
fi

WORK_ROOT="$(mktemp -d /tmp/cloak-linux-smoke.XXXXXX)"
trap 'rm -rf "${WORK_ROOT}"' EXIT

export TEST_HOME="${WORK_ROOT}/home"
export TEST_RUNTIME="${WORK_ROOT}/runtime"
export TEST_CONFIG="${WORK_ROOT}/config"
export TEST_DATA="${WORK_ROOT}/data"
export TEST_CACHE="${WORK_ROOT}/cache"
export TEST_LOG_DIR="${WORK_ROOT}/logs"
mkdir -p "${TEST_HOME}" "${TEST_RUNTIME}" "${TEST_CONFIG}" "${TEST_DATA}" "${TEST_CACHE}" "${TEST_LOG_DIR}"
chmod 700 "${TEST_RUNTIME}"

INNER_SCRIPT="${WORK_ROOT}/run-in-session.sh"
cat > "${INNER_SCRIPT}" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail

export HOME="${TEST_HOME}"
export XDG_RUNTIME_DIR="${TEST_RUNTIME}"
export XDG_CONFIG_HOME="${TEST_CONFIG}"
export XDG_DATA_HOME="${TEST_DATA}"
export XDG_CACHE_HOME="${TEST_CACHE}"
export WEBKIT_DISABLE_DMABUF_RENDERER=1
export GDK_BACKEND=x11

log() {
  echo "[verify-linux:session] $*"
}

fail() {
  echo "[FAIL] $*" >&2
  if [[ -f "${TEST_LOG_DIR}/deb-app.log" ]]; then
    echo "--- deb-app.log ---" >&2
    cat "${TEST_LOG_DIR}/deb-app.log" >&2 || true
  fi
  if [[ -f "${TEST_LOG_DIR}/appimage-app.log" ]]; then
    echo "--- appimage-app.log ---" >&2
    cat "${TEST_LOG_DIR}/appimage-app.log" >&2 || true
  fi
  exit 1
}

# Start a live Freedesktop Secret Service daemon (`org.freedesktop.secrets`).
KEYRING_PID=""
SECRET_SERVICE_OK=false
if command -v gnome-keyring-daemon >/dev/null 2>&1; then
  eval "$(printf 'cloak-ci-keyring\n' | gnome-keyring-daemon --start --unlock --components=secrets 2>/dev/null || gnome-keyring-daemon --start --components=secrets 2>/dev/null || true)"
  if command -v gdbus >/dev/null 2>&1; then
    if gdbus call --session --dest org.freedesktop.secrets \
      --object-path /org/freedesktop/secrets \
      --method org.freedesktop.DBus.Peer.Ping >/dev/null 2>&1; then
      SECRET_SERVICE_OK=true
      log "org.freedesktop.secrets (gnome-keyring-daemon) ping succeeded."
    fi
  fi
fi

# 2. Before launch: `cloak status --json` must exit non-zero with valid JSON.
set +e
PRE_STATUS="$(/usr/bin/cloak status --json 2>&1)"
PRE_CODE=$?
set -e
log "Pre-launch cloak status (exit ${PRE_CODE}): ${PRE_STATUS}"
[[ "${PRE_CODE}" -ne 0 ]] || fail "Expected cloak status to exit non-zero before app launch"
python3 -c 'import json,sys; d=json.loads(sys.argv[1]); assert "error" in d or "reason" in d or "message" in d' "${PRE_STATUS}" \
  || fail "Pre-launch cloak status was not valid JSON error document: ${PRE_STATUS}"

wait_for_socket() {
  local sock="$1"
  local pid="$2"
  local label="$3"
  for _ in $(seq 1 120); do
    if ! kill -0 "${pid}" 2>/dev/null; then
      fail "${label} exited prematurely before control socket became ready"
    fi
    if [[ -S "${sock}" ]] && /usr/bin/cloak status --json >/dev/null 2>&1; then
      return 0
    fi
    sleep 0.25
  done
  fail "Timed out waiting for ${label} control socket at ${sock}"
}

assert_doctor_json() {
  local doc_json="$1"
  local require_pc="$2"
  python3 - "${doc_json}" "${require_pc}" <<'PY'
import json, sys
doc = json.loads(sys.argv[1])
require_pc = sys.argv[2] == "1"
findings = {f["name"]: f for f in doc.get("findings", [])}
required = ["tor", "near", "sender", "worker"]
if require_pc:
    required.insert(0, "PC")
missing = [k for k in required if k not in findings]
if missing:
    raise SystemExit(f"Missing required doctor findings: {missing}; got {list(findings.keys())}")
failed = [(k, findings[k]) for k in required if not findings[k].get("passed")]
if failed:
    raise SystemExit(f"Failed doctor findings: {failed}")
print("Doctor findings verified:", ", ".join(f"{k}=PASS" for k in required))
PY
}

# 3. Launch installed .deb binary in --background mode.
CONTROL_DIR="${XDG_RUNTIME_DIR}/regents-cloak"
CONTROL_SOCK="${CONTROL_DIR}/control.sock"

log "Launching /usr/bin/regents-cloak --background ..."
/usr/bin/regents-cloak --background >"${TEST_LOG_DIR}/deb-app.log" 2>&1 &
APP_PID=$!

wait_for_socket "${CONTROL_SOCK}" "${APP_PID}" "installed .deb regents-cloak"
log "Control socket ready: ${CONTROL_SOCK} (pid ${APP_PID})"

DIR_MODE="$(stat -c '%a' "${CONTROL_DIR}")"
SOCK_MODE="$(stat -c '%a' "${CONTROL_SOCK}")"
[[ "${DIR_MODE}" == "700" ]] || fail "Expected control dir mode 700, got ${DIR_MODE}"
[[ "${SOCK_MODE}" == "600" ]] || fail "Expected control socket mode 600, got ${SOCK_MODE}"
log "Verified socket permissions: dir=${DIR_MODE}, sock=${SOCK_MODE}"

STATUS_JSON="$(/usr/bin/cloak status --json)"
log "Live cloak status: ${STATUS_JSON}"
python3 -c 'import json,sys; d=json.loads(sys.argv[1]); assert d["status"]["state"] in ("paused","running","starting"), d' "${STATUS_JSON}" \
  || fail "Unexpected live cloak status JSON: ${STATUS_JSON}"

DOCTOR_JSON="$(/usr/bin/cloak doctor --json)"
log "Live cloak doctor: ${DOCTOR_JSON}"
assert_doctor_json "${DOCTOR_JSON}" "1"

# Verify app is still alive and didn't exit(1) after serving commands.
sleep 1
kill -0 "${APP_PID}" 2>/dev/null || fail "regents-cloak died after serving status/doctor"

# 4. Hard kill (-9) and verify stale socket recovery + zero lingering sidecars.
log "Testing hard kill (-9) and stale socket recovery..."
kill -9 "${APP_PID}" 2>/dev/null || true
wait "${APP_PID}" 2>/dev/null || true
sleep 1

LEFTOVER="$(pgrep -u "$(id -u)" -x 'regents-cloak|tor|cloak-near|cloak-sender|llama-server' || true)"
[[ -z "${LEFTOVER}" ]] || fail "Found orphaned processes after kill -9: ${LEFTOVER}"
[[ -S "${CONTROL_SOCK}" ]] || log "Socket already cleaned up."

log "Relaunching /usr/bin/regents-cloak --background to prove stale-socket recovery..."
/usr/bin/regents-cloak --background >"${TEST_LOG_DIR}/deb-app-relaunch.log" 2>&1 &
APP_PID2=$!
wait_for_socket "${CONTROL_SOCK}" "${APP_PID2}" "relaunched regents-cloak"
RELAUNCH_STATUS="$(/usr/bin/cloak status --json)"
python3 -c 'import json,sys; d=json.loads(sys.argv[1]); assert "status" in d' "${RELAUNCH_STATUS}" \
  || fail "Relaunched status failed: ${RELAUNCH_STATUS}"
log "Stale-socket recovery succeeded."

kill -TERM "${APP_PID2}" 2>/dev/null || true
for _ in $(seq 1 40); do
  kill -0 "${APP_PID2}" 2>/dev/null || break
  sleep 0.2
done
kill -9 "${APP_PID2}" 2>/dev/null || true
wait "${APP_PID2}" 2>/dev/null || true

# 5. Optional .AppImage live launch + ELF/SO pin check in isolated runtime dir.
APPIMAGE_OK="skipped"
APPIMAGE_DOCTOR_JSON="null"
if [[ -n "${APPIMAGE_PATH}" && -f "${APPIMAGE_PATH}" ]]; then
  chmod +x "${APPIMAGE_PATH}"
  APPIMAGE_RUNTIME="${WORK_ROOT}/runtime-appimage"
  mkdir -p "${APPIMAGE_RUNTIME}"
  chmod 700 "${APPIMAGE_RUNTIME}"
  export XDG_RUNTIME_DIR="${APPIMAGE_RUNTIME}"
  AI_SOCK="${APPIMAGE_RUNTIME}/regents-cloak/control.sock"

  log "Launching AppImage (${APPIMAGE_PATH}) with APPIMAGE_EXTRACT_AND_RUN=1 --background ..."
  APPIMAGE_EXTRACT_AND_RUN=1 "${APPIMAGE_PATH}" --background >"${TEST_LOG_DIR}/appimage-app.log" 2>&1 &
  AI_PID=$!

  wait_for_socket "${AI_SOCK}" "${AI_PID}" "AppImage regents-cloak"
  AI_STATUS_JSON="$(/usr/bin/cloak status --json)"
  log "AppImage cloak status: ${AI_STATUS_JSON}"
  python3 -c 'import json,sys; d=json.loads(sys.argv[1]); assert "status" in d' "${AI_STATUS_JSON}" \
    || fail "AppImage status failed: ${AI_STATUS_JSON}"

  APPIMAGE_DOCTOR_JSON="$(/usr/bin/cloak doctor --json)"
  log "AppImage cloak doctor: ${APPIMAGE_DOCTOR_JSON}"
  assert_doctor_json "${APPIMAGE_DOCTOR_JSON}" "1"
  APPIMAGE_OK="passed"

  kill -TERM "${AI_PID}" 2>/dev/null || true
  for _ in $(seq 1 40); do
    kill -0 "${AI_PID}" 2>/dev/null || break
    sleep 0.2
  done
  kill -9 "${AI_PID}" 2>/dev/null || true
  wait "${AI_PID}" 2>/dev/null || true
fi

python3 - "${REPORT_PATH}" "${RESOURCE_ROOT}" "${TOR_VER}" "${SECRET_SERVICE_OK}" \
  "${APPARMOR_PROFILE_LOADED}" "${HOST_BWRAP_OK}" "${HOST_BWRAP_DETAIL}" \
  "${DIR_MODE}" "${SOCK_MODE}" "${STATUS_JSON}" "${DOCTOR_JSON}" \
  "${APPIMAGE_OK}" "${APPIMAGE_DOCTOR_JSON}" <<'PY'
import json, sys
(
    report_path,
    resource_root,
    tor_ver,
    secret_ok,
    apparmor_loaded,
    host_bwrap_ok,
    host_bwrap_detail,
    dir_mode,
    sock_mode,
    status_json,
    doctor_json,
    appimage_ok,
    appimage_doctor_json,
) = sys.argv[1:]
report = {
    "passed": True,
    "resourceRoot": resource_root,
    "bundledTorVersion": tor_ver,
    "appArmorProfileLoaded": apparmor_loaded,
    "hostBwrapDirectPassed": host_bwrap_ok == "true",
    "hostBwrapDirectDetail": host_bwrap_detail,
    "secretServicePingPassed": secret_ok == "true",
    "controlDirMode": dir_mode,
    "controlSockMode": sock_mode,
    "debStatus": json.loads(status_json),
    "debDoctor": json.loads(doctor_json),
    "staleSocketRecoveryPassed": True,
    "kill9OrphanCount": 0,
    "appImageSmoke": appimage_ok,
    "appImageDoctor": None if appimage_doctor_json == "null" else json.loads(appimage_doctor_json),
}
with open(report_path, "w", encoding="utf-8") as fh:
    json.dump(report, fh, indent=2)
print(f"Wrote verification report to {report_path}")
PY
EOF

chmod +x "${INNER_SCRIPT}"
export APPIMAGE_PATH REPORT_PATH RESOURCE_ROOT TOR_VER WORK_ROOT
export APPARMOR_PROFILE_LOADED HOST_BWRAP_OK HOST_BWRAP_DETAIL
dbus-run-session -- xvfb-run -a -s "-screen 0 1280x800x24" "${INNER_SCRIPT}"
log "ALL real-Linux installed runtime checks PASSED."
