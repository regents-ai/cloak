#!/usr/bin/env bash
# Unified 5-layer macOS E2E verification runner (unit, formal, vm, isolated Cloak Dev.app, opt-in live-cloud).
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"; cd "$ROOT"
JOBS="${CLOAK_E2E_JOBS:-2}"; BUILD_LOCK="${CLOAK_BUILD_LOCK:-/tmp/cloak-build.lock}"; ONLY_LAYERS=""; JSON_OUT=""
SKIP_VM=0; SKIP_APP=0; BUILD_VM=0; LIVE_CLOUD=0; INCLUDE_WALLET=0; PERF_STRICT=0

usage() {
  cat <<'EOF'
Usage: scripts/e2e_macos.sh [--only unit,formal,vm,app,live-cloud] [--skip-vm] [--skip-app] [--build-vm] [--live-cloud] [--include-wallet] [--perf-strict] [--jobs N] [--json-out PATH]
EOF
}
while [[ $# -gt 0 ]]; do
  case "$1" in
    --only) ONLY_LAYERS="${2:?missing value for --only}"; shift 2 ;;
    --skip-vm) SKIP_VM=1; shift ;; --skip-app) SKIP_APP=1; shift ;; --build-vm) BUILD_VM=1; shift ;;
    --live-cloud) LIVE_CLOUD=1; shift ;; --include-wallet) INCLUDE_WALLET=1; shift ;; --perf-strict) PERF_STRICT=1; shift ;;
    --jobs) JOBS="${2:?missing value for --jobs}"; shift 2 ;; --json-out) JSON_OUT="${2:?missing value for --json-out}"; shift 2 ;;
    -h|--help) usage; exit 0 ;; *) echo "error: unknown option: $1" >&2; usage >&2; exit 2 ;;
  esac
done
[[ "$(uname -s)" == "Darwin" ]] || { echo "error: scripts/e2e_macos.sh requires macOS (Darwin)." >&2; exit 1; }

E2E_TMP="$(mktemp -d /tmp/clk-e2e-XXXXXX)"; RESULTS_TSV="$E2E_TMP/results.tsv"; : > "$RESULTS_TSV"; APP_PID=""; FAILURES=0
stop_pid() {
  local pid="${1:-}"; [[ -n "$pid" ]] || return 0; kill -TERM "$pid" 2>/dev/null || true
  for _ in {1..10}; do kill -0 "$pid" 2>/dev/null || break; sleep 0.2; done
  kill -0 "$pid" 2>/dev/null && kill -KILL "$pid" 2>/dev/null || true; wait "$pid" 2>/dev/null || true
}
cleanup() { stop_pid "$APP_PID"; APP_PID=""; [[ -n "${E2E_TMP:-}" && "$E2E_TMP" == /tmp/clk-e2e-* ]] && python3 -c 'import shutil, sys; shutil.rmtree(sys.argv[1], ignore_errors=True)' "$E2E_TMP"; }
trap cleanup EXIT INT TERM
should_run_layer() {
  [[ -n "$ONLY_LAYERS" ]] && { [[ ",$ONLY_LAYERS," == *",$1,"* ]]; return; }
  case "$1" in vm) [[ "$SKIP_VM" -eq 0 ]] ;; app) [[ "$SKIP_APP" -eq 0 ]] ;; live-cloud) [[ "$LIVE_CLOUD" -eq 1 ]] ;; *) return 0 ;; esac
}
run_locked() { command -v lockf >/dev/null 2>&1 && lockf "$BUILD_LOCK" nice -n 10 "$@" || nice -n 10 "$@"; }
run_in_dir() { local d="$1"; shift; (cd "$d" && run_locked "$@"); }
now_ms() { python3 -c 'import time; print(int(time.monotonic() * 1000))'; }
assert_json() { python3 -c 'import json, sys; exec(sys.argv[2], {"doc": json.loads(sys.argv[1])})' "$1" "$2"; }
security_agent_count() { pgrep -x SecurityAgent 2>/dev/null | wc -l | tr -d ' '; }
make_iso_home() { mkdir -p "$1/Library/"{"Application Support",Preferences,Caches}; }
run_iso() { local h="$1"; shift; CLOAK_DEV=1 CLOAK_DEV_NO_KEYCHAIN=1 CFFIXED_USER_HOME="$h" HOME="$h" "$@"; }
check_no_security_agent() { local after; after="$(security_agent_count)"; [[ "$after" -gt "$1" ]] && { echo "error: SecurityAgent process count grew ($1 -> $after)${2:-}" >&2; return 1; } || true; }
record_step() {
  printf '%s\t%s\t%s\t%s\t%s\n' "$1" "$2" "$3" "$4" "$5" >> "$RESULTS_TSV"
  printf '[%-4s] %-10s %-34s (%s) %s\n' "$3" "$1" "$2" "$(python3 -c "print(f'{int($4)/1000:.2f}s')")" "$5"
  [[ "$3" == "FAIL" ]] && FAILURES=$((FAILURES + 1)) || true
}
run_step() {
  local layer="$1" name="$2" t0 t1 dt log rc; shift 2
  log="$E2E_TMP/${layer}_${name//[^a-zA-Z0-9_-]/_}.log"; t0="$(now_ms)"; printf '\n==> [%s] %s\n' "$layer" "$name"
  set +e; (set -euo pipefail; "$@") >"$log" 2>&1; rc=$?; set -e
  dt=$(($(now_ms) - t0))
  if [[ "$rc" -eq 0 ]]; then tail -n 8 "$log" | sed 's/^/    /'; record_step "$layer" "$name" "PASS" "$dt" "ok"; return 0; fi
  tail -n 30 "$log" | sed 's/^/    /' >&2; record_step "$layer" "$name" "FAIL" "$dt" "exit=$rc"; return 1
}

