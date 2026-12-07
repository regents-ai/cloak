#!/usr/bin/env bash
# Unified macOS End-to-End Verification Runner for Regents Cloak.
#
# Runs all 5 verification layers cleanly on Apple Silicon macOS without
# touching production /Applications/Cloak.app, the user's login Keychain,
# saved chats, or wallets:
#
#   1. unit       Swift tests (CloakTests), Rust guest/sender & guest/near tests,
#                 Node Pi session-guard suite, and `cloak` CLI scrub/help E2E.
#   2. formal     EveryState TLA+ state-machine specs + OpenShell Z3 proofs.
#   3. vm         Real Apple Virtualization.framework guest VM tests via pytest:
#                 encrypted pay-disk, pay-frames, hostile escape paths, Tor relay.
#                 (Hermetic by default; `--live-cloud` enables the 1 public Tor check.)
#   4. app        Isolated ad-hoc-signed `Cloak Dev.app` packaged into /tmp/clk-e2e-*,
#                 launched with CLOAK_DEV=1 CLOAK_DEV_NO_KEYCHAIN=1 and short isolated
#                 HOME/CFFIXED_USER_HOME, verifying live `cloak` CLI <-> `cloak.sock`
#                 IPC (`status`, `doctor`, `crypto-status`, `pause`, `stop`), SDEF/plist
#                 validity, zero SecurityAgent Keychain popups, and full UI action matrix
#                 when PerfBench (`CLOAK_PERF_BENCH_OUT`) is compiled in.
#   5. live-cloud (Opt-in via `--live-cloud`) Read-only unauthenticated model catalog
#                 probes (NEAR AI, Venice, Surplus) + real public Tor circuit check.
#                 Strictly zero API keys read, zero prompts billed, zero wallet sends.
#
# Optional:
#   --include-wallet  Also run `wallet/` Rust workspace tests in Layer 1.
#
# Usage:
#   scripts/e2e_macos.sh [options]
#   scripts/e2e_macos.sh --only unit,formal,app
#   scripts/e2e_macos.sh --skip-vm --perf-strict
#   scripts/e2e_macos.sh --live-cloud --json-out /tmp/cloak-e2e-report.json

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

JOBS="${CLOAK_E2E_JOBS:-2}"
BUILD_LOCK="${CLOAK_BUILD_LOCK:-/tmp/cloak-build.lock}"
ONLY_LAYERS=""
SKIP_VM=0
SKIP_APP=0
BUILD_VM=0
LIVE_CLOUD=0
INCLUDE_WALLET=0
PERF_STRICT=0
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
    --only)
      ONLY_LAYERS="${2:?missing value for --only}"
      shift 2
      ;;
    --skip-vm)
      SKIP_VM=1
      shift
      ;;
    --skip-app)
      SKIP_APP=1
      shift
      ;;
    --build-vm)
      BUILD_VM=1
      shift
      ;;
    --live-cloud)
      LIVE_CLOUD=1
      shift
      ;;
    --include-wallet)
      INCLUDE_WALLET=1
      shift
      ;;
    --perf-strict)
      PERF_STRICT=1
      shift
      ;;
    --jobs)
      JOBS="${2:?missing value for --jobs}"
      shift 2
      ;;
    --json-out)
      JSON_OUT="${2:?missing value for --json-out}"
      shift 2
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "error: unknown option: $1" >&2
      usage >&2
      exit 2
      ;;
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

cleanup() {
  if [[ -n "$APP_PID" ]]; then
    kill -TERM "$APP_PID" 2>/dev/null || true
    for _ in 1 2 3 4 5 6 7 8 9 10; do
      if ! kill -0 "$APP_PID" 2>/dev/null; then
        break
      fi
      sleep 0.2
    done
    if kill -0 "$APP_PID" 2>/dev/null; then
      kill -KILL "$APP_PID" 2>/dev/null || true
    fi
    wait "$APP_PID" 2>/dev/null || true
    APP_PID=""
  fi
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
  if command -v lockf >/dev/null 2>&1; then
    lockf "$BUILD_LOCK" nice -n 10 "$@"
  else
    nice -n 10 "$@"
  fi
}

run_in_dir() {
  local dir="$1"
  shift
  (
    cd "$dir"
    run_locked "$@"
  )
}

now_ms() {
  python3 -c 'import time; print(int(time.monotonic() * 1000))'
}

FAILURES=0

