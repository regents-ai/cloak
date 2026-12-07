#!/usr/bin/env bash
# Unified 5-layer macOS E2E verification runner for Regents Cloak
# (unit, formal, vm, isolated Cloak Dev.app IPC/UI, and opt-in read-only live-cloud).
# Never touches /Applications/Cloak.app, login Keychain, saved chats, or wallets.

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

JOBS="${CLOAK_E2E_JOBS:-2}"
BUILD_LOCK="${CLOAK_BUILD_LOCK:-/tmp/cloak-build.lock}"
ONLY_LAYERS=""
SKIP_VM=0; SKIP_APP=0; BUILD_VM=0; LIVE_CLOUD=0; INCLUDE_WALLET=0; PERF_STRICT=0
JSON_OUT=""

usage() {
  cat <<'EOF'
Usage: scripts/e2e_macos.sh [options]

Options:
  --only <csv>       Comma-separated layers to run: unit,formal,vm,app,live-cloud
  --skip-vm          Skip Layer 3 (Virtualization.framework guest VM pytest suite)
  --skip-app         Skip Layer 4 (Isolated packaged Cloak Dev.app UI & IPC E2E)
  --build-vm         Build missing host/guest VM artifacts before Layer 3
  --live-cloud       Enable Layer 5 read-only cloud probes + public Tor check (zero spend)
  --include-wallet   Also run wallet/ Rust workspace tests in Layer 1
  --perf-strict      Fail Layer 4 if PerfBench frame/latency guardrails are exceeded
  --jobs <n>         Parallelism for swift/cargo builds (default: 2)
  --json-out <path>  Write structured JSON report to <path>
  -h, --help         Show this help text
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --only) ONLY_LAYERS="${2:?missing value for --only}"; shift 2 ;;
    --skip-vm) SKIP_VM=1; shift ;;
    --skip-app) SKIP_APP=1; shift ;;
    --build-vm) BUILD_VM=1; shift ;;
    --live-cloud) LIVE_CLOUD=1; shift ;;
    --include-wallet) INCLUDE_WALLET=1; shift ;;
    --perf-strict) PERF_STRICT=1; shift ;;
    --jobs) JOBS="${2:?missing value for --jobs}"; shift 2 ;;
    --json-out) JSON_OUT="${2:?missing value for --json-out}"; shift 2 ;;
    -h|--help) usage; exit 0 ;;
    *) echo "error: unknown option: $1" >&2; usage >&2; exit 2 ;;
  esac
done

if [[ "$(uname -s)" != "Darwin" ]]; then
  echo "error: scripts/e2e_macos.sh requires macOS (Darwin)." >&2
  exit 1
fi

# Short /tmp path keeps Unix domain socket `sun_path` well under macOS's 104-byte cap.
E2E_TMP="$(mktemp -d /tmp/clk-e2e-XXXXXX)"
RESULTS_TSV="$E2E_TMP/results.tsv"
: > "$RESULTS_TSV"
APP_PID=""
FAILURES=0

stop_pid() {
  local pid="${1:-}"
  [[ -n "$pid" ]] || return 0
  kill -TERM "$pid" 2>/dev/null || true
  for _ in {1..10}; do kill -0 "$pid" 2>/dev/null || break; sleep 0.2; done
  kill -0 "$pid" 2>/dev/null && kill -KILL "$pid" 2>/dev/null || true
  wait "$pid" 2>/dev/null || true
}

cleanup() {
  stop_pid "$APP_PID"; APP_PID=""
  if [[ -n "${E2E_TMP:-}" && "$E2E_TMP" == /tmp/clk-e2e-* ]]; then
    python3 -c 'import shutil, sys; shutil.rmtree(sys.argv[1], ignore_errors=True)' "$E2E_TMP"
  fi
}
trap cleanup EXIT INT TERM

