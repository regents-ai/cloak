# Regents Cloak

Read and follow [AGENTS.md](AGENTS.md) before making any changes.

Quick gate checklist before pushing to `origin/main`:
- `python3 scripts/check_budgets.py` (`BUDGET_GATE_OK`, `<= 225,097` total / `<= 194,410` prod LOC)
- `python3 scripts/bench_memory.py --smoke` (`9/9 [OK]`, incl. `2048 MiB` VM boot / `512 MiB` idle balloon floor)
- `./formal/check.sh --require-prover` (`19` TLA+ models / `89` configs + `6` OpenShell Z3 checks)
- `scripts/verify_prod_exclusion.py` (enforced on macOS `Cloak.app` releases — `0` dev/JS/Node/ZK artifacts in bundle)