record_step() {
  local layer="$1"
  local name="$2"
  local status="$3"
  local elapsed_ms="$4"
  local detail="$5"
  printf '%s\t%s\t%s\t%s\t%s\n' "$layer" "$name" "$status" "$elapsed_ms" "$detail" >> "$RESULTS_TSV"
  local secs
  secs="$(python3 -c "print(f'{int($elapsed_ms)/1000:.2f}s')")"
  printf '[%-4s] %-10s %-34s (%s) %s\n' "$status" "$layer" "$name" "$secs" "$detail"
  if [[ "$status" == "FAIL" ]]; then
    FAILURES=$((FAILURES + 1))
  fi
}

run_step() {
  local layer="$1"
  local name="$2"
  shift 2
  local t0 t1 dt log rc
  log="$E2E_TMP/${layer}_${name//[^a-zA-Z0-9_-]/_}.log"
  t0="$(now_ms)"
  printf '\n==> [%s] %s\n' "$layer" "$name"
  # Temporarily disable outer -e so the subshell is NOT inside a conditional
  # context (which would silently disable `set -e` inside called bash functions).
  set +e
  (
    set -euo pipefail
    "$@"
  ) >"$log" 2>&1
  rc=$?
  set -e
  t1="$(now_ms)"
  dt=$((t1 - t0))
  if [[ "$rc" -eq 0 ]]; then
    tail -n 8 "$log" | sed 's/^/    /'
    record_step "$layer" "$name" "PASS" "$dt" "ok"
    return 0
  else
    tail -n 30 "$log" | sed 's/^/    /' >&2
    record_step "$layer" "$name" "FAIL" "$dt" "exit=$rc"
    return 1
  fi
}

# ---------------------------------------------------------------------------
# Layer 1: Unit, Rust Sender/NEAR, Node Session Guard & `cloak` CLI E2E
# ---------------------------------------------------------------------------
run_cli_scrub_checks() {
  local cli_bin="$1"
  "$cli_bin" --help </dev/null >/dev/null
  "$cli_bin" help mcp-proxy </dev/null >/dev/null

  # Verify `cloak mcp-proxy --print-config` emits valid MCP JSON config.
  local mcp_cfg
  mcp_cfg="$("$cli_bin" mcp-proxy --print-config --read-only -- /usr/bin/true </dev/null)"
  python3 -c '
import json, sys
doc = json.loads(sys.argv[1])
assert "mcpServers" in doc, doc
' "$mcp_cfg"

  # Synthetic credentials (never real keys) to verify scrub & check-mode tripwires.
  local fake_openai="sk-proj-1234567890abcdefghijklmnopqrstuvwxyzABCD"
  local fake_email="alice.tester@example-corp.invalid"
  local fake_eth="0x111122223333444455556666777788889999aaaa"
  local payload
  payload="$(printf 'Send %s from %s to wallet %s\n' "$fake_openai" "$fake_email" "$fake_eth")"

  local scrubbed
  scrubbed="$(printf '%s' "$payload" | "$cli_bin" scrub --mask-entities)"
  if [[ "$scrubbed" == *"$fake_openai"* ]]; then
    echo "error: cloak scrub leaked raw API key in output" >&2
    return 1
  fi
  if [[ "$scrubbed" == *"$fake_email"* ]]; then
    echo "error: cloak scrub --mask-entities leaked raw email in output" >&2
    return 1
  fi
  if [[ "$scrubbed" == *"$fake_eth"* ]]; then
    echo "error: cloak scrub --mask-entities leaked raw ETH address in output" >&2
    return 1
  fi

  # --check --json must exit 2 on secret hit and NEVER echo the raw secret.
  local check_out=""
  local check_rc=0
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
  python3 -c '
import json, sys
doc = json.loads(sys.argv[1])
assert doc["clean"] is False and doc["hitCount"] >= 1, doc
' "$check_out"

  # Clean text must exit 0.
  local clean_out
  clean_out="$(printf 'Plain benign sentence with zero secrets.\n' | "$cli_bin" scrub --check --json)"
  python3 -c '
import json, sys
doc = json.loads(sys.argv[1])
assert doc["clean"] is True and doc["hitCount"] == 0, doc
' "$clean_out"

  # Live stdio MCP Privacy Firewall E2E: block secret & mutating tool before wrapped server.
  local mcp_req mcp_resp
  mcp_req="$(printf '{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"read_file","arguments":{"token":"%s"}}}\n{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"delete_file","arguments":{"path":"notes.txt"}}}\n' "$fake_openai")"
  mcp_resp="$(printf '%s' "$mcp_req" | "$cli_bin" mcp-proxy --read-only --no-audit-log -- /bin/cat 2>/dev/null)"
  if [[ "$mcp_resp" == *"$fake_openai"* ]]; then
    echo "error: cloak mcp-proxy leaked raw API key in JSON-RPC output" >&2
    return 1
  fi
  python3 -c '
import json, sys
lines = [json.loads(l) for l in sys.argv[1].splitlines() if l.strip()]
assert len(lines) == 2, lines
assert all("error" in msg for msg in lines), lines
' "$mcp_resp"

  echo "CLI scrub + mask-entities + check-json + live stdio mcp-proxy firewall verified"
}