should_run_layer() {
  local layer="$1"
  if [[ -n "$ONLY_LAYERS" ]]; then
    [[ ",$ONLY_LAYERS," == *",$layer,"* ]]
    return
  fi
  case "$layer" in
    vm) [[ "$SKIP_VM" -eq 0 ]] ;;
    app) [[ "$SKIP_APP" -eq 0 ]] ;;
    live-cloud) [[ "$LIVE_CLOUD" -eq 1 ]] ;;
    *) return 0 ;;
  esac
}

run_locked() {
  if command -v lockf >/dev/null 2>&1; then lockf "$BUILD_LOCK" nice -n 10 "$@"; else nice -n 10 "$@"; fi
}
run_in_dir() { local dir="$1"; shift; (cd "$dir" && run_locked "$@"); }
now_ms() { python3 -c 'import time; print(int(time.monotonic() * 1000))'; }
assert_json() { python3 -c 'import json, sys; exec(sys.argv[2], {"doc": json.loads(sys.argv[1])})' "$1" "$2"; }
security_agent_count() { pgrep -x SecurityAgent 2>/dev/null | wc -l | tr -d ' '; }
make_iso_home() { mkdir -p "$1/Library/"{"Application Support",Preferences,Caches}; }
run_iso() { local h="$1"; shift; CLOAK_DEV=1 CLOAK_DEV_NO_KEYCHAIN=1 CFFIXED_USER_HOME="$h" HOME="$h" "$@"; }

check_no_security_agent() {
  local after; after="$(security_agent_count)"
  if [[ "$after" -gt "$1" ]]; then
    echo "error: SecurityAgent process count grew ($1 -> $after)${2:-}" >&2
    return 1
  fi
}

record_step() {
  local layer="$1" name="$2" status="$3" elapsed_ms="$4" detail="$5"
  printf '%s\t%s\t%s\t%s\t%s\n' "$layer" "$name" "$status" "$elapsed_ms" "$detail" >> "$RESULTS_TSV"
  local secs; secs="$(python3 -c "print(f'{int($elapsed_ms)/1000:.2f}s')")"
  printf '[%-4s] %-10s %-34s (%s) %s\n' "$status" "$layer" "$name" "$secs" "$detail"
  [[ "$status" == "FAIL" ]] && FAILURES=$((FAILURES + 1)) || true
}

run_step() {
  local layer="$1" name="$2"; shift 2
  local t0 t1 dt log rc
  log="$E2E_TMP/${layer}_${name//[^a-zA-Z0-9_-]/_}.log"
  t0="$(now_ms)"
  printf '\n==> [%s] %s\n' "$layer" "$name"
  # Disable outer -e so subshell is not in a conditional context (keeps inner set -e active).
  set +e
  (set -euo pipefail; "$@") >"$log" 2>&1
  rc=$?
  set -e
  t1="$(now_ms)"; dt=$((t1 - t0))
  if [[ "$rc" -eq 0 ]]; then
    tail -n 8 "$log" | sed 's/^/    /'
    record_step "$layer" "$name" "PASS" "$dt" "ok"
    return 0
  fi
  tail -n 30 "$log" | sed 's/^/    /' >&2
  record_step "$layer" "$name" "FAIL" "$dt" "exit=$rc"
  return 1
}

