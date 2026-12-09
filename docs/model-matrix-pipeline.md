# Cloak Unified Model Matrix & Twice-Daily Scout-Agent Pipeline

Cloak maintains **two cryptographically verifiable matrices** covering all five Regents platforms (**macOS, Windows, Linux, iOS, and Android**):

1. **Matrix 1 — Machine Specs × All Allowed Models:** `reference/model-matrix-allowed.v1.json`
   - Complete registry of every curated/downloadable model with pinned Hugging Face `repo`, immutable `revision`, `sha256`, `format` (`gguf` / `mlx` / `nvfp4-metal` / `litertlm` / `task`), `runtime`, exact RAM/VRAM/Disk/Chip gates, and `machineTiers[].allowedModelIds`.
2. **Matrix 2 — Machine Specs × Recommended Models:** `reference/model-matrix-recommended.v1.json`
   - Strict validated **subset** of Matrix 1 (`recommended[tier] ⊆ allowed[tier]`). Maps each machine tier across all 5 platforms to primary picks per role (`everyday`, `fastSmall`, `codingTools`, `specialist`) and a 1-line guidance note.

## Optimal Twice-Daily Scout-Agent Workflow

Instead of letting a twice-daily search agent directly overwrite client files or ship unverified weights:

1. **Scout (2×/day, read-only):** Your model-scout agent scans Hugging Face / Unsloth / MLX / LiteRT-LM releases, filters by license + supported runtime architectures, resolves exact 40-char commit SHAs + LFS SHA-256 digests + byte sizes, and emits a compact `scout-proposal.json`:
   ```json
   {
     "revision": "2026-12-10.01",
     "upsertModels": [ { "id": "...", "platforms": ["macos"], "backends": ["metal"], "...": "..." } ],
     "allowInTiers": { "macos-36gb-max": ["..."] },
     "recommendPatches": [ { "tierId": "macos-36gb-max", "byRole": { "codingTools": "..." } } ]
   }
   ```
2. **Deterministic Gate (CI / local):** Run:
   ```bash
   python3 scripts/sync_model_matrices.py --apply-proposal scout-proposal.json
   ```
   The gate **fails closed** on:
   - Any subset violation (`recommended ⊄ allowed`).
   - Platform/backend mismatch (e.g., an MLX model accidentally recommended on Windows/Linux).
   - RAM, VRAM, or Apple Silicon chip-tier overflow.
   - Floating revisions (`main`, `master`, `latest`) for verified models.
3. **Promote only after hardware eval:** New candidates enter **Matrix 1 (Allowed)** as `evaluationCandidate` first. Only after Cloak's `models.extended_eval` / smoke-check suite passes on representative hardware does a PR promote the ID into **Matrix 2 (Recommended)**.
4. **Ed25519 Signed OTA Delivery (No App Reinstall Needed):**
   - CI signs both canonical JSON files with the offline Ed25519 key (`--sign-key-pem`) under domain `regents-cloak-model-matrix-v1\n` and publishes `model-matrix-allowed.v1.{json,sig}` + `model-matrix-recommended.v1.{json,sig}` to `regents.sh/cloak/catalog/`.
   - **macOS, Windows, Linux** (via shared Rust `cloak-core::model_matrix::ModelMatrixStore`) and **iOS / Android** (consuming the exact same signed JSON + Ed25519 pubkey) verify signature + monotonic anti-rollback `matrixRevision`, cache atomically (`0600`), and fall back cleanly to the bundled matrices when offline or in `LocalOnly` / `AnonCloud`.
5. **Real-Time Right-Sizing at Runtime:**
   - Even inside a matched tier, Cloak filters both Allowed and Recommended picks against **live free disk space**, **live RAM / discrete VRAM**, **GPU backend (`Metal` / `CUDA` / `ROCm` / `Vulkan` / `CPU`)**, and **Apple Silicon chip tier** — automatically flagging models that exceed available disk space rather than recommending a 70 GB download on a drive with 5 GB free.