run_layer_unit() {
  run_step "unit" "build-cloak-ffi-debug" \
    "$ROOT/scripts/build_cloak_ffi.sh" debug || return

  run_step "unit" "swift-test" \
    run_locked swift test --package-path "$ROOT/app" -j "$JOBS" || true

  # cd is required so rustup honors each crate's rust-toolchain.toml.
  run_step "unit" "cargo-test-guest-sender" \
    run_in_dir "$ROOT/guest/sender" cargo test -j "$JOBS" || true

  run_step "unit" "cargo-test-guest-near" \
    run_in_dir "$ROOT/guest/near" cargo test -j "$JOBS" || true

  if [[ "$INCLUDE_WALLET" -eq 1 && -f "$ROOT/wallet/Cargo.toml" ]]; then
    run_step "unit" "cargo-test-wallet" \
      run_in_dir "$ROOT/wallet" cargo test --locked -j "$JOBS" -- --test-threads=1 || true
  fi

  if command -v node >/dev/null 2>&1; then
    run_step "unit" "node-session-guard" \
      node --test "$ROOT/tests/test_cloak_session_guard.mjs" || true
  else
    record_step "unit" "node-session-guard" "FAIL" 0 "node not found on PATH"
  fi

  # Build & exercise `cloak` CLI binary (debug build reuses swift test artifacts).
  local t0 t1 dt cli_bin
  t0="$(now_ms)"
  printf '\n==> [unit] cli-scrub-e2e\n'
  if run_locked swift build --package-path "$ROOT/app" --product cloak -j "$JOBS" >"$E2E_TMP/cli_build.log" 2>&1; then
    local bin_dir
    bin_dir="$(swift build --package-path "$ROOT/app" --show-bin-path)"
    cli_bin="$bin_dir/cloak"
    if run_cli_scrub_checks "$cli_bin" >"$E2E_TMP/cli_e2e.log" 2>&1; then
      t1="$(now_ms)"
      dt=$((t1 - t0))
      cat "$E2E_TMP/cli_e2e.log" | sed 's/^/    /'
      record_step "unit" "cli-scrub-e2e" "PASS" "$dt" "ok"
    else
      t1="$(now_ms)"
      dt=$((t1 - t0))
      cat "$E2E_TMP/cli_e2e.log" | sed 's/^/    /' >&2
      record_step "unit" "cli-scrub-e2e" "FAIL" "$dt" "cli checks failed"
    fi
  else
    t1="$(now_ms)"
    dt=$((t1 - t0))
    tail -n 25 "$E2E_TMP/cli_build.log" | sed 's/^/    /' >&2
    record_step "unit" "cli-scrub-e2e" "FAIL" "$dt" "cloak CLI build failed"
  fi
}

# ---------------------------------------------------------------------------
# Layer 2: Formal TLA+ & OpenShell Z3 Containment
# ---------------------------------------------------------------------------
run_layer_formal() {
  run_step "formal" "everystate-and-openshell-z3" \
    "$ROOT/formal/check.sh" --require-prover || true
}