run_cli_scrub_checks() {
  local cli_bin="$1" fake_openai="sk-proj-1234567890abcdefghijklmnopqrstuvwxyzABCD" fake_email="alice.tester@example-corp.invalid" fake_eth="0x111122223333444455556666777788889999aaaa"
  "$cli_bin" --help </dev/null >/dev/null; "$cli_bin" help mcp-proxy </dev/null >/dev/null
  assert_json "$("$cli_bin" mcp-proxy --print-config --read-only -- /usr/bin/true </dev/null)" 'assert "mcpServers" in doc, doc'
  local payload scrubbed; payload="$(printf 'Send %s from %s to wallet %s\n' "$fake_openai" "$fake_email" "$fake_eth")"
  scrubbed="$(printf '%s' "$payload" | "$cli_bin" scrub --mask-entities)"
  for pair in "raw API key:$fake_openai" "raw email:$fake_email" "raw ETH address:$fake_eth"; do
    [[ "$scrubbed" == *"${pair#*:}"* ]] && { echo "error: cloak scrub leaked ${pair%%:*} in output" >&2; return 1; }
  done
  local check_out="" check_rc=0; set +e; check_out="$(printf '%s' "$payload" | "$cli_bin" scrub --check --json)"; check_rc=$?; set -e
  [[ "$check_rc" -ne 2 ]] && { echo "error: expected cloak scrub --check to exit 2 on secret hit, got $check_rc" >&2; return 1; }
  [[ "$check_out" == *"$fake_openai"* ]] && { echo "error: cloak scrub --check echoed raw secret value" >&2; return 1; }
  assert_json "$check_out" 'assert doc["clean"] is False and doc["hitCount"] >= 1, doc'
  assert_json "$(printf 'Plain benign sentence with zero secrets.\n' | "$cli_bin" scrub --check --json)" 'assert doc["clean"] is True and doc["hitCount"] == 0, doc'
  local mcp_req mcp_resp
  mcp_req="$(printf '{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"read_file","arguments":{"token":"%s"}}}\n{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"delete_file","arguments":{"path":"notes.txt"}}}\n' "$fake_openai")"
  mcp_resp="$(printf '%s' "$mcp_req" | "$cli_bin" mcp-proxy --read-only --no-audit-log -- /bin/cat 2>/dev/null)"
  [[ "$mcp_resp" == *"$fake_openai"* ]] && { echo "error: cloak mcp-proxy leaked raw API key in JSON-RPC output" >&2; return 1; }
  python3 -c 'import json, sys; ls=[json.loads(l) for l in sys.argv[1].splitlines() if l.strip()]; assert len(ls)==2 and all("error" in m for m in ls), ls' "$mcp_resp"
  echo "CLI scrub + mask-entities + check-json + live stdio mcp-proxy firewall verified"
}