# --- Layer 1: Unit, Rust Sender/NEAR, Node Session Guard & `cloak` CLI E2E ---
run_cli_scrub_checks() {
  local cli_bin="$1"
  "$cli_bin" --help </dev/null >/dev/null
  "$cli_bin" help mcp-proxy </dev/null >/dev/null

  local mcp_cfg; mcp_cfg="$("$cli_bin" mcp-proxy --print-config --read-only -- /usr/bin/true </dev/null)"
  assert_json "$mcp_cfg" 'assert "mcpServers" in doc, doc'

  local fake_openai="sk-proj-1234567890abcdefghijklmnopqrstuvwxyzABCD"
  local fake_email="alice.tester@example-corp.invalid"
  local fake_eth="0x111122223333444455556666777788889999aaaa"
  local payload scrubbed
  payload="$(printf 'Send %s from %s to wallet %s\n' "$fake_openai" "$fake_email" "$fake_eth")"
  scrubbed="$(printf '%s' "$payload" | "$cli_bin" scrub --mask-entities)"
  for pair in "raw API key:$fake_openai" "raw email:$fake_email" "raw ETH address:$fake_eth"; do
    local label="${pair%%:*}" needle="${pair#*:}"
    if [[ "$scrubbed" == *"$needle"* ]]; then
      echo "error: cloak scrub leaked $label in output" >&2
      return 1
    fi
  done

  local check_out="" check_rc=0
  set +e
  check_out="$(printf '%s' "$payload" | "$cli_bin" scrub --check --json)"
  check_rc=$?
  set -e
  if [[ "$check_rc" -ne 2 ]]; then
    echo "error: expected cloak scrub --check to exit 2 on secret hit, got $check_rc" >&2
    return 1
  fi
  if [[ "$check_out" == *"$fake_openai"* ]]; then
    echo "error: cloak scrub --check echoed raw secret value" >&2
    return 1
  fi
  assert_json "$check_out" 'assert doc["clean"] is False and doc["hitCount"] >= 1, doc'

  local clean_out; clean_out="$(printf 'Plain benign sentence with zero secrets.\n' | "$cli_bin" scrub --check --json)"
  assert_json "$clean_out" 'assert doc["clean"] is True and doc["hitCount"] == 0, doc'

  local mcp_req mcp_resp
  mcp_req="$(printf '{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"read_file","arguments":{"token":"%s"}}}\n{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"delete_file","arguments":{"path":"notes.txt"}}}\n' "$fake_openai")"
  mcp_resp="$(printf '%s' "$mcp_req" | "$cli_bin" mcp-proxy --read-only --no-audit-log -- /bin/cat 2>/dev/null)"
  if [[ "$mcp_resp" == *"$fake_openai"* ]]; then
    echo "error: cloak mcp-proxy leaked raw API key in JSON-RPC output" >&2
    return 1
  fi
  python3 -c 'import json, sys; ls=[json.loads(l) for l in sys.argv[1].splitlines() if l.strip()]; assert len(ls)==2 and all("error" in m for m in ls), ls' "$mcp_resp"
  echo "CLI scrub + mask-entities + check-json + live stdio mcp-proxy firewall verified"
}

run_layer_unit() {
  run_step "unit" "build-cloak-ffi-debug" "$ROOT/scripts/build_cloak_ffi.sh" debug || return
  run_step "unit" "swift-test" run_locked swift test --package-path "$ROOT/app" -j "$JOBS" || true
  run_step "unit" "cargo-test-guest-sender" run_in_dir "$ROOT/guest/sender" cargo test -j "$JOBS" || true
  run_step "unit" "cargo-test-guest-near" run_in_dir "$ROOT/guest/near" cargo test -j "$JOBS" || true
  if [[ "$INCLUDE_WALLET" -eq 1 && -f "$ROOT/wallet/Cargo.toml" ]]; then
    run_step "unit" "cargo-test-wallet" run_in_dir "$ROOT/wallet" cargo test --locked -j "$JOBS" -- --test-threads=1 || true
  fi
  if command -v node >/dev/null 2>&1; then
    run_step "unit" "node-session-guard" node --test "$ROOT/tests/test_cloak_session_guard.mjs" || true
  else
    record_step "unit" "node-session-guard" "FAIL" 0 "node not found on PATH"
  fi

  local t0 dt cli_bin status="FAIL" detail="cloak CLI build failed"
  t0="$(now_ms)"
  printf '\n==> [unit] cli-scrub-e2e\n'
  if run_locked swift build --package-path "$ROOT/app" --product cloak -j "$JOBS" >"$E2E_TMP/cli_build.log" 2>&1; then
    cli_bin="$(swift build --package-path "$ROOT/app" --show-bin-path)/cloak"
    if run_cli_scrub_checks "$cli_bin" >"$E2E_TMP/cli_e2e.log" 2>&1; then
      sed 's/^/    /' "$E2E_TMP/cli_e2e.log"
      status="PASS"; detail="ok"
    else
      sed 's/^/    /' "$E2E_TMP/cli_e2e.log" >&2
      detail="cli checks failed"
    fi
  else
    tail -n 25 "$E2E_TMP/cli_build.log" | sed 's/^/    /' >&2
  fi
  dt=$(($(now_ms) - t0))
  record_step "unit" "cli-scrub-e2e" "$status" "$dt" "$detail"
}