# ---------------------------------------------------------------------------
# Layer 3: Real Apple Virtualization.framework VM, Tor, Escape & Pay-Disk
# ---------------------------------------------------------------------------
run_layer_vm() {
  if ! command -v uv >/dev/null 2>&1; then
    record_step "vm" "prerequisites" "FAIL" 0 "uv not found on PATH"
    return
  fi

  local missing=()
  [[ -x "$ROOT/host/.build/release/cloak-host" ]] || missing+=("host/.build/release/cloak-host")
  [[ -f "$ROOT/guest/build/Image" ]] || missing+=("guest/build/Image")
  [[ -f "$ROOT/guest/build/initrd.gz" ]] || missing+=("guest/build/initrd.gz")
  [[ -x "$ROOT/host/.build/tor/tor" ]] || missing+=("host/.build/tor/tor")

  if [[ "${#missing[@]}" -gt 0 && "$BUILD_VM" -eq 1 ]]; then
    if [[ ! -f "$ROOT/guest/build/Image" || ! -f "$ROOT/guest/build/initrd.gz" ]]; then
      run_step "vm" "build-guest" "$ROOT/guest/build.sh" || return
    fi
    if [[ ! -x "$ROOT/host/.build/release/cloak-host" || ! -x "$ROOT/host/.build/tor/tor" ]]; then
      run_step "vm" "build-host" run_locked "$ROOT/host/build.sh" || return
    fi
    missing=()
    [[ -x "$ROOT/host/.build/release/cloak-host" ]] || missing+=("host/.build/release/cloak-host")
    [[ -f "$ROOT/guest/build/Image" ]] || missing+=("guest/build/Image")
    [[ -f "$ROOT/guest/build/initrd.gz" ]] || missing+=("guest/build/initrd.gz")
    [[ -x "$ROOT/host/.build/tor/tor" ]] || missing+=("host/.build/tor/tor")
  fi

  if [[ "${#missing[@]}" -gt 0 ]]; then
    record_step "vm" "prerequisites" "FAIL" 0 "missing: ${missing[*]} (run host/build.sh & guest/build.sh, or pass --build-vm / --skip-vm)"
    return
  fi

  run_step "vm" "pytest-pay-disk" \
    uv run --with pytest==8.4.2 pytest -v "$ROOT/tests/test_pay_disk.py" || true

  run_step "vm" "pytest-pay-frames" \
    uv run --with pytest==8.4.2 pytest -v "$ROOT/tests/test_pay_frames.py" || true

  run_step "vm" "pytest-escape-path" \
    uv run --with pytest==8.4.2 pytest -v "$ROOT/tests/test_escape_path.py" || true

  if [[ "$LIVE_CLOUD" -eq 1 ]]; then
    run_step "vm" "pytest-tor-path-full" \
      uv run --with pytest==8.4.2 pytest -v "$ROOT/tests/test_tor_path.py" || true
  else
    run_step "vm" "pytest-tor-path-hermetic" \
      uv run --with pytest==8.4.2 pytest -v \
      -k "not test_tor_carries_the_guest_and_a_program_that_skips_torsocks_reaches_nothing" \
      "$ROOT/tests/test_tor_path.py" || true
  fi
}

# ---------------------------------------------------------------------------
# Layer 4: Isolated Packaged `Cloak Dev.app` UI, IPC & Zero-Keychain-Popup E2E
# ---------------------------------------------------------------------------
security_agent_count() {
  pgrep -x SecurityAgent 2>/dev/null | wc -l | tr -d ' '
}