run_layer_unit() {
  run_step "unit" "build-cloak-ffi-debug" "$ROOT/scripts/build_cloak_ffi.sh" debug || return
  run_step "unit" "swift-test" run_locked swift test --package-path "$ROOT/app" -j "$JOBS" || true
  run_step "unit" "cargo-test-guest-sender" run_in_dir "$ROOT/guest/sender" cargo test -j "$JOBS" || true
  run_step "unit" "cargo-test-guest-near" run_in_dir "$ROOT/guest/near" cargo test -j "$JOBS" || true
  [[ "$INCLUDE_WALLET" -eq 1 && -f "$ROOT/wallet/Cargo.toml" ]] && run_step "unit" "cargo-test-wallet" run_in_dir "$ROOT/wallet" cargo test --locked -j "$JOBS" -- --test-threads=1 || true
  if command -v node >/dev/null 2>&1; then run_step "unit" "node-session-guard" node --test "$ROOT/tests/test_cloak_session_guard.mjs" || true
  else record_step "unit" "node-session-guard" "FAIL" 0 "node not found on PATH"; fi
  local t0 dt cli_bin status="FAIL" detail="cloak CLI build failed"; t0="$(now_ms)"; printf '\n==> [unit] cli-scrub-e2e\n'
  if run_locked swift build --package-path "$ROOT/app" --product cloak -j "$JOBS" >"$E2E_TMP/cli_build.log" 2>&1; then
    cli_bin="$(swift build --package-path "$ROOT/app" --show-bin-path)/cloak"
    if run_cli_scrub_checks "$cli_bin" >"$E2E_TMP/cli_e2e.log" 2>&1; then sed 's/^/    /' "$E2E_TMP/cli_e2e.log"; status="PASS"; detail="ok"
    else sed 's/^/    /' "$E2E_TMP/cli_e2e.log" >&2; detail="cli checks failed"; fi
  else tail -n 25 "$E2E_TMP/cli_build.log" | sed 's/^/    /' >&2; fi
  record_step "unit" "cli-scrub-e2e" "$status" "$(($(now_ms) - t0))" "$detail"
}
run_layer_formal() { run_step "formal" "everystate-and-openshell-z3" "$ROOT/formal/check.sh" --require-prover || true; }

