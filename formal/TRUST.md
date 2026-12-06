# Trusted Computing Base & Environmental Assumptions (`formal/TRUST.md`)

This file lists the explicit trust assumptions behind Cloak's formal verification suite (`./formal/check.sh`). Any external reviewer auditing `formal/CLAIMS.json` should treat the items below as **assumed, not proven**:

1. **Model Checker & SMT Solver Correctness:**
   - `everystate@0.4.4` (MIT, native Rust TLA+ model checker) faithfully evaluates TLA+ safety invariants, temporal liveness properties, and JSONL conformance traces.
   - `openshell-prover` (Z3 SMT containment checker) faithfully checks YAML sandbox containment policies.
2. **Model-to-Code Fidelity:**
   - Each TLA+ action (`LocalProveAndVerify`, `SubmitAckOnly`, `VerifyReturnedAggregate`, `PersistStatefulReservation`, etc.) is an abstract model of the corresponding Rust/Swift/TypeScript transition. Conformance JSONL traces and Rust chaos tests narrow—but do not eliminate—the abstraction gap.
3. **Host OS & Hardware Isolation:**
   - macOS `sandbox-exec`, Keychain/Secure Enclave, Windows Job Objects + DPAPI, and filesystem `0o700`/`0o600` ACLs behave as documented by the host OS.
   - A compromised host OS kernel or unlocked desktop with root/admin malware is outside the desktop wallet software threat model.
4. **Network & Tor Assumptions:**
   - Dedicated bundled Tor (`IsolateSOCKSAuth`, `ATYP=0x03`) hides client IP from untrusted aggregators/RPCs, but **does not** defeat a global passive adversary correlating entry/exit timing or on-chain amount/timing linkability.
5. **Upstream Cryptographic Primitives:**
   - `leanEthereum/leanPCS` (`db77697f`), `leanEthereum/leanVM` (`5e77be1c`), `ethpandaops/daisugi-devnets` (`abc42c65`), and `ethereum/kohaku-rs` (`a1936eb6`) are **unaudited** upstream drafts/WIP repositories.
   - In Milestone A, `HidingMode::NonZkPrototypeGf192` is **not zero-knowledge** and is restricted by code and TLA+ invariant strictly to synthetic test fixtures.
