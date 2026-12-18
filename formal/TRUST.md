# Trusted Computing Base & Environmental Assumptions (`formal/TRUST.md`)

This file lists the explicit trust assumptions behind Cloak's formal verification suite (`./formal/check.sh`). Any external reviewer auditing `formal/CLAIMS.json` should treat the items below as **assumed, not proven**:

1. **Model Checker, SMT Solver & Theorem Prover Kernel Correctness:**
   - `everystate@0.4.13` (MIT, native Rust TLA+ model checker) faithfully evaluates TLA+ safety invariants, temporal liveness properties, and JSONL conformance traces across all 50 models (233 configs).
   - `openshell-prover` (Z3 SMT containment checker) faithfully checks all 6 YAML sandbox containment policies (`0` undecided).
   - Lean 4 (`leanprover/lean4:v4.36.0`) kernel faithfully typechecks `formal/lean/CloakPPv2/*.lean` (zero external dependencies, zero `sorryAx`, `#print axioms` restricted to `{propext, Quot.sound}`). Manual correspondence review is still required between Lean abstract models and pinned PPv2 `.circom` / `.sol` sources (`61fac03`).
2. **Model-to-Code Fidelity:**
   - Each TLA+ action (`LocalProveAndVerify`, `SubmitAckOnly`, `VerifyReturnedAggregate`, `PersistStatefulReservation`, `ApproveFramesIntent`, `ReconcileFrameReceipts`, etc.) is an abstract model of the corresponding Rust/Swift/TypeScript transition. Conformance JSONL traces and Rust/Swift chaos tests narrow—but do not eliminate—the abstraction gap.
3. **Host OS & Hardware Isolation:**
   - macOS `sandbox-exec`, Keychain/Secure Enclave, Windows Job Objects + DPAPI, Linux Landlock/bubblewrap/Secret Service, and filesystem `0o700`/`0o600` ACLs behave as documented by the host OS.
   - A compromised host OS kernel or unlocked desktop with root/admin malware is outside the desktop wallet software threat model.
4. **Network & Tor Assumptions:**
   - Dedicated bundled Tor (`IsolateSOCKSAuth`, `ATYP=0x03`, TLS resumption disabled) hides client IP from untrusted aggregators/RPCs, but **does not** defeat a global passive adversary correlating entry/exit timing or on-chain amount/timing linkability.
5. **Upstream Cryptographic Primitives & Honesty Boundaries:**
   - `leanEthereum/leanPCS` (`db77697f`), `leanEthereum/leanVM` (`5e77be1c` / `56f4864c`), `ethpandaops/daisugi-devnets` (`abc42c65`), `ethereum/kohaku-rs` (`a1936eb6`), and `@0xbow/privacy-pools-v2-sdk@1.1.0` (`b0b9917d`) are **unaudited** upstream drafts/SDKs.
   - `HidingMode::NonZkPrototypeGf192` (`leanPCS` PR #15) is **not zero-knowledge** and is restricted by code and `ShieldedWalletLeanPcs.tla` strictly to synthetic test fixtures (never real wallet note witnesses).
   - Experimental `LeanSPHINCS` + EIP-8141/8250 account signing (`PqFramesAccountLifecycle.tla`) uses disposable software-held devnet keys on Daisugi only and does **not** provide post-quantum privacy pool proofs (RAILGUN and Privacy Pools v2 remain classical Groth16 BN254 / X25519) or hardware PQ signing.
   - Production v0.9.0+ `Cloak.app` builds intentionally ship Anon Funds (`cloak-wallet` + `Shielded-Wallet-Notices.txt`, behind the beta ToS gate), while `scripts/verify_prod_exclusion.py` fail-closed enforces `0` dev-only testchain, Node/Bun/JS-SDK, `.zkey`/`.wasm`, PQ-Frames, LeanPCS, and WHIR binaries and dylibs.