missing_vm_artifacts() {
  local m=(); [[ -x "$ROOT/host/.build/release/cloak-host" ]] || m+=("host/.build/release/cloak-host")
  [[ -f "$ROOT/guest/build/Image" ]] || m+=("guest/build/Image"); [[ -f "$ROOT/guest/build/initrd.gz" ]] || m+=("guest/build/initrd.gz")
  [[ -x "$ROOT/host/.build/tor/tor" ]] || m+=("host/.build/tor/tor"); [[ "${#m[@]}" -eq 0 ]] || printf '%s\n' "${m[*]}"
}
run_vm_pytest() { run_step "vm" "$1" uv run --with pytest==9.2.0 pytest -v "${@:2}" || true; }
run_layer_vm() {
  command -v uv >/dev/null 2>&1 || { record_step "vm" "prerequisites" "FAIL" 0 "uv not found on PATH"; return; }
  local missing; missing="$(missing_vm_artifacts)"
  if [[ -n "$missing" && "$BUILD_VM" -eq 1 ]]; then
    [[ -f "$ROOT/guest/build/Image" && -f "$ROOT/guest/build/initrd.gz" ]] || run_step "vm" "build-guest" "$ROOT/guest/build.sh" || return
    [[ -x "$ROOT/host/.build/release/cloak-host" && -x "$ROOT/host/.build/tor/tor" ]] || run_step "vm" "build-host" run_locked "$ROOT/host/build.sh" || return
    missing="$(missing_vm_artifacts)"
  fi
  [[ -n "$missing" ]] && { record_step "vm" "prerequisites" "FAIL" 0 "missing: $missing (run host/build.sh & guest/build.sh, or pass --build-vm / --skip-vm)"; return; }
  run_vm_pytest "pytest-pay-disk" "$ROOT/tests/test_pay_disk.py"; run_vm_pytest "pytest-pay-frames" "$ROOT/tests/test_pay_frames.py"
  run_vm_pytest "pytest-escape-path" "$ROOT/tests/test_escape_path.py"
  if [[ "$LIVE_CLOUD" -eq 1 ]]; then run_vm_pytest "pytest-tor-path-full" "$ROOT/tests/test_tor_path.py"
  else run_vm_pytest "pytest-tor-path-hermetic" -k "not test_tor_carries_the_guest_and_a_program_that_skips_torsocks_reaches_nothing" "$ROOT/tests/test_tor_path.py"; fi
}

package_isolated_dev_app() {
  local bin_dir="$1" app_bundle="$2" helper_mode="stub" res="$2/Contents/Resources" sparkle_src=""
  mkdir -p "$app_bundle/Contents/"{MacOS,Frameworks,Resources/{guest,tor,near,sender,worker}}
  cp -f "$bin_dir/RegentsCloak" "$bin_dir/cloak" "$app_bundle/Contents/MacOS/"
  [[ -d "$bin_dir/Sparkle.framework" ]] && sparkle_src="$bin_dir/Sparkle.framework" || sparkle_src="$(find "$ROOT/app/.build" -maxdepth 6 -name "Sparkle.framework" -type d 2>/dev/null | head -n 1 || true)"
  [[ -n "$sparkle_src" ]] || { echo "error: Sparkle.framework not found in $bin_dir or $ROOT/app/.build" >&2; return 1; }
  ditto "$sparkle_src" "$app_bundle/Contents/Frameworks/Sparkle.framework"
  install_name_tool -add_rpath @executable_path/../Frameworks "$app_bundle/Contents/MacOS/RegentsCloak"
  for f in app/AppIcon.icns app/Credits.html THIRD_PARTY_NOTICES.md app/RegentsCloak.sdef; do cp -f "$ROOT/$f" "$res/"; done
  for f in app/Assets.car app/ReadinessVoice.m4a app/release-notes.md; do [[ -f "$ROOT/$f" ]] && cp -f "$ROOT/$f" "$res/"; done
  local worker_bin="$ROOT/llama-worker/.xcode/Build/Products/Release/cloak-rewriter-llama"
  if [[ -f "$ROOT/guest/build/Image" && -f "$ROOT/guest/build/initrd.gz" && -f "$ROOT/host/.build/tor/tor" && -f "$ROOT/host/.build/tor/libevent-2.1.7.dylib" && -f "$worker_bin" && -f "$ROOT/guest/near/target/release/cloak-near" && -f "$ROOT/guest/sender/target/release/cloak-sender" ]]; then
    cp -f "$ROOT/guest/build/Image" "$ROOT/guest/build/initrd.gz" "$res/guest/"; cp -f "$ROOT/host/.build/tor/tor" "$ROOT/host/.build/tor/libevent-2.1.7.dylib" "$res/tor/"
    ditto "$worker_bin" "$res/worker/cloak-rewriter-llama"; cp -f "$ROOT/guest/near/target/release/cloak-near" "$res/near/"; cp -f "$ROOT/guest/sender/target/release/cloak-sender" "$res/sender/"; helper_mode="real"
  else
    printf 'stub-kernel' > "$res/guest/Image"; printf 'stub-initrd' > "$res/guest/initrd.gz"; printf 'stub-libevent' > "$res/tor/libevent-2.1.7.dylib"
    for stub in tor/tor worker/cloak-rewriter-llama near/cloak-near sender/cloak-sender; do printf '#!/bin/sh\nexit 1\n' > "$res/$stub"; chmod +x "$res/$stub"; done
  fi
  local release version build_id plist="$app_bundle/Contents/Info.plist"
  release="$(plutil -extract release raw "$ROOT/app/release.json")"; version="$(git -C "$ROOT" rev-list --count HEAD 2>/dev/null || echo 1)"; build_id="$(git -C "$ROOT" describe --always --dirty 2>/dev/null || echo e2e-dev)"
  sed -e "s/RELEASE/$release/" -e "s/BUILD/$version/" "$ROOT/app/Info.plist" > "$plist"
  plutil -replace CFBundleIdentifier -string "sh.regents.cloak.dev.e2e" "$plist"; plutil -replace CFBundleDisplayName -string "Cloak Dev" "$plist"; plutil -replace CFBundleName -string "Cloak Dev" "$plist"
  plutil -replace CFBundleURLTypes.0.CFBundleURLName -string "sh.regents.cloak.dev.e2e.action" "$plist"; plutil -replace CFBundleURLTypes.0.CFBundleURLSchemes -json '["cloak-dev-e2e"]' "$plist"
  plutil -lint "$plist" >/dev/null; xmllint --noout "$res/RegentsCloak.sdef"
  command -v uv >/dev/null 2>&1 && uv run "$ROOT/app/manifest.py" "$res" "$build_id" || python3 "$ROOT/app/manifest.py" "$res" "$build_id"
  codesign --force --deep --sign - --identifier sh.regents.cloak.dev.e2e "$app_bundle" >/dev/null 2>&1; codesign --verify --deep --strict "$app_bundle"
  echo "Packaged isolated Cloak Dev.app ($helper_mode helpers, ad-hoc signed)"
}

