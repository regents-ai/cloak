#!/usr/bin/env bash
# Unified 5-layer macOS E2E verification runner (unit, formal, vm, isolated Cloak Dev.app, opt-in live-cloud).
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"; cd "$ROOT"
JOBS="${CLOAK_E2E_JOBS:-2}"; BUILD_LOCK="${CLOAK_BUILD_LOCK:-/tmp/cloak-heavy-build.lock}"; ONLY_LAYERS=""; JSON_OUT=""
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
run_locked() {
  if command -v lockf >/dev/null 2>&1; then lockf -k "$BUILD_LOCK" nice -n 10 "$@"
  else nice -n 10 "$@"; fi
}
run_in_dir() { local d="$1"; shift; (cd "$d" && run_locked "$@"); }
now_ms() { python3 -c 'import time; print(int(time.monotonic() * 1000))'; }
assert_json() { python3 -c 'import json, sys; exec(sys.argv[2], {"doc": json.loads(sys.argv[1])})' "$1" "$2"; }
security_agent_count() { { pgrep -x SecurityAgent 2>/dev/null || true; } | wc -l | tr -d ' '; }
make_iso_home() { mkdir -p "$1/Library/"{"Application Support",Preferences,Caches}; }
isolate() {
  make_iso_home "$1"; mkdir -p "$1/data"
  unset CLOAK_IPC_SOCKET
  export CLOAK_DEV=1 CLOAK_DEV_LABEL=K CLOAK_DEV_NO_KEYCHAIN=1 CLOAK_DISABLE_MACOS_KEYCHAIN=1
  export CFFIXED_USER_HOME="$1" HOME="$1" XDG_CONFIG_HOME="$1" CLOAK_DATA_DIR="$1/data"
}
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

export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-/tmp/cloak-gpui-swarm-target}"
export CARGO_BUILD_JOBS="$JOBS"
CLI_BIN="$CARGO_TARGET_DIR/debug/cloak"
build_cli() { run_in_dir "$ROOT/core" cargo build --locked -p cloak-cli --bin cloak -j "$JOBS"; }
verify_isolated_cli() { isolate "$E2E_TMP/h-cli"; run_cli_scrub_checks "$CLI_BIN"; }

run_layer_unit() {
  run_step "unit" "cargo-test-desktop" run_in_dir "$ROOT/desktop" cargo test --locked --workspace --lib -j "$JOBS" || true
  run_step "unit" "cargo-test-guest-sender" run_in_dir "$ROOT/guest/sender" cargo test -j "$JOBS" || true
  run_step "unit" "cargo-test-guest-near" run_in_dir "$ROOT/guest/near" cargo test -j "$JOBS" || true
  [[ "$INCLUDE_WALLET" -eq 1 && -f "$ROOT/wallet/Cargo.toml" ]] && run_step "unit" "cargo-test-wallet" run_in_dir "$ROOT/wallet" cargo test --locked -j "$JOBS" -- --test-threads=1 || true
  if command -v node >/dev/null 2>&1; then run_step "unit" "node-session-guard" node --test "$ROOT/tests/test_cloak_session_guard.mjs" || true
  else record_step "unit" "node-session-guard" "FAIL" 0 "node not found on PATH"; fi
  run_step "unit" "build-cli" build_cli || return 0
  run_step "unit" "cli-scrub-e2e" verify_isolated_cli
}
run_layer_formal() { run_step "formal" "everystate-and-openshell-z3" "$ROOT/formal/check.sh" --require-prover || true; }

missing_vm_artifacts() {
  local m=(); [[ -x "$ROOT/host/.build/release/cloak-host" ]] || m+=("host/.build/release/cloak-host")
  [[ -f "$ROOT/guest/build/Image" ]] || m+=("guest/build/Image"); [[ -f "$ROOT/guest/build/initrd.gz" ]] || m+=("guest/build/initrd.gz")
  [[ -x "$ROOT/host/.build/tor/tor" ]] || m+=("host/.build/tor/tor"); [[ "${#m[@]}" -eq 0 ]] || printf '%s\n' "${m[*]}"
}
run_vm_pytest() { run_step "vm" "$1" uv run --with pytest==8.4.2 pytest -v "${@:2}" || true; }
run_layer_vm() {
  command -v uv >/dev/null 2>&1 || { record_step "vm" "prerequisites" "FAIL" 0 "uv not found on PATH"; return; }
  if [[ ! -x "$ROOT/host/.build/release/cloak-host" ]]; then
    record_step "vm" "legacy-host" "SKIP" 0 "These VM scenarios require the archived pre-GPUI host."
    return
  fi
  local missing; missing="$(missing_vm_artifacts)"
  if [[ -n "$missing" && "$BUILD_VM" -eq 1 ]]; then
    [[ -f "$ROOT/guest/build/Image" && -f "$ROOT/guest/build/initrd.gz" ]] || run_step "vm" "build-guest" "$ROOT/guest/build.sh" || return 0
    [[ -x "$ROOT/host/.build/tor/tor" ]] || run_step "vm" "build-host" run_locked "$ROOT/host/build.sh" || return 0
    missing="$(missing_vm_artifacts)"
  fi
  [[ -n "$missing" ]] && { record_step "vm" "prerequisites" "FAIL" 0 "missing: $missing (run host/build.sh & guest/build.sh, or pass --build-vm / --skip-vm)"; return; }
  run_vm_pytest "pytest-pay-disk" "$ROOT/tests/test_pay_disk.py"; run_vm_pytest "pytest-pay-frames" "$ROOT/tests/test_pay_frames.py"
  run_vm_pytest "pytest-escape-path" "$ROOT/tests/test_escape_path.py"
  if [[ "$LIVE_CLOUD" -eq 1 ]]; then run_vm_pytest "pytest-tor-path-full" "$ROOT/tests/test_tor_path.py"
  else run_vm_pytest "pytest-tor-path-hermetic" -k "not test_tor_carries_the_guest_and_a_program_that_skips_torsocks_reaches_nothing" "$ROOT/tests/test_tor_path.py"; fi
}