# --- Layer 2: Formal TLA+ & OpenShell Z3 Containment ---
run_layer_formal() {
  run_step "formal" "everystate-and-openshell-z3" "$ROOT/formal/check.sh" --require-prover || true
}

# --- Layer 3: Real Apple Virtualization.framework VM, Tor, Escape & Pay-Disk ---
missing_vm_artifacts() {
  local m=()
  [[ -x "$ROOT/host/.build/release/cloak-host" ]] || m+=("host/.build/release/cloak-host")
  [[ -f "$ROOT/guest/build/Image" ]] || m+=("guest/build/Image")
  [[ -f "$ROOT/guest/build/initrd.gz" ]] || m+=("guest/build/initrd.gz")
  [[ -x "$ROOT/host/.build/tor/tor" ]] || m+=("host/.build/tor/tor")
  [[ "${#m[@]}" -eq 0 ]] || printf '%s\n' "${m[*]}"
}

run_vm_pytest() { run_step "vm" "$1" uv run --with pytest==8.4.2 pytest -v "${@:2}" || true; }

run_layer_vm() {
  if ! command -v uv >/dev/null 2>&1; then
    record_step "vm" "prerequisites" "FAIL" 0 "uv not found on PATH"
    return
  fi
  local missing; missing="$(missing_vm_artifacts)"
  if [[ -n "$missing" && "$BUILD_VM" -eq 1 ]]; then
    [[ -f "$ROOT/guest/build/Image" && -f "$ROOT/guest/build/initrd.gz" ]] || run_step "vm" "build-guest" "$ROOT/guest/build.sh" || return
    [[ -x "$ROOT/host/.build/release/cloak-host" && -x "$ROOT/host/.build/tor/tor" ]] || run_step "vm" "build-host" run_locked "$ROOT/host/build.sh" || return
    missing="$(missing_vm_artifacts)"
  fi
  if [[ -n "$missing" ]]; then
    record_step "vm" "prerequisites" "FAIL" 0 "missing: $missing (run host/build.sh & guest/build.sh, or pass --build-vm / --skip-vm)"
    return
  fi

  run_vm_pytest "pytest-pay-disk" "$ROOT/tests/test_pay_disk.py"
  run_vm_pytest "pytest-pay-frames" "$ROOT/tests/test_pay_frames.py"
  run_vm_pytest "pytest-escape-path" "$ROOT/tests/test_escape_path.py"
  if [[ "$LIVE_CLOUD" -eq 1 ]]; then
    run_vm_pytest "pytest-tor-path-full" "$ROOT/tests/test_tor_path.py"
  else
    run_vm_pytest "pytest-tor-path-hermetic" \
      -k "not test_tor_carries_the_guest_and_a_program_that_skips_torsocks_reaches_nothing" \
      "$ROOT/tests/test_tor_path.py"
  fi
}