verify_isolated_live_ipc() {
  local app_bundle="$1" iso_home="$E2E_TMP/h-ipc" app_bin="$1/Contents/MacOS/RegentsCloak" cli_bin="$1/Contents/MacOS/cloak"
  make_iso_home "$iso_home"; local sock="$iso_home/Library/Application Support/Regents Cloak Dev/control/cloak.sock" sec_before app_pid=""
  sec_before="$(security_agent_count)"; stop_isolated_app() { stop_pid "$app_pid"; app_pid=""; }; trap stop_isolated_app EXIT
  env CLOAK_DEV=1 CLOAK_DEV_NO_KEYCHAIN=1 CFFIXED_USER_HOME="$iso_home" HOME="$iso_home" "$app_bin" >"$E2E_TMP/app_ipc.log" 2>&1 &
  app_pid=$!; local ready=0
  for _ in $(seq 1 50); do
    kill -0 "$app_pid" 2>/dev/null || { echo "error: isolated Cloak Dev.app exited prematurely" >&2; cat "$E2E_TMP/app_ipc.log" >&2; app_pid=""; return 1; }
    [[ -S "$sock" ]] && { ready=1; break; }; sleep 0.2
  done
  [[ "$ready" -eq 1 ]] || { echo "error: control socket did not appear at $sock within 10s" >&2; cat "$E2E_TMP/app_ipc.log" >&2; return 1; }
  assert_json "$(run_iso "$iso_home" "$cli_bin" status --json)" 'st=doc.get("status",{}); assert doc.get("version")==1 and st.get("version")==1 and st.get("state") in ("paused","stopped","starting","running") and st.get("release"), doc; print("status state:", st["state"], "release:", st["release"])'
  local doctor_json doctor_rc=0; set +e; doctor_json="$(run_iso "$iso_home" "$cli_bin" doctor --json)"; doctor_rc=$?; set -e
  [[ "$doctor_rc" -ne 0 && "$doctor_rc" -ne 1 ]] && { echo "error: cloak doctor exited unexpectedly with $doctor_rc" >&2; return 1; }
  assert_json "$doctor_json" 'assert "error" not in doc, f"IPC error from doctor: {doc}"; st=doc.get("status",{}); assert st.get("version")==1 and "state" in st, doc; print("doctor state:", st.get("state"))'
  assert_json "$(run_iso "$iso_home" "$cli_bin" crypto-status --json)" 'assert doc.get("macOSCryptoKitMLDSA65Supported") is True and doc.get("postMathPosture")=="ready" and doc.get("nearPreferredKeyExchange")=="X25519MLKEM768", doc; print("crypto-status:", doc["postMathPosture"], doc["releaseSignatureAlgorithm"])'
  assert_json "$(run_iso "$iso_home" "$cli_bin" pause --json)" 'assert "error" not in doc and doc.get("status",{}).get("state")=="paused", doc'
  assert_json "$(run_iso "$iso_home" "$cli_bin" stop --json)" 'assert "error" not in doc and "state" in doc.get("status",{}), doc'
  check_no_security_agent "$sec_before" "; Keychain dialog popped!" || return 1
  kill -TERM "$app_pid"; local exited=0
  for _ in $(seq 1 30); do kill -0 "$app_pid" 2>/dev/null || { exited=1; break; }; sleep 0.2; done
  [[ "$exited" -eq 1 ]] || { echo "error: isolated Cloak Dev.app did not exit gracefully on SIGTERM" >&2; return 1; }
  wait "$app_pid" 2>/dev/null || true; app_pid=""; trap - EXIT
  echo "Isolated Cloak Dev.app IPC (status, doctor, crypto-status, pause, stop) + zero Keychain popups verified"
}