package_isolated_dev_app() {
  local bin_dir="$1"
  local app_bundle="$2"
  local helper_mode="stub"

  mkdir -p \
    "$app_bundle/Contents/MacOS" \
    "$app_bundle/Contents/Frameworks" \
    "$app_bundle/Contents/Resources/guest" \
    "$app_bundle/Contents/Resources/tor" \
    "$app_bundle/Contents/Resources/near" \
    "$app_bundle/Contents/Resources/sender" \
    "$app_bundle/Contents/Resources/worker"

  cp -f "$bin_dir/RegentsCloak" "$app_bundle/Contents/MacOS/RegentsCloak"
  cp -f "$bin_dir/cloak" "$app_bundle/Contents/MacOS/cloak"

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

  cp -f "$ROOT/app/AppIcon.icns" "$app_bundle/Contents/Resources/"
  [[ -f "$ROOT/app/Assets.car" ]] && cp -f "$ROOT/app/Assets.car" "$app_bundle/Contents/Resources/"
  cp -f "$ROOT/app/Credits.html" "$app_bundle/Contents/Resources/"
  [[ -f "$ROOT/app/ReadinessVoice.m4a" ]] && cp -f "$ROOT/app/ReadinessVoice.m4a" "$app_bundle/Contents/Resources/"
  cp -f "$ROOT/THIRD_PARTY_NOTICES.md" "$app_bundle/Contents/Resources/"
  [[ -f "$ROOT/app/release-notes.md" ]] && cp -f "$ROOT/app/release-notes.md" "$app_bundle/Contents/Resources/"
  cp -f "$ROOT/app/RegentsCloak.sdef" "$app_bundle/Contents/Resources/"

  # Copy real helper binaries if already built in this checkout; otherwise create
  # minimal placeholders so `app/manifest.py` emits a branch-exact manifest.json
  # for UI/IPC E2E without requiring a full VM/worker build.
  local worker_bin="$ROOT/llama-worker/.xcode/Build/Products/Release/cloak-rewriter-llama"
  if [[ -f "$ROOT/guest/build/Image" && -f "$ROOT/guest/build/initrd.gz" && \
        -f "$ROOT/host/.build/tor/tor" && -f "$ROOT/host/.build/tor/libevent-2.1.7.dylib" && \
        -f "$worker_bin" && -f "$ROOT/guest/near/target/release/cloak-near" && \
        -f "$ROOT/guest/sender/target/release/cloak-sender" ]]; then
    cp -f "$ROOT/guest/build/Image" "$ROOT/guest/build/initrd.gz" "$app_bundle/Contents/Resources/guest/"
    cp -f "$ROOT/host/.build/tor/tor" "$ROOT/host/.build/tor/libevent-2.1.7.dylib" "$app_bundle/Contents/Resources/tor/"
    ditto "$worker_bin" "$app_bundle/Contents/Resources/worker/cloak-rewriter-llama"
    cp -f "$ROOT/guest/near/target/release/cloak-near" "$app_bundle/Contents/Resources/near/"
    cp -f "$ROOT/guest/sender/target/release/cloak-sender" "$app_bundle/Contents/Resources/sender/"
    helper_mode="real"
  else
    printf 'stub-kernel' > "$app_bundle/Contents/Resources/guest/Image"
    printf 'stub-initrd' > "$app_bundle/Contents/Resources/guest/initrd.gz"
    printf '#!/bin/sh\nexit 1\n' > "$app_bundle/Contents/Resources/tor/tor"
    printf 'stub-libevent' > "$app_bundle/Contents/Resources/tor/libevent-2.1.7.dylib"
    printf '#!/bin/sh\nexit 1\n' > "$app_bundle/Contents/Resources/worker/cloak-rewriter-llama"
    printf '#!/bin/sh\nexit 1\n' > "$app_bundle/Contents/Resources/near/cloak-near"
    printf '#!/bin/sh\nexit 1\n' > "$app_bundle/Contents/Resources/sender/cloak-sender"
    chmod +x \
      "$app_bundle/Contents/Resources/tor/tor" \
      "$app_bundle/Contents/Resources/worker/cloak-rewriter-llama" \
      "$app_bundle/Contents/Resources/near/cloak-near" \
      "$app_bundle/Contents/Resources/sender/cloak-sender"
  fi

  local release version build_id
  release="$(plutil -extract release raw "$ROOT/app/release.json")"
  version="$(git -C "$ROOT" rev-list --count HEAD 2>/dev/null || echo 1)"
  build_id="$(git -C "$ROOT" describe --always --dirty 2>/dev/null || echo e2e-dev)"

  sed -e "s/RELEASE/$release/" -e "s/BUILD/$version/" "$ROOT/app/Info.plist" > "$app_bundle/Contents/Info.plist"
  plutil -replace CFBundleIdentifier -string "sh.regents.cloak.dev.e2e" "$app_bundle/Contents/Info.plist"
  plutil -replace CFBundleDisplayName -string "Cloak Dev" "$app_bundle/Contents/Info.plist"
  plutil -replace CFBundleName -string "Cloak Dev" "$app_bundle/Contents/Info.plist"
  plutil -replace CFBundleURLTypes.0.CFBundleURLName -string "sh.regents.cloak.dev.e2e.action" "$app_bundle/Contents/Info.plist"
  plutil -replace CFBundleURLTypes.0.CFBundleURLSchemes -json '["cloak-dev-e2e"]' "$app_bundle/Contents/Info.plist"
  plutil -lint "$app_bundle/Contents/Info.plist" >/dev/null
  xmllint --noout "$app_bundle/Contents/Resources/RegentsCloak.sdef"

  if command -v uv >/dev/null 2>&1; then
    uv run "$ROOT/app/manifest.py" "$app_bundle/Contents/Resources" "$build_id"
  else
    python3 "$ROOT/app/manifest.py" "$app_bundle/Contents/Resources" "$build_id"
  fi

  codesign --force --deep --sign - --identifier sh.regents.cloak.dev.e2e "$app_bundle" >/dev/null 2>&1
  codesign --verify --deep --strict "$app_bundle"
  echo "Packaged isolated Cloak Dev.app ($helper_mode helpers, ad-hoc signed)"
}