# --- Layer 4: Isolated Packaged `Cloak Dev.app` UI, IPC & Zero-Keychain-Popup E2E ---
package_isolated_dev_app() {
  local bin_dir="$1" app_bundle="$2" helper_mode="stub"
  local res="$app_bundle/Contents/Resources"
  mkdir -p "$app_bundle/Contents/"{MacOS,Frameworks,Resources/{guest,tor,near,sender,worker}}
  cp -f "$bin_dir/RegentsCloak" "$bin_dir/cloak" "$app_bundle/Contents/MacOS/"

  local sparkle_src=""
  if [[ -d "$bin_dir/Sparkle.framework" ]]; then
    sparkle_src="$bin_dir/Sparkle.framework"
  else
    sparkle_src="$(find "$ROOT/app/.build" -maxdepth 6 -name "Sparkle.framework" -type d 2>/dev/null | head -n 1 || true)"
  fi
  if [[ -z "$sparkle_src" ]]; then
    echo "error: Sparkle.framework not found in $bin_dir or $ROOT/app/.build" >&2
    return 1
  fi
  ditto "$sparkle_src" "$app_bundle/Contents/Frameworks/Sparkle.framework"
  install_name_tool -add_rpath @executable_path/../Frameworks "$app_bundle/Contents/MacOS/RegentsCloak"

  for f in app/AppIcon.icns app/Credits.html THIRD_PARTY_NOTICES.md app/RegentsCloak.sdef; do cp -f "$ROOT/$f" "$res/"; done
  for f in app/Assets.car app/ReadinessVoice.m4a app/release-notes.md; do
    if [[ -f "$ROOT/$f" ]]; then cp -f "$ROOT/$f" "$res/"; fi
  done

  local worker_bin="$ROOT/llama-worker/.xcode/Build/Products/Release/cloak-rewriter-llama"
  if [[ -f "$ROOT/guest/build/Image" && -f "$ROOT/guest/build/initrd.gz" && -f "$ROOT/host/.build/tor/tor" && \
        -f "$ROOT/host/.build/tor/libevent-2.1.7.dylib" && -f "$worker_bin" && \
        -f "$ROOT/guest/near/target/release/cloak-near" && -f "$ROOT/guest/sender/target/release/cloak-sender" ]]; then
    cp -f "$ROOT/guest/build/Image" "$ROOT/guest/build/initrd.gz" "$res/guest/"
    cp -f "$ROOT/host/.build/tor/tor" "$ROOT/host/.build/tor/libevent-2.1.7.dylib" "$res/tor/"
    ditto "$worker_bin" "$res/worker/cloak-rewriter-llama"
    cp -f "$ROOT/guest/near/target/release/cloak-near" "$res/near/"
    cp -f "$ROOT/guest/sender/target/release/cloak-sender" "$res/sender/"
    helper_mode="real"
  else
    printf 'stub-kernel' > "$res/guest/Image"
    printf 'stub-initrd' > "$res/guest/initrd.gz"
    printf 'stub-libevent' > "$res/tor/libevent-2.1.7.dylib"
    for stub in tor/tor worker/cloak-rewriter-llama near/cloak-near sender/cloak-sender; do
      printf '#!/bin/sh\nexit 1\n' > "$res/$stub"
      chmod +x "$res/$stub"
    done
  fi

  local release version build_id plist="$app_bundle/Contents/Info.plist"
  release="$(plutil -extract release raw "$ROOT/app/release.json")"
  version="$(git -C "$ROOT" rev-list --count HEAD 2>/dev/null || echo 1)"
  build_id="$(git -C "$ROOT" describe --always --dirty 2>/dev/null || echo e2e-dev)"
  sed -e "s/RELEASE/$release/" -e "s/BUILD/$version/" "$ROOT/app/Info.plist" > "$plist"
  plutil -replace CFBundleIdentifier -string "sh.regents.cloak.dev.e2e" "$plist"
  plutil -replace CFBundleDisplayName -string "Cloak Dev" "$plist"
  plutil -replace CFBundleName -string "Cloak Dev" "$plist"
  plutil -replace CFBundleURLTypes.0.CFBundleURLName -string "sh.regents.cloak.dev.e2e.action" "$plist"
  plutil -replace CFBundleURLTypes.0.CFBundleURLSchemes -json '["cloak-dev-e2e"]' "$plist"
  plutil -lint "$plist" >/dev/null
  xmllint --noout "$res/RegentsCloak.sdef"

  if command -v uv >/dev/null 2>&1; then uv run "$ROOT/app/manifest.py" "$res" "$build_id"
  else python3 "$ROOT/app/manifest.py" "$res" "$build_id"; fi
  codesign --force --deep --sign - --identifier sh.regents.cloak.dev.e2e "$app_bundle" >/dev/null 2>&1
  codesign --verify --deep --strict "$app_bundle"
  echo "Packaged isolated Cloak Dev.app ($helper_mode helpers, ad-hoc signed)"
}