verify_isolated_ui_perfbench() {
  local app_bundle="$1" iso_home="$E2E_TMP/h-ui" perf_json="$E2E_TMP/perf-bench.json" sec_before; make_iso_home "$iso_home"; sec_before="$(security_agent_count)"
  CLOAK_PERF_BENCH_OUT="$perf_json" run_iso "$iso_home" "$app_bundle/Contents/MacOS/RegentsCloak"
  check_no_security_agent "$sec_before" " during UI action matrix!" || return 1
  python3 - "$perf_json" "$PERF_STRICT" <<'PY'
import json, math, sys
data, strict_flag = json.load(open(sys.argv[1])), sys.argv[2] == "1"
required = ("menu_bar_ready_ms", "chat_first_open_ms", "chat_reopen_ms", "chat_switch_empty_ms", "chat_switch_50turns_local_a_ms", "chat_switch_50turns_local_b_ms", "chat_switch_30turns_worddiff_ms", "chat_mode_switch_near_ms", "chat_mode_switch_local_ms", "chat_stream_40steps_avg_ms", "chat_stream_40steps_max_ms", "settings_first_open_ms", "settings_reopen_ms", "main_sphere_local_warm_ms", "general_tab_preferences_warm_ms", "main_sphere_apps_warm_ms", "workspace_first_open_ms", "workspace_reopen_ms", "quickbar_first_open_ms", "quickbar_reopen_ms")
for k in required: assert k in data and isinstance(data[k], (int, float)) and math.isfinite(data[k]) and data[k] >= 0, f"invalid {k}"
print(f"UI Action Matrix verified ({len(data)} metrics):")
for k in ("menu_bar_ready_ms", "chat_stream_40steps_avg_ms", "chat_stream_40steps_max_ms", "chat_switch_30turns_worddiff_ms", "main_sphere_local_warm_ms", "workspace_reopen_ms"): print(f"  {k}: {data[k]:.2f}ms")
if strict_flag:
    budgets = {"chat_stream_40steps_avg_ms": 16.6, "chat_switch_30turns_worddiff_ms": 250.0, "main_sphere_local_warm_ms": 25.0, "general_tab_preferences_warm_ms": 25.0, "workspace_reopen_ms": 25.0, "chat_reopen_ms": 25.0}
    breaches = [f"{k}={data[k]:.2f}ms > {lim:.2f}ms" for k, lim in budgets.items() if data[k] > lim]
    if breaches: raise SystemExit("PerfBench strict budget exceeded: " + ", ".join(breaches))
PY
}