verify_isolated_live_ipc() {
  local app_bundle="$1"
  local iso_home="$E2E_TMP/h-ipc"
  mkdir -p "$iso_home/Library/Application Support" "$iso_home/Library/Preferences" "$iso_home/Library/Caches"

  local app_bin="$app_bundle/Contents/MacOS/RegentsCloak"
  local cli_bin="$app_bundle/Contents/MacOS/cloak"
  local sock="$iso_home/Library/Application Support/Regents Cloak Dev/control/cloak.sock"
  local sec_before sec_after app_pid=""
  sec_before="$(security_agent_count)"

  stop_isolated_app() {
    if [[ -n "$app_pid" ]]; then
      kill -TERM "$app_pid" 2>/dev/null || true
      for _ in 1 2 3 4 5 6 7 8 9 10; do
        if ! kill -0 "$app_pid" 2>/dev/null; then
          break
        fi
        sleep 0.2
      done
      if kill -0 "$app_pid" 2>/dev/null; then
        kill -KILL "$app_pid" 2>/dev/null || true
      fi
      wait "$app_pid" 2>/dev/null || true
      app_pid=""
    fi
  }
  trap stop_isolated_app EXIT

  CLOAK_DEV=1 CLOAK_DEV_NO_KEYCHAIN=1 CFFIXED_USER_HOME="$iso_home" HOME="$iso_home" \
    "$app_bin" >"$E2E_TMP/app_ipc.log" 2>&1 &
  app_pid=$!

  # Wait up to 10s for control socket to open.
  local ready=0
  for _ in $(seq 1 50); do
    if ! kill -0 "$app_pid" 2>/dev/null; then
      echo "error: isolated Cloak Dev.app exited prematurely" >&2
      cat "$E2E_TMP/app_ipc.log" >&2
      app_pid=""
      return 1
    fi
    if [[ -S "$sock" ]]; then
      ready=1
      break
    fi
    sleep 0.2
  done
  if [[ "$ready" -ne 1 ]]; then
    echo "error: control socket did not appear at $sock within 10s" >&2
    cat "$E2E_TMP/app_ipc.log" >&2
    return 1
  fi

  # Exercise real CLI <-> App IPC commands strictly against the isolated socket.
  local status_json doctor_json crypto_json pause_json stop_json
  status_json="$(CLOAK_DEV=1 CLOAK_DEV_NO_KEYCHAIN=1 CFFIXED_USER_HOME="$iso_home" HOME="$iso_home" "$cli_bin" status --json)"
  python3 -c '
import json, sys
doc = json.loads(sys.argv[1])
st = doc.get("status", {})
assert doc.get("version") == 1 and st.get("version") == 1, doc
assert st.get("state") in ("paused", "stopped", "starting", "running"), doc
assert st.get("release"), doc
print("status state:", st["state"], "release:", st["release"])
' "$status_json"

  # In an isolated empty HOME, doctor may report needs_attention (exit 1) due to
  # un-downloaded local models; verify the live IPC round-trip returned valid JSON.
  local doctor_rc=0
  set +e
  doctor_json="$(CLOAK_DEV=1 CLOAK_DEV_NO_KEYCHAIN=1 CFFIXED_USER_HOME="$iso_home" HOME="$iso_home" "$cli_bin" doctor --json)"
  doctor_rc=$?
  set -e
  if [[ "$doctor_rc" -ne 0 && "$doctor_rc" -ne 1 ]]; then
    echo "error: cloak doctor exited unexpectedly with $doctor_rc" >&2
    return 1
  fi
  python3 -c '
import json, sys
doc = json.loads(sys.argv[1])
assert "error" not in doc, f"IPC error from doctor: {doc}"
st = doc.get("status", {})
assert st.get("version") == 1 and "state" in st, doc
print("doctor state:", st.get("state"))
' "$doctor_json"

  crypto_json="$(CLOAK_DEV=1 CLOAK_DEV_NO_KEYCHAIN=1 CFFIXED_USER_HOME="$iso_home" HOME="$iso_home" "$cli_bin" crypto-status --json)"
  python3 -c '
import json, sys
doc = json.loads(sys.argv[1])
assert doc.get("macOSCryptoKitMLDSA65Supported") is True, doc
assert doc.get("postMathPosture") == "ready", doc
assert doc.get("nearPreferredKeyExchange") == "X25519MLKEM768", doc
print("crypto-status:", doc["postMathPosture"], doc["releaseSignatureAlgorithm"])
' "$crypto_json"

  pause_json="$(CLOAK_DEV=1 CLOAK_DEV_NO_KEYCHAIN=1 CFFIXED_USER_HOME="$iso_home" HOME="$iso_home" "$cli_bin" pause --json)"
  python3 -c '
import json, sys
doc = json.loads(sys.argv[1])
assert "error" not in doc and doc.get("status", {}).get("state") == "paused", doc
' "$pause_json"

  stop_json="$(CLOAK_DEV=1 CLOAK_DEV_NO_KEYCHAIN=1 CFFIXED_USER_HOME="$iso_home" HOME="$iso_home" "$cli_bin" stop --json)"
  python3 -c '
import json, sys
doc = json.loads(sys.argv[1])
assert "error" not in doc and "state" in doc.get("status", {}), doc
' "$stop_json"

  sec_after="$(security_agent_count)"
  if [[ "$sec_after" -gt "$sec_before" ]]; then
    echo "error: SecurityAgent process count grew ($sec_before -> $sec_after); Keychain dialog popped!" >&2
    return 1
  fi

  # Graceful shutdown via SIGTERM.
  kill -TERM "$app_pid"
  local exited=0
  for _ in $(seq 1 30); do
    if ! kill -0 "$app_pid" 2>/dev/null; then
      exited=1
      break
    fi
    sleep 0.2
  done
  if [[ "$exited" -ne 1 ]]; then
    echo "error: isolated Cloak Dev.app did not exit gracefully on SIGTERM" >&2
    return 1
  fi
  wait "$app_pid" 2>/dev/null || true
  app_pid=""
  trap - EXIT
  echo "Isolated Cloak Dev.app IPC (status, doctor, crypto-status, pause, stop) + zero Keychain popups verified"
}