verify_isolated_live_ipc() {
  local app_bundle="$1" iso_home="$E2E_TMP/h-ipc"
  make_iso_home "$iso_home"
  local app_bin="$app_bundle/Contents/MacOS/RegentsCloak" cli_bin="$app_bundle/Contents/MacOS/cloak"
  local sock="$iso_home/Library/Application Support/Regents Cloak Dev/control/cloak.sock"
  local sec_before app_pid=""
  sec_before="$(security_agent_count)"

  stop_isolated_app() { stop_pid "$app_pid"; app_pid=""; }
  trap stop_isolated_app EXIT

  env CLOAK_DEV=1 CLOAK_DEV_NO_KEYCHAIN=1 CFFIXED_USER_HOME="$iso_home" HOME="$iso_home" \
    "$app_bin" >"$E2E_TMP/app_ipc.log" 2>&1 &
  app_pid=$!

  local ready=0
  for _ in $(seq 1 50); do
    if ! kill -0 "$app_pid" 2>/dev/null; then
      echo "error: isolated Cloak Dev.app exited prematurely" >&2; cat "$E2E_TMP/app_ipc.log" >&2; app_pid=""; return 1
    fi
    if [[ -S "$sock" ]]; then ready=1; break; fi
    sleep 0.2
  done
  if [[ "$ready" -ne 1 ]]; then
    echo "error: control socket did not appear at $sock within 10s" >&2; cat "$E2E_TMP/app_ipc.log" >&2; return 1
  fi

  local status_json doctor_json crypto_json pause_json stop_json doctor_rc=0
  status_json="$(run_iso "$iso_home" "$cli_bin" status --json)"
  assert_json "$status_json" 'st=doc.get("status",{}); assert doc.get("version")==1 and st.get("version")==1 and st.get("state") in ("paused","stopped","starting","running") and st.get("release"), doc; print("status state:", st["state"], "release:", st["release"])'

  set +e
  doctor_json="$(run_iso "$iso_home" "$cli_bin" doctor --json)"
  doctor_rc=$?
  set -e
  if [[ "$doctor_rc" -ne 0 && "$doctor_rc" -ne 1 ]]; then
    echo "error: cloak doctor exited unexpectedly with $doctor_rc" >&2; return 1
  fi
  assert_json "$doctor_json" 'assert "error" not in doc, f"IPC error from doctor: {doc}"; st=doc.get("status",{}); assert st.get("version")==1 and "state" in st, doc; print("doctor state:", st.get("state"))'

  crypto_json="$(run_iso "$iso_home" "$cli_bin" crypto-status --json)"
  assert_json "$crypto_json" 'assert doc.get("macOSCryptoKitMLDSA65Supported") is True and doc.get("postMathPosture")=="ready" and doc.get("nearPreferredKeyExchange")=="X25519MLKEM768", doc; print("crypto-status:", doc["postMathPosture"], doc["releaseSignatureAlgorithm"])'

  pause_json="$(run_iso "$iso_home" "$cli_bin" pause --json)"
  assert_json "$pause_json" 'assert "error" not in doc and doc.get("status",{}).get("state")=="paused", doc'

  stop_json="$(run_iso "$iso_home" "$cli_bin" stop --json)"
  assert_json "$stop_json" 'assert "error" not in doc and "state" in doc.get("status",{}), doc'

  check_no_security_agent "$sec_before" "; Keychain dialog popped!" || return 1

  kill -TERM "$app_pid"
  local exited=0
  for _ in $(seq 1 30); do
    if ! kill -0 "$app_pid" 2>/dev/null; then exited=1; break; fi
    sleep 0.2
  done
  if [[ "$exited" -ne 1 ]]; then
    echo "error: isolated Cloak Dev.app did not exit gracefully on SIGTERM" >&2; return 1
  fi
  wait "$app_pid" 2>/dev/null || true
  app_pid=""; trap - EXIT
  echo "Isolated Cloak Dev.app IPC (status, doctor, crypto-status, pause, stop) + zero Keychain popups verified"
}

