#!/usr/bin/env bash
# Fast, zero-lock (< 4s) pre-push & pre-Watchdog gate for regents-ai/cloak.
# Never acquires /tmp/cloak-heavy-build.lock or /tmp/cloak-build.lock.
#
# Usage:
#   bash scripts/prepush_fast.sh [base-ref]
#   ./scripts/prepush_fast.sh origin/main
set -euo pipefail

ROOT="$(git rev-parse --show-toplevel)"
cd "$ROOT"

BASE="${1:-origin/main}"
if ! git rev-parse --verify --quiet "$BASE" >/dev/null; then
  echo "PREPUSH_FAST_FAIL: base ref '$BASE' not found." >&2
  exit 2
fi
MERGE_BASE="$(git merge-base "$BASE" HEAD 2>/dev/null || echo "$BASE")"

START_NS="$(python3 -c 'import time; print(time.monotonic_ns())')"

echo "[1/7] git diff whitespace/conflict check ($BASE)"
git diff --check "$MERGE_BASE"
echo "DIFF_CHECK_OK"

echo "[2/7] Production LOC & formal spec ceiling"
python3 scripts/check_budgets.py

echo "[3/7] Capability manifest drift check"
python3 scripts/generate_capability_manifest.py --check

echo "[4/7] Cross-language contracts & MCP authz matrix"
python3 scripts/codegen_contracts.py --check

echo "[5/7] Release notes / CHANGELOG / formal count parity"
python3 scripts/check_release_readiness.py --ci

echo "[6/7] Cloak static guards (public copy, anti-LOC-gaming, tripwires)"
python3 scripts/check_cloak_guards.py --base "$BASE"

echo "[7/7] Swift syntax parse (PROD + DEV) & Rust fmt/syntax check"
if command -v swiftc >/dev/null 2>&1; then
  find app/Sources -name '*.swift' -print0 | xargs -0 -n 16 -P 8 swiftc -frontend -parse -swift-version 6
  find app/Sources -name '*.swift' -print0 | xargs -0 -n 16 -P 8 swiftc -frontend -parse -swift-version 6 -D DARKBLOOM -D CLOAK_SHIELDED_WALLET_DEV
  echo "SWIFTC_PARSE_OK (PROD + DEV)"
else
  echo "SWIFTC_PARSE_SKIPPED (swiftc not on PATH)"
fi

if command -v rustfmt >/dev/null 2>&1; then
  NEW_RS_COUNT=0
  MOD_RS_COUNT=0
  while IFS= read -r rs_file; do
    [ -n "$rs_file" ] && [ -f "$rs_file" ] || continue
    rustfmt --edition 2024 --check "$rs_file"
    NEW_RS_COUNT=$((NEW_RS_COUNT + 1))
  done < <(
    {
      git diff --name-only --diff-filter=A "$MERGE_BASE" -- '*.rs'
      git ls-files --others --exclude-standard -- '*.rs'
    } | sort -u
  )

  while IFS= read -r rs_file; do
    [ -n "$rs_file" ] && [ -f "$rs_file" ] || continue
    rustfmt --edition 2024 --emit=stdout "$rs_file" >/dev/null
    MOD_RS_COUNT=$((MOD_RS_COUNT + 1))
  done < <(git diff --name-only --diff-filter=M "$MERGE_BASE" -- '*.rs' | sort -u)

  echo "RUSTFMT_OK (new fmt-checked: ${NEW_RS_COUNT}, modified syntax-checked: ${MOD_RS_COUNT})"
else
  echo "RUSTFMT_SKIPPED (rustfmt not on PATH)"
fi

if [ -x windows/node_modules/.bin/tsc ] && git diff --name-only "$MERGE_BASE" -- windows/src windows/tests | grep -q .; then
  (cd windows && ./node_modules/.bin/tsc --noEmit)
  echo "TSC_OK (windows/src)"
fi

ELAPSED_S="$(python3 -c "import time; print(f'{(time.monotonic_ns() - ${START_NS}) / 1e9:.2f}s')")"
echo "PREPUSH_FAST_OK (${ELAPSED_S})"