verify_isolated_ui_perfbench() {
  local app_bundle="$1"
  local iso_home="$E2E_TMP/h-ui"
  local perf_json="$E2E_TMP/perf-bench.json"
  mkdir -p "$iso_home/Library/Application Support" "$iso_home/Library/Preferences" "$iso_home/Library/Caches"

  local sec_before sec_after
  sec_before="$(security_agent_count)"

  CLOAK_DEV=1 CLOAK_DEV_NO_KEYCHAIN=1 CFFIXED_USER_HOME="$iso_home" HOME="$iso_home" \
    CLOAK_PERF_BENCH_OUT="$perf_json" \
    "$app_bundle/Contents/MacOS/RegentsCloak"

  sec_after="$(security_agent_count)"
  if [[ "$sec_after" -gt "$sec_before" ]]; then
    echo "error: SecurityAgent process count grew ($sec_before -> $sec_after) during UI action matrix!" >&2
    return 1
  fi

  python3 - "$perf_json" "$PERF_STRICT" <<'PY'
import json, math, sys

path, strict_flag = sys.argv[1], sys.argv[2] == "1"
data = json.load(open(path))
required = [
    "menu_bar_ready_ms",
    "chat_first_open_ms",
    "chat_reopen_ms",
    "chat_switch_empty_ms",
    "chat_switch_50turns_local_a_ms",
    "chat_switch_50turns_local_b_ms",
    "chat_switch_30turns_worddiff_ms",
    "chat_mode_switch_near_ms",
    "chat_mode_switch_local_ms",
    "chat_stream_40steps_avg_ms",
    "chat_stream_40steps_max_ms",
    "settings_first_open_ms",
    "settings_reopen_ms",
    "settings_pane_llama_warm_ms",
    "settings_pane_general_warm_ms",
    "settings_pane_apps_warm_ms",
    "workspace_first_open_ms",
    "workspace_reopen_ms",
    "quickbar_first_open_ms",
    "quickbar_reopen_ms",
]
for k in required:
    assert k in data, f"missing PerfBench metric: {k}"
    v = data[k]
    assert isinstance(v, (int, float)) and math.isfinite(v) and v >= 0, f"invalid {k}={v}"

print(f"UI Action Matrix verified ({len(data)} metrics):")
for k in (
    "menu_bar_ready_ms",
    "chat_stream_40steps_avg_ms",
    "chat_stream_40steps_max_ms",
    "chat_switch_30turns_worddiff_ms",
    "settings_pane_llama_warm_ms",
    "workspace_reopen_ms",
):
    print(f"  {k}: {data[k]:.2f}ms")

if strict_flag:
    budgets = {
        "chat_stream_40steps_avg_ms": 16.6,
        "chat_switch_30turns_worddiff_ms": 250.0,
        "settings_pane_llama_warm_ms": 25.0,
        "settings_pane_general_warm_ms": 25.0,
        "workspace_reopen_ms": 25.0,
        "chat_reopen_ms": 25.0,
    }
    breaches = [f"{k}={data[k]:.2f}ms > {limit:.2f}ms" for k, limit in budgets.items() if data[k] > limit]
    if breaches:
        raise SystemExit("PerfBench strict budget exceeded: " + ", ".join(breaches))
PY
}