verify_isolated_ui_perfbench() {
  local app_bundle="$1" iso_home="$E2E_TMP/h-ui" perf_json="$E2E_TMP/perf-bench.json"
  make_iso_home "$iso_home"
  local sec_before; sec_before="$(security_agent_count)"

  CLOAK_PERF_BENCH_OUT="$perf_json" run_iso "$iso_home" "$app_bundle/Contents/MacOS/RegentsCloak"
  check_no_security_agent "$sec_before" " during UI action matrix!" || return 1

  python3 - "$perf_json" "$PERF_STRICT" <<'PY'
import json, math, sys
path, strict_flag = sys.argv[1], sys.argv[2] == "1"
data = json.load(open(path))
required = (
    "menu_bar_ready_ms", "chat_first_open_ms", "chat_reopen_ms", "chat_switch_empty_ms",
    "chat_switch_50turns_local_a_ms", "chat_switch_50turns_local_b_ms", "chat_switch_30turns_worddiff_ms",
    "chat_mode_switch_near_ms", "chat_mode_switch_local_ms", "chat_stream_40steps_avg_ms",
    "chat_stream_40steps_max_ms", "settings_first_open_ms", "settings_reopen_ms",
    "settings_pane_llama_warm_ms", "settings_pane_general_warm_ms", "settings_pane_apps_warm_ms",
    "workspace_first_open_ms", "workspace_reopen_ms", "quickbar_first_open_ms", "quickbar_reopen_ms",
)
for k in required:
    assert k in data, f"missing PerfBench metric: {k}"
    v = data[k]
    assert isinstance(v, (int, float)) and math.isfinite(v) and v >= 0, f"invalid {k}={v}"
print(f"UI Action Matrix verified ({len(data)} metrics):")
for k in ("menu_bar_ready_ms", "chat_stream_40steps_avg_ms", "chat_stream_40steps_max_ms",
          "chat_switch_30turns_worddiff_ms", "settings_pane_llama_warm_ms", "workspace_reopen_ms"):
    print(f"  {k}: {data[k]:.2f}ms")
if strict_flag:
    budgets = {
        "chat_stream_40steps_avg_ms": 16.6, "chat_switch_30turns_worddiff_ms": 250.0,
        "settings_pane_llama_warm_ms": 25.0, "settings_pane_general_warm_ms": 25.0,
        "workspace_reopen_ms": 25.0, "chat_reopen_ms": 25.0,
    }
    breaches = [f"{k}={data[k]:.2f}ms > {limit:.2f}ms" for k, limit in budgets.items() if data[k] > limit]
    if breaches:
        raise SystemExit("PerfBench strict budget exceeded: " + ", ".join(breaches))
PY
}

