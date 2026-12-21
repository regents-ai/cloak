# Skycloak NOCA-Grade Architecture Spec (`0.12.0` Pure Rust + GPUI)

- **Target:** Cross-platform Rust (`cloak-core::skycloak`, `cloak-agent-client`, `cloak-desktop-service::domains::skycloak`, `cloak-desktop` GPUI `Local -> Skycloak`). Zero Swift. Zero Docker/OpenShell/Python dependencies.
- **Phase 1 (Skycloak Guide Spine):**
  - `PredictionPacingGate`: async `(thread_id, run_gen)` `before_prediction` hook supporting `Pause`, `StepOnce`, `Redirect`, and `Stop` before every model call.
  - `ToolMutationClass` + `UncertainCallRecord` + `ResumePolicyGuard`: tracks interrupted `PossiblyMutating` calls by `uncertain_call_id` for explicit reconciliation instead of replay, and permits only strictly tighter limits on resume.
  - `EvidenceLedger` + `CompletionAssessor`: requires fresh `LiveToolObservation` citations for every prompt requirement (and skill `Verification` assertion), rejecting archived recall/history citations as completion evidence and preserving archive-before-compact 5-section handoffs.
- **Phase 2 (Rust-Native Computer Controller over MIT `cua-driver`):**
  - `PrincipalIdAuthority`: ephemeral 32-byte zeroized HMAC-SHA256 key signing principal- and instance-bound `root_id`, `state_id`, and `semantic_handle_id`.
  - `BoundedStateStore` + `StrictReconciler`: separates `ReadableObservation` from single-use `ActionableTarget`, verifying HMAC authority, monotonic deadline, window/PID identity, `resource_epoch`, bounds/occlusion, and Cloak protected-surface exclusion immediately before input.
  - `HeldInputLedger`: reserves press tokens prior to OS injection, blocks new input ownership while releases are unresolved, and unwinds strictly `Buttons -> Keys -> Modifiers` (LIFO) on Stop/focus-loss/teardown.
  - `IdempotencyService` (`Own | Join | Replay | Conflict`) + `BasicSuccessorService`: RFC 8785 JCS canonical body digest; lost owners move to bounded `Uncertain` rather than double-clicking.
  - `SemanticSubprocessSupervisor` + `CuaDriverAdapter`: supervises the optional MIT `cua-driver` (`--bounded --no-network`) child process with generation-bound AX/UIA/AT-SPI handles and forbids silent fallback to blind coordinate clicks.
  - `LiteControllerRunner`: model-free deterministic controller runner backed by symlink-checked owner-only SQLite WAL (`lite.sqlite3`) with startup-only crash reconciliation.