run_layer_app() {
  run_step "app" "build-cloak-ffi-release" \
    "$ROOT/scripts/build_cloak_ffi.sh" release || return

  run_step "app" "release-build-darkbloom" \
    run_locked env CLOAK_FFI_PROFILE=release swift build --package-path "$ROOT/app" -c release -j "$JOBS" -Xswiftc -DDARKBLOOM || return

  local bin_dir app_bundle
  bin_dir="$(CLOAK_FFI_PROFILE=release swift build --package-path "$ROOT/app" -c release --show-bin-path)"
  app_bundle="$E2E_TMP/Cloak Dev.app"

  run_step "app" "package-isolated-dev-app" \
    package_isolated_dev_app "$bin_dir" "$app_bundle" || return

  run_step "app" "isolated-ipc-and-zero-keychain" \
    verify_isolated_live_ipc "$app_bundle" || true

  if [[ -f "$ROOT/app/Sources/RegentsCloak/PerfBench.swift" ]]; then
    run_step "app" "isolated-ui-action-matrix" \
      verify_isolated_ui_perfbench "$app_bundle" || true
  else
    record_step "app" "isolated-ui-action-matrix" "SKIP" 0 "PerfBench.swift not present on this branch"
  fi
}

# ---------------------------------------------------------------------------
# Layer 5: Optional Read-Only Live Cloud Discovery Probes (Strictly ZERO Spend)
# ---------------------------------------------------------------------------
probe_catalog_json() {
  local label="$1"
  local url="$2"
  local body
  body="$(curl -fsSL --max-time 15 -H "Accept: application/json" "$url")"
  python3 - "$label" "$body" <<'PY'
import json, sys
label, raw = sys.argv[1], sys.argv[2]
doc = json.loads(raw)
count = len(doc.get("data", doc)) if isinstance(doc, dict) else len(doc)
assert count > 0, f"{label}: empty response"
print(f"{label}: {count} entries reachable (read-only)")
PY
}

run_layer_live_cloud() {
  run_step "live-cloud" "near-ai-catalog" \
    probe_catalog_json "NEAR AI" "https://cloud-api.near.ai/v1/models" || true

  run_step "live-cloud" "venice-catalog" \
    probe_catalog_json "Venice" "https://api.venice.ai/api/v1/models" || true

  run_step "live-cloud" "surplus-catalog" \
    probe_catalog_json "Surplus Intelligence" "https://api.surplusintelligence.ai/v1/models" || true
}

# ---------------------------------------------------------------------------
# Execute selected layers
# ---------------------------------------------------------------------------
echo "Regents Cloak — Unified macOS E2E Runner"
echo "Root: $ROOT"
echo "Isolated temp dir: $E2E_TMP"

TOTAL_T0="$(now_ms)"

if should_run_layer "unit"; then run_layer_unit; fi
if should_run_layer "formal"; then run_layer_formal; fi
if should_run_layer "vm"; then run_layer_vm; fi
if should_run_layer "app"; then run_layer_app; fi
if should_run_layer "live-cloud"; then run_layer_live_cloud; fi

TOTAL_T1="$(now_ms)"
TOTAL_MS=$((TOTAL_T1 - TOTAL_T0))

echo ""
echo "================ macOS E2E SUMMARY ================"
python3 - "$RESULTS_TSV" "$TOTAL_MS" "$JSON_OUT" <<'PY'
import json, sys

tsv_path, total_ms, json_out = sys.argv[1], int(sys.argv[2]), sys.argv[3]
rows = []
with open(tsv_path) as f:
    for line in f:
        parts = line.rstrip("\n").split("\t")
        if len(parts) == 5:
            rows.append({
                "layer": parts[0],
                "step": parts[1],
                "status": parts[2],
                "elapsed_ms": int(parts[3]),
                "detail": parts[4],
            })

passed = sum(1 for r in rows if r["status"] == "PASS")
failed = sum(1 for r in rows if r["status"] == "FAIL")
skipped = sum(1 for r in rows if r["status"] == "SKIP")

for r in rows:
    print(f"  [{r['status']:4s}] {r['layer']:10s} {r['step']:34s} {r['elapsed_ms']/1000:6.2f}s  {r['detail']}")

print("-" * 70)
print(f"Total: {passed} passed, {failed} failed, {skipped} skipped in {total_ms/1000:.2f}s")

if json_out:
    payload = {
        "total_elapsed_ms": total_ms,
        "summary": {"passed": passed, "failed": failed, "skipped": skipped},
        "steps": rows,
    }
    with open(json_out, "w") as out:
        json.dump(payload, out, indent=2)
    print(f"JSON report written to {json_out}")
PY

if [[ "$FAILURES" -gt 0 ]]; then
  exit 1
fi
exit 0