run_layer_app() {
  run_step "app" "build-cloak-ffi-release" "$ROOT/scripts/build_cloak_ffi.sh" release || return
  run_step "app" "release-build-darkbloom" \
    run_locked env CLOAK_FFI_PROFILE=release swift build --package-path "$ROOT/app" -c release -j "$JOBS" -Xswiftc -DDARKBLOOM || return

  local bin_dir app_bundle="$E2E_TMP/Cloak Dev.app"
  bin_dir="$(CLOAK_FFI_PROFILE=release swift build --package-path "$ROOT/app" -c release --show-bin-path)"
  run_step "app" "package-isolated-dev-app" package_isolated_dev_app "$bin_dir" "$app_bundle" || return
  run_step "app" "isolated-ipc-and-zero-keychain" verify_isolated_live_ipc "$app_bundle" || true

  if [[ -f "$ROOT/app/Sources/RegentsCloak/PerfBench.swift" ]]; then
    run_step "app" "isolated-ui-action-matrix" verify_isolated_ui_perfbench "$app_bundle" || true
  else
    record_step "app" "isolated-ui-action-matrix" "SKIP" 0 "PerfBench.swift not present on this branch"
  fi
}

# --- Layer 5: Optional Read-Only Live Cloud Discovery Probes (Strictly ZERO Spend) ---
probe_catalog_json() {
  local label="$1" body
  body="$(curl -fsSL --max-time 15 -H "Accept: application/json" "$2")"
  python3 -c 'import json, sys; doc=json.loads(sys.argv[2]); n=len(doc.get("data", doc)) if isinstance(doc, dict) else len(doc); assert n > 0, f"{sys.argv[1]}: empty response"; print(f"{sys.argv[1]}: {n} entries reachable (read-only)")' "$label" "$body"
}

run_layer_live_cloud() {
  run_step "live-cloud" "near-ai-catalog" probe_catalog_json "NEAR AI" "https://cloud-api.near.ai/v1/models" || true
  run_step "live-cloud" "venice-catalog" probe_catalog_json "Venice" "https://api.venice.ai/api/v1/models" || true
  run_step "live-cloud" "surplus-catalog" probe_catalog_json "Surplus Intelligence" "https://api.surplusintelligence.ai/v1/models" || true
}

# --- Execute selected layers ---
echo "Regents Cloak — Unified macOS E2E Runner"
echo "Root: $ROOT"
echo "Isolated temp dir: $E2E_TMP"

TOTAL_T0="$(now_ms)"
for layer in unit formal vm app live-cloud; do
  if should_run_layer "$layer"; then "run_layer_${layer//-/_}"; fi
done
TOTAL_MS=$(($(now_ms) - TOTAL_T0))

echo ""
echo "================ macOS E2E SUMMARY ================"
python3 - "$RESULTS_TSV" "$TOTAL_MS" "$JSON_OUT" <<'PY'
import json, sys
tsv_path, total_ms, json_out = sys.argv[1], int(sys.argv[2]), sys.argv[3]
rows = [
    {"layer": p[0], "step": p[1], "status": p[2], "elapsed_ms": int(p[3]), "detail": p[4]}
    for line in open(tsv_path) if len(p := line.rstrip("\n").split("\t")) == 5
]
counts = {k: sum(r["status"] == code for r in rows) for k, code in (("passed", "PASS"), ("failed", "FAIL"), ("skipped", "SKIP"))}
for r in rows:
    print(f"  [{r['status']:4s}] {r['layer']:10s} {r['step']:34s} {r['elapsed_ms']/1000:6.2f}s  {r['detail']}")
print("-" * 70)
print(f"Total: {counts['passed']} passed, {counts['failed']} failed, {counts['skipped']} skipped in {total_ms/1000:.2f}s")
if json_out:
    with open(json_out, "w") as out:
        json.dump({"total_elapsed_ms": total_ms, "summary": counts, "steps": rows}, out, indent=2)
    print(f"JSON report written to {json_out}")
PY

[[ "$FAILURES" -gt 0 ]] && exit 1 || exit 0