package_isolated_dev_app() {
  CLOAK_SIGN_IDENTITY=- CLOAK_GPUI_BUILD_LOCK="$BUILD_LOCK" CLOAK_SKIP_TOR_FETCH=1 \
    bash "$ROOT/desktop/scripts/build_macos_dev.sh" --debug --no-install --no-helpers --no-wallet --out-bundle "$1" K
}

verify_isolated_live_ipc() {
  local bin="$1/Contents/MacOS/cloak-desktop" h="$E2E_TMP/h-ipc" sec_before
  isolate "$h"
  sec_before="$(security_agent_count)"
  "$bin" --db-dir "$CLOAK_DATA_DIR" --wait-for-activation-json "$h/activate.json" &
  APP_PID=$!
  trap 'stop_pid "$APP_PID"' EXIT
  for _ in {1..75}; do
    [[ -s "$h/activate.ready" ]] && break
    kill -0 "$APP_PID" || return 1
    sleep 0.2
  done
  [[ -s "$h/activate.ready" && "$(cat "$h/activate.ready")" == "$APP_PID" ]] || return 1
  "$CLI_BIN" status --data-dir "$CLOAK_DATA_DIR" --json >"$h/status.json" || return 1
  "$bin" --db-dir "$CLOAK_DATA_DIR" --open-url 'cloak://local/benchmarks' || return 1
  wait "$APP_PID" || return 1
  trap - EXIT
  check_no_security_agent "$sec_before" || return 1
  python3 - "$h" "$APP_PID" <<'PY'
import json, pathlib, sys
root = pathlib.Path(sys.argv[1])
status = json.loads((root / "status.json").read_text())
handoff = json.loads((root / "activate.json").read_text())
assert status["source"] == "cloakd" and status["version"] == 1
assert status["pid"] == handoff["singleInstanceOwnerPid"] == int(sys.argv[2])
assert handoff["secondLaunchHandled"] and handoff["cleanClose"] and handoff["activeSphere"] == "sphere-local"
print("Desktop service status, second launch and clean exit verified")
PY
}

verify_isolated_ui_perfbench() {
  local bin="$1/Contents/MacOS/cloak-desktop" h="$E2E_TMP/h-ui" sec_before
  isolate "$h"
  sec_before="$(security_agent_count)"
  "$bin" --db-dir "$CLOAK_DATA_DIR" --smoke-window-json "$h/render.json" || return 1
  "$bin" --db-dir "$CLOAK_DATA_DIR" --perf-bench-json "$h/bench.json" || return 1
  check_no_security_agent "$sec_before" || return 1
  python3 - "$h" "$PERF_STRICT" <<'PY'
import json, math, pathlib, sys
root = pathlib.Path(sys.argv[1])
smoke = json.loads((root / "render.json").read_text())
data = json.loads((root / "bench.json").read_text())
assert smoke["firstRenderEntryObserved"] and smoke["cleanClose"]
assert data["usableComposerCharObserved"] and data["cleanClose"]
metrics = {key: data[key] for key in ("firstRenderEntryMs", "usableComposerReadyMs", "chatStream40stepsAvgMs", "chatStream40stepsMaxMs")}
metrics.update(data["sphereSwitchesMs"])
for key, value in metrics.items():
    assert math.isfinite(value) and value >= 0, f"invalid {key}"
    print(f"{key} {value:.2f} ms")
if sys.argv[2] == "1":
    limits = {"chatStream40stepsAvgMs": 16.6, "sphere-local": 25.0, "sphere-chat": 25.0}
    over = [f"{k}={metrics[k]:.2f}ms > {lim:.2f}ms" for k, lim in limits.items() if metrics[k] > lim]
    if over:
        raise SystemExit("PerfBench strict budget exceeded: " + ", ".join(over))
PY
}

run_layer_app() {
  local app_bundle="$E2E_TMP/Cloak Dev K.app"
  run_step "app" "build-cli" build_cli || return 0
  run_step "app" "package-isolated-dev-app" package_isolated_dev_app "$app_bundle" || return 0
  run_step "app" "isolated-ipc-and-zero-keychain" verify_isolated_live_ipc "$app_bundle" || true
  run_step "app" "isolated-ui-action-matrix" verify_isolated_ui_perfbench "$app_bundle" || true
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