run_layer_app() {
  run_step "app" "build-cloak-ffi-release" "$ROOT/scripts/build_cloak_ffi.sh" release || return
  run_step "app" "release-build-darkbloom" run_locked env CLOAK_FFI_PROFILE=release swift build --package-path "$ROOT/app" -c release -j "$JOBS" -Xswiftc -DDARKBLOOM || return
  local bin_dir app_bundle="$E2E_TMP/Cloak Dev.app"
  bin_dir="$(CLOAK_FFI_PROFILE=release swift build --package-path "$ROOT/app" -c release --show-bin-path)"
  run_step "app" "package-isolated-dev-app" package_isolated_dev_app "$bin_dir" "$app_bundle" || return
  run_step "app" "isolated-ipc-and-zero-keychain" verify_isolated_live_ipc "$app_bundle" || true
  if [[ -f "$ROOT/app/Sources/RegentsCloak/Dev/PerfBench.swift" || -f "$ROOT/app/Sources/RegentsCloak/PerfBench.swift" ]]; then run_step "app" "isolated-ui-action-matrix" verify_isolated_ui_perfbench "$app_bundle" || true
  else record_step "app" "isolated-ui-action-matrix" "SKIP" 0 "PerfBench.swift not present on this branch"; fi
}

probe_catalog_json() {
  local body; body="$(curl -fsSL --max-time 15 -H "Accept: application/json" "$2")"
  python3 -c 'import json, sys; doc=json.loads(sys.argv[2]); n=len(doc.get("data", doc)) if isinstance(doc, dict) else len(doc); assert n > 0, f"{sys.argv[1]}: empty response"; print(f"{sys.argv[1]}: {n} entries reachable (read-only)")' "$1" "$body"
}
run_layer_live_cloud() {
  run_step "live-cloud" "near-ai-catalog" probe_catalog_json "NEAR AI" "https://cloud-api.near.ai/v1/models" || true
  run_step "live-cloud" "venice-catalog" probe_catalog_json "Venice" "https://api.venice.ai/api/v1/models" || true
  run_step "live-cloud" "surplus-catalog" probe_catalog_json "Surplus Intelligence" "https://api.surplusintelligence.ai/v1/models" || true
}

echo "Regents Cloak — Unified macOS E2E Runner"; echo "Root: $ROOT"; echo "Isolated temp dir: $E2E_TMP"
TOTAL_T0="$(now_ms)"
for layer in unit formal vm app live-cloud; do should_run_layer "$layer" && "run_layer_${layer//-/_}"; done
TOTAL_MS=$(($(now_ms) - TOTAL_T0))
printf '\n================ macOS E2E SUMMARY ================\n'
python3 - "$RESULTS_TSV" "$TOTAL_MS" "$JSON_OUT" <<'PY'
import json, sys
rows = [{"layer": p[0], "step": p[1], "status": p[2], "elapsed_ms": int(p[3]), "detail": p[4]} for line in open(sys.argv[1]) if len(p := line.rstrip("\n").split("\t")) == 5]
counts = {k: sum(r["status"] == code for r in rows) for k, code in (("passed", "PASS"), ("failed", "FAIL"), ("skipped", "SKIP"))}
for r in rows: print(f"  [{r['status']:4s}] {r['layer']:10s} {r['step']:34s} {r['elapsed_ms']/1000:6.2f}s  {r['detail']}")
print("-" * 70); print(f"Total: {counts['passed']} passed, {counts['failed']} failed, {counts['skipped']} skipped in {int(sys.argv[2])/1000:.2f}s")
if sys.argv[3]: open(sys.argv[3], "w").write(json.dumps({"total_elapsed_ms": int(sys.argv[2]), "summary": counts, "steps": rows}, indent=2)); print(f"JSON report written to {sys.argv[3]}")
PY
[[ "$FAILURES" -gt 0 ]] && exit 1 || exit 0
