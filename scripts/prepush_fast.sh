#!/usr/bin/env bash
# Fast, zero-lock cross-platform pre-push & pre-Watchdog gate for Regents Cloak 0.12.0 (GPUI Rust).
# Never acquires /tmp/cloak-heavy-build.lock or /tmp/cloak-build.lock, and requires zero Swift.
#
# Usage:
#   bash scripts/prepush_fast.sh [base-ref]
#   ./scripts/prepush_fast.sh feat/gpui-unified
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

echo "[1/8] git diff whitespace/conflict check ($BASE)"
git diff --check "$MERGE_BASE"
echo "DIFF_CHECK_OK"

# The catalog, source and formatting checks are independent. Keep output and failure order stable.
logs="$(mktemp -d "${TMPDIR:-/tmp}/cloak-prepush.XXXXXXXX")"
trap 'rm -f "$logs"/{catalog,source,format}; rmdir "$logs"' EXIT

(
echo "[2/8] Production LOC & formal spec ceiling"
python3 scripts/check_budgets.py

echo "[3/8] Capability manifest drift check"
python3 scripts/generate_capability_manifest.py --check

echo "[4/8] Cross-language contracts & MCP authz matrix"
python3 scripts/codegen_contracts.py --check

echo "[5/8] Release notes / CHANGELOG / formal count parity"
python3 scripts/check_release_readiness.py --ci
) >"$logs/catalog" 2>&1 &
catalog=$!

(
echo "[6/8] Cloak static guards (public copy, anti-LOC-gaming, GPUI tripwires, no-Swift)"
if [ -d desktop/crates ]; then
  python3 scripts/check_cloak_guards.py --base "$BASE" --no-swift
else
  python3 scripts/check_cloak_guards.py --base "$BASE"
fi

echo "[7/8] GPUI 3-OS unity, parity inventory & offline docs"
if [ -d desktop/crates ]; then
  python3 scripts/gpui/check_3os_unity.py --check
  python3 scripts/gpui/collect_inventory.py --check
  python3 scripts/gpui/check_parity.py
  python3 scripts/gpui/check_offline_docs.py --all-platforms
else
  echo "GPUI_CHECKS_SKIPPED (desktop/crates not present)"
fi
) >"$logs/source" 2>&1 &
source=$!

(
echo "[8/8] Rust GPUI workspace & changed-file rustfmt check (edition 2024; zero Swift required)"
if command -v cargo >/dev/null 2>&1 && [ -f desktop/Cargo.toml ]; then
  cargo fmt --manifest-path desktop/Cargo.toml \
    -p cloak-platform -p cloak-ui-kit -p cloak-desktop-service -p cloak-desktop -- --check
  echo "DESKTOP_RUSTFMT_OK"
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
) >"$logs/format" 2>&1 &
format=$!

status=0
for group in catalog source format; do
  wait "${!group}" || { rc=$?; if [ "$status" -eq 0 ]; then status=$rc; fi; }
  cat "$logs/$group"
done
if [ "$status" -ne 0 ]; then exit "$status"; fi

ELAPSED_S="$(python3 -c "import time; print(f'{(time.monotonic_ns() - ${START_NS}) / 1e9:.2f}s')")"
echo "PREPUSH_FAST_OK (${ELAPSED_S})"
