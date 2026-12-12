# Regents Cloak

Read and follow [AGENTS.md](AGENTS.md) before making any changes.

Quick gate checklist before pushing to `origin/main`:
- `python3 scripts/check_budgets.py` (`BUDGET_GATE_OK`, `<= 292,000` total / `<= 249,000` prod LOC)
- `python3 scripts/bench_memory.py --smoke` (`13/13 [OK]`, incl. `2048 MiB` VM boot / `512 MiB` idle balloon floor)
- `./formal/check.sh --require-prover` (`44` TLA+ models / `205` configs + `6` OpenShell Z3 checks + `13` Lean 4 theorems)
- `python3 scripts/check_release_readiness.py --ci` (enforces `CHANGELOG.md`, `app/release-notes.md`, repo docs & formal count parity; pass `--audit-checklist --regents-dir <path>` on every macOS, Windows, or Linux release to sync `/changelog/cloak` and audit every changelog bullet against both `cloak` and `regents` `/docs/cloak` docs)
- `scripts/verify_prod_exclusion.py` (enforced on macOS `Cloak.app` releases — `0` dev/JS/Node/ZK artifacts in bundle)
