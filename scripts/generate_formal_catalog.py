#!/usr/bin/env python3
"""Generate and verify `reference/formal-catalog.json` from authoritative `formal/` sources.

Single source of truth for formal-verification aggregates shown in:
  - `core/crates/cloak-core/src/trust_bundle.rs` (`formal_verification_catalog()`)
  - `cloak trust status` CLI
  - GPUI desktop Trust & Proofs (`desktop/crates/cloak-desktop/src/spheres/settings/tabs_system.rs`, `schema.rs`)
  - Windows & Linux `TrustProofsDialog` (`windows/src-tauri/src/trust_proofs.rs`, `TrustProofsDialog.tsx`)

Derives counts, config totals, trace-conformance coverage, and invariants directly from:
  - `formal/CLAIMS.json`
  - `formal/check.py` (`MODEL_CHECKS`, `CONFORM_CHECKS`, `POLICY_CHECKS`, Lean 4 theorem list)
  - `formal/models/*.tla` and `formal/models/*.cfg`

Usage:
  python3 scripts/generate_formal_catalog.py          # regenerate reference/formal-catalog.json
  python3 scripts/generate_formal_catalog.py --check  # fail closed on drift
"""

from __future__ import annotations

import argparse
import ast
import json
import re
import sys
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parent.parent
CLAIMS_PATH = ROOT / "formal/CLAIMS.json"
CHECK_PY_PATH = ROOT / "formal/check.py"
MODELS_DIR = ROOT / "formal/models"
CATALOG_PATH = ROOT / "reference/formal-catalog.json"

ALL_PLATFORMS = ["macOS", "Windows", "Linux"]
MAC_ONLY = ["macOS"]
WIN_LINUX = ["Windows", "Linux"]
MAC_WIN = ["macOS", "Windows"]

Z3_SUMMARY_NOTE = (
    "6 OpenShell Z3 checks pass in repo CI with zero unsupported outcomes: "
    "4 against cloak-guest-boundary.yaml (valid candidate + network/L4/root rejections) "
    "and 2 read-only filesystem write-denial checks against cloak-guest-readonly-boundary.yaml "
    "(/opt/cloak/wrapper and /var/lib/cloak-pay). Writable /workspace + /tmp isolation with "
    "symlink canonicalization is modeled in GuestFilesystemIsolation.tla."
)

SCOPE_DISCLAIMER = (
    "These Everystate TLA+, OpenShell Z3, and Lean 4 specs are checked in the repository's "
    "formal/ suite at build/review time, not executed inside the installed app at runtime. "
    "Modeled != checked != implemented: bounded models and abstract theorems verify stated "
    "properties within their declared scope and assumptions; they do not prove shipped "
    "Rust/TypeScript/Go/Linux binaries bug-free or replace an independent security audit."
)

STATUS_LEGEND = {
    "modeled": "Behavior is specified as a finite TLA+ state machine, Z3 policy boundary, or abstract Lean 4 model in formal/.",
    "checked": "CI/review tooling (everystate TLC, OpenShell Z3, or Lean 4 lake + AxiomCheck) verifies stated invariants and planted-bug rejections inside declared bounds.",
    "implemented": "Production source files listed in mappedCode exist in the repo; full implementation-to-model refinement is not formally proven (targeted JSONL trace conformance covers marked models only).",
}

# Curated platform-applicability, mapped-code, and plain-English summary metadata
# for every model registered in formal/check.py (fails closed if any model is missing).
# Tuple: (title, scope, platforms, mappedCode, summary, devOnly, engineExtra)
MODEL_META: dict[str, tuple[str, str, list[str], str, str, bool, str | None]] = {
    "ModeIsolation": (
        "Chat mode isolation",
        "Desktop app",
        ALL_PLATFORMS,
        "desktop/crates/cloak-desktop-service/src/domains/workspace_agent.rs · desktop/crates/cloak-desktop-service/src/domains/local_access.rs",
        "Locks a conversation's privacy mode on turn 1 and keeps Local Access context out of cloud turns.",
        False,
        None,
    ),
    "CloakDoorFailClosed": (
        "Masking & Cloak Incognito",
        "Both apps",
        ALL_PLATFORMS,
        "desktop/crates/cloak-desktop-service/src/domains/door_gateway.rs · core/crates/cloak-door",
        "Blocks secret leaks/spends, forbids raw fallback on rewriter error, keeps Neural PII fail-closed, and stops alias restoration in tool arguments.",
        False,
        None,
    ),
    "ZkApiExpiryGuard": (
        "zkAPI expiry guard",
        "Both apps",
        ALL_PLATFORMS,
        "desktop/crates/cloak-desktop-service/src/domains/door_gateway/zkapi.rs · windows/src-tauri/src/expiry_care.rs",
        "Prevents idle auto-withdrawals during active turns or without sufficient gas and clears escrow state after withdrawal.",
        False,
        None,
    ),
    "TempoChannel": (
        "Boundless / Tempo channel",
        "Both apps",
        ALL_PLATFORMS,
        "guest/sender · core/crates/cloak-core/src/tempo.rs",
        "Keeps payments within deposit bounds, enforces single settlement, respects the 15-minute unilateral grace period, and stops spend after close.",
        False,
        None,
    ),
    "SessionHistoryIsolation": (
        "Sealed VM session history",
        "Both apps",
        ALL_PLATFORMS,
        "guest/runner · cloak-session-guard.ts",
        "Prevents raw secrets from entering Sealed VM session history, blocks tool reads of session history, and stops encoded redaction bypasses.",
        False,
        None,
    ),
    "GuestFilesystemIsolation": (
        "Guest filesystem isolation",
        "Both apps",
        ALL_PLATFORMS,
        "reference/wrapper/sandbox · guest/image/init · guest/runner/main.go",
        "Isolates writable /workspace and /tmp from read-only /opt/cloak/wrapper and /var/lib/cloak-pay, including canonicalized symlink escapes.",
        False,
        None,
    ),
    "SpendLedger": (
        "Spend ledger",
        "Both apps",
        ALL_PLATFORMS,
        "core/crates/cloak-core/src/spend_guard.rs · desktop/crates/cloak-desktop-service/src/domains/door_gateway.rs",
        "Enforces monotonic-clock daily caps, quarantines corrupt ledgers fail-closed, preserves post-dispatch uncertainty holds, and ensures reservation termination.",
        False,
        None,
    ),
    "ArcBridgeJournal": (
        "Arc bridge journal",
        "Both apps",
        ALL_PLATFORMS,
        "core/crates/cloak-core/src/bridge.rs · desktop/crates/cloak-desktop-service/src/domains/door_gateway/boundless.rs",
        "Prevents double-claiming or evicting unminted CCTP burns across corrupt or full journals and requires ready IRIS attestation before minting.",
        False,
        None,
    ),
    "SecurityProfileGate": (
        "Security profile gate",
        "Both apps",
        ALL_PLATFORMS,
        "core/crates/cloak-core/src/security_profile.rs · desktop/crates/cloak-desktop-service/src/domains/lifecycle.rs",
        "Blocks cloud starts under Local-only, stops direct senders outside Private Cloud, and drains cloud paths when downgrading to Local-only.",
        False,
        None,
    ),
    "ShieldedWallet": (
        "Shielded wallet core",
        "Shared engine",
        ALL_PLATFORMS,
        "wallet/engine/src/{session,chain,state}.rs · desktop/crates/cloak-desktop-service/src/domains/wallet_review.rs",
        "Enforces single-use quote binding, fee-drift checks, full simulation before broadcast, view-only/offline blocks, and pending-op cleanup.",
        False,
        None,
    ),
    "KeychainKeySafety": (
        "Keychain key safety",
        "macOS desktop",
        MAC_ONLY,
        "desktop/crates/cloak-platform/src/macos_keychain.rs · desktop/crates/cloak-desktop-service/src/mac_upgrade/sealed.rs",
        "Prevents overwriting existing keys, forbids minting keys over sealed files, and blocks isolated dev builds from touching legacy Keychain items.",
        False,
        None,
    ),
    "ShieldedWalletBroadcast": (
        "Shielded wallet broadcast",
        "Shared engine",
        ALL_PLATFORMS,
        "wallet/engine/src/{broadcast,artifacts,session}.rs · desktop/crates/cloak-desktop-service/src/domains/wallet_review/custody_bridge/dispatch.rs",
        "Prevents double-payment on broadcaster retries, enforces fee caps and Tor policy, and rejects unverified prover artifacts.",
        False,
        None,
    ),
    "ShieldedWalletPhase3SwapAndAIFund": (
        "Shielded swaps & AI funding",
        "Shared engine",
        ALL_PLATFORMS,
        "wallet/engine/src/{phase3_swap_ai,keys,state,session}.rs · desktop/crates/cloak-desktop-service/src/domains/wallet_review/custody_bridge/operations.rs",
        "Binds exact quote SHA-256 hashes, enforces disjoint ephemeral addresses, rejects stale oracles/slippage, and blocks clearnet leaks under Anon-only.",
        False,
        None,
    ),
    "SurplusPaymentAndPrivacy": (
        "Surplus payments & ZDR",
        "Shared core",
        ALL_PLATFORMS,
        "core/crates/cloak-core/src/surplus.rs · guest/sender/src/lib.rs · desktop/crates/cloak-desktop-service/src/domains/door_gateway/boundless.rs",
        "Restricts Surplus to Private Cloud, prevents silent ZDR downgrades or uncertain double-signing, caps per-turn spend, and enforces Permit2 allowances.",
        False,
        None,
    ),
    "ShieldedWalletHardwareCustody": (
        "Hardware wallet custody",
        "Shared engine",
        ALL_PLATFORMS,
        "wallet/engine/src/hardware.rs · desktop/crates/cloak-desktop-service/src/domains/wallet_review/custody_bridge.rs · windows/src-tauri/src/shielded_hw.rs",
        "Requires USB-only HID derivation, Ledger/Trezor firmware/app allowlists, verified EIP-191 ecrecover signatures, and explicit custody disclosure.",
        False,
        None,
    ),
    "PrivacyPoolsV2Lifecycle": (
        "Privacy Pools v2 lifecycle",
        "Shared engine",
        ALL_PLATFORMS,
        "wallet/engine/src/{privacy_pools,privacy_pools_lifecycle,privacy_pools_live}.rs · wallet/privacy-pools-worker",
        "Pins verifier codehashes, blocks spending ASP-pending notes, checks quote/root freshness, forbids silent self-relay/ragequit fallback, and blocks double-spends.",
        False,
        None,
    ),
    "RegentsAccountLink": (
        "Regents account link",
        "Shared core",
        ALL_PLATFORMS,
        "core/crates/cloak-core/src/regents_account.rs · desktop/crates/cloak-desktop/src/spheres/regents/state.rs · windows/src-tauri/src/regents_account.rs",
        "Keeps zero Regents/Privy network calls outside All modes, uses single-use expiring PKCE challenges, wipes local tokens offline, and isolates wallet keys.",
        False,
        None,
    ),
    "PqFramesAccountLifecycle": (
        "PQ Frames account signing (dev-only)",
        "Shared engine (dev-only)",
        ALL_PLATFORMS,
        "wallet/engine/src/{pq_frames,lean_sphincs,frames_account}.rs",
        "Dev-only experimental LeanSPHINCS / EIP-8141 model: checks profile/version pins, full multi-frame approval, honest partial-revert handling, and Tor broker routing.",
        True,
        "experimental dev-only",
    ),
    "ShieldedWalletLeanPcs": (
        "LeanPCS & WHIR prototype (dev-only)",
        "Shared engine (dev-only)",
        ALL_PLATFORMS,
        "wallet/lean-interop/src/{spec_profile,derivation,clear_sign,prover,verifier,aggregator,daisugi_rlp}.rs · wallet/engine/src/{lean_pcs,privacy_rail}.rs",
        "Dev-only synthetic non-ZK prototype model: binds clear-sign review to tx hash, verifies aggregates locally, guards hiding mode, and blocks stateful key reuse.",
        True,
        "experimental dev-only · synthetic non-ZK prototype",
    ),
    "RuntimePackLifecycle": (
        "Runtime pack updates",
        "Desktop app",
        ALL_PLATFORMS,
        "desktop/crates/cloak-desktop-service/src/domains/runtime_packs.rs",
        "Isolates downloads by UUID task token, prevents extracting-to-downloading regressions, preserves stale-pin markers on cancel, and guarantees termination.",
        False,
        None,
    ),
    "WalletSessionCoordinator": (
        "Wallet session coordinator",
        "Both apps",
        ALL_PLATFORMS,
        "desktop/crates/cloak-desktop-service/src/domains/wallet_review.rs · desktop/crates/cloak-desktop/src/spheres/private_funds/state/session.rs · windows/src-tauri/src/shielded_wallet.rs",
        "Enforces post-auth sessionGeneration fences, blocks stale read overwrites, deletes vault before state files, and resets Tor posture when stopped.",
        False,
        None,
    ),
    "PrivacyPoolsWorkerAndReconcile": (
        "Privacy Pools worker & reconcile",
        "Shared engine",
        ALL_PLATFORMS,
        "wallet/engine/src/{privacy_pools_live,privacy_pools_lifecycle}.rs · wallet/privacy-pools-worker/src/adapter.mjs",
        "Requires worker unlock before proving, synced trees before prepare, secret purge on deposit revert, and safe Ragequit restoration.",
        False,
        None,
    ),
    "WalletEnginePersistenceAndRetry": (
        "Wallet engine persistence & retry",
        "Shared engine",
        ALL_PLATFORMS,
        "wallet/engine/src/session.rs",
        "Gates spends on recovery completeness, persists initial CSW2 snapshot metadata, prevents EIP-7702 disjoint retry double-spends, and persists before refresh.",
        False,
        None,
    ),
    "TaskmarketOpPaymentIntent": (
        "Taskmarket payment intents",
        "Shared core",
        ALL_PLATFORMS,
        "core/crates/cloak-core/src/taskmarket.rs · core/crates/cloak-core/src/spend_guard.rs",
        "Enforces strict OpPhase transitions, preserves SpendLedger holds across HTTP 409/503, keeps HTTP 202 recording_pending honest, and reconciles pending ops.",
        False,
        None,
    ),
    "TaskmarketArtifactUpload": (
        "Taskmarket artifact upload",
        "Shared core",
        ALL_PLATFORMS,
        "core/crates/cloak-core/src/taskmarket.rs",
        "Verifies approved SHA-256 freshness, keeps submit bodies non-empty on artifact reuse, blocks silent binary clean scans, and re-uploads expired R2 artifacts.",
        False,
        None,
    ),
    "TaskmarketEventCursor": (
        "Taskmarket event cursor",
        "Shared core",
        ALL_PLATFORMS,
        "core/crates/cloak-core/src/taskmarket.rs",
        "Scopes polling cursors by (baseUrl, chainId, wallet), persists events atomically before cursor advance, and bounds event/notification queues.",
        False,
        None,
    ),
    "TaskmarketSupervisionGate": (
        "Taskmarket supervision gate",
        "Both apps",
        ALL_PLATFORMS,
        "core/crates/cloak-core/src/taskmarket.rs · core/crates/cloak-ffi/src/dispatch.rs · windows/src-tauri/src/lib.rs",
        "Enforces SecurityProfile/Tor across resume and MCP, blocks new commitments while paused, requires server-verified withdrawal pins, and guards sealed wallets.",
        False,
        None,
    ),
    "TaskmarketExecutionAndGuardrails": (
        "Taskmarket execution guardrails",
        "Shared core",
        ALL_PLATFORMS,
        "core/crates/cloak-core/src/taskmarket.rs",
        "Locks post-dispatch ambiguity holds, enforces paused/pin guardrails, and guarantees reconciling HTTP 402 resume liveness.",
        False,
        None,
    ),
    "DarkbloomAndSglQoS": (
        "Darkbloom & SGL QoS",
        "Desktop app",
        ALL_PLATFORMS,
        "desktop/crates/cloak-desktop/src/spheres/work/darkbloom.rs · desktop/crates/cloak-desktop-service/src/domains/local_runtime.rs",
        "Restricts Earn to Private Cloud, preserves Earn intent across burst yields, and guarantees install-state closure.",
        False,
        None,
    ),
    "MemoryGovernorAndKvCache": (
        "Memory governor & KV cache",
        "Shared core",
        ALL_PLATFORMS,
        "core/crates/cloak-core/src/memory_governor.rs · core/crates/cloak-core/src/kv_cache.rs",
        "Enforces heavy-slot mutual exclusion over budget, prevents orphaned heavy processes on idle sweep, and forbids all-zero sealed KV shred keys.",
        False,
        None,
    ),
    "ParallelDownloadLifecycle": (
        "Parallel range downloads",
        "Shared core",
        ALL_PLATFORMS,
        "core/crates/cloak-core/src/parallel_download.rs",
        "Reports paused progress strictly from completed segments, aborts Range tasks cleanly on stop, and requires SHA-256 verification before commit.",
        False,
        None,
    ),
    "OrbioOAuthAndPrivateText": (
        "Orbio OAuth & Incognito text",
        "Shared core",
        ALL_PLATFORMS,
        "core/crates/cloak-core/src/orbio.rs · core/crates/cloak-door/src/providers/orbio.rs",
        "Serializes rotating refresh tokens, isolates Bearer tokens from collateral hosts, forbids silent downgrade to gateway or post-dispatch retry, and verifies receipts before release.",
        False,
        None,
    ),
    "OpenGradientOhttpAndX402": (
        "OpenGradient OHTTP & x402",
        "Shared core",
        ALL_PLATFORMS,
        "core/crates/cloak-core/src/opengradient/ · core/crates/cloak-door/src/providers/opengradient.rs",
        "Requires local RSA-PSS verification before plaintext release, blocks silent mode or settlement upgrades, prevents uncertain x402 double-sign, and enforces pinned TLS.",
        False,
        None,
    ),
    "EmergencyLockdownPropagation": (
        "Emergency Local-only lockdown",
        "Both apps",
        ALL_PLATFORMS,
        "desktop/crates/cloak-desktop-service/src/domains/lifecycle.rs · desktop/crates/cloak-desktop-service/src/domains/wallet_review.rs · handoff/server.go",
        "Propagates Local-only lockdown across Control, ShieldedWallet, ZcashWallet, and Handoff without silent unlock or helper respawn.",
        False,
        None,
    ),
    "ZcashWalletLifecycle": (
        "Zcash shielded wallet",
        "Both apps",
        ALL_PLATFORMS,
        "wallet/zcash-worker · desktop/crates/cloak-desktop/src/spheres/private_funds/rail_panels/zcash.rs · windows/src-tauri/src/zcash_wallet.rs",
        "Maintains single SQLCipher worker ownership, preserves outcomeUnknown on broadcast errors, and prevents locked states from reverting to ready.",
        False,
        None,
    ),
    "McpFirewallAndBudgetGrants": (
        "MCP firewall & budget grants",
        "Both apps",
        ALL_PLATFORMS,
        "core/crates/cloak-core/src/mcp_firewall.rs · core/crates/cloak-door/src/context_api.rs · desktop/crates/cloak-desktop/src/spheres/apps/rules.rs",
        "Blocks JSON-RPC batch/split-frame bypasses, keeps prompt-injection scans active after secret scrubbing, and never fails open on exhausted budget grants.",
        False,
        None,
    ),
    "CircleGatewayAndTempoPersistence": (
        "Circle Gateway & Tempo persistence",
        "Both apps",
        ALL_PLATFORMS,
        "guest/sender/src/arc.rs · core/crates/cloak-core/src/tempo.rs",
        "Persists burn attestations before gatewayMint, fails closed on corrupt tempo-deposit.json, and prevents concurrent deposit writes after cancel.",
        False,
        None,
    ),
    "MultiWindowHudAndHibernation": (
        "Multi-window HUD & hibernation",
        "Windows/Linux",
        WIN_LINUX,
        "windows/src-tauri/src/lib.rs · windows/src/windows/FailClosedHudShell.tsx",
        "Queues cold-boot HUD events across 30s tray WebView hibernation, isolates preview prompts from live prompts, and prevents resolved prompt resurrection.",
        False,
        None,
    ),
    "MacOsModelDownloadAndDirectSender": (
        "macOS download & DirectSender",
        "macOS desktop",
        MAC_ONLY,
        "desktop/crates/cloak-desktop-service/src/domains/local_runtime/model_download.rs · desktop/crates/cloak-desktop-service/src/domains/door_gateway.rs",
        "Prevents downloading wedges on FFI/cancel errors, enforces single active DirectSender via tokens, and coalesces Door.open() listeners.",
        False,
        None,
    ),
    "PhoneCompanionBrokerAndLock": (
        "Phone companion broker & lock",
        "Both apps",
        ALL_PLATFORMS,
        "handoff/companion.go · handoff/server.go · desktop/crates/cloak-desktop/src/spheres/regents/companion.rs",
        "Prevents chat traffic from blocking emergency locks, preserves meshLocked on unpair, requires verified device pubkey signatures, and preserves pending approvals.",
        False,
        None,
    ),
    "ChatTurnAndDraftLifecycle": (
        "Chat turn & draft lifecycle",
        "Both apps",
        ALL_PLATFORMS,
        "desktop/crates/cloak-desktop-service/src/domains/workspace_agent.rs · desktop/crates/cloak-desktop/src/spheres/chat/saved_work.rs · windows/src/views/ChatView.tsx",
        "Prevents deleted chats from resurrecting via late saves, scopes review sheets per chat, and blocks Quick Bar double-submission during cloud checks.",
        False,
        None,
    ),
    "ShieldedGrantLedger": (
        "Shielded grant ledger",
        "Shared core",
        ALL_PLATFORMS,
        "core/crates/cloak-core/src/shielded_grant_ledger.rs",
        "Enforces host guardrails before reserving budgets, prevents overspend or evicting active reservations, and preserves crash holds as OutcomeUnknown.",
        False,
        None,
    ),
    "EphemeralAllocationAndAck": (
        "Ephemeral allocation & risk ack",
        "Shared engine",
        ALL_PLATFORMS,
        "wallet/engine/src/privacy_pools_live.rs · desktop/crates/cloak-desktop-service/src/domains/wallet_review.rs",
        "Prevents phantom funded vaults, rejects stale risk acknowledgments, and enforces fail-closed ceremony generation matching.",
        False,
        None,
    ),
    "ModelDistributionLifecycle": (
        "Model distribution & seeding",
        "Shared core",
        ALL_PLATFORMS,
        "core/crates/cloak-core/src/model_distribution.rs",
        "Requires full SHA-256 verification before receipt, blocks seeding without committed payloads and grants, protects live leases from GC, and keeps revocations monotonic.",
        False,
        None,
    ),
    "AgentHomeAuthority": (
        "Personal Agent Home authority",
        "Both apps",
        ALL_PLATFORMS,
        "core/crates/cloak-core/src/agent_home.rs · core/crates/cloak-core/src/permissions.rs · core/crates/cloak-door/src/context_api.rs",
        "Strips hard-blocked scopes unconditionally, prevents agent self-escalation, narrows child grants monotonically, and blocks clearnet under Local/Anon profiles.",
        False,
        None,
    ),
    "AgentHomeProposalAndHandoff": (
        "Agent Home proposals & handoffs",
        "Both apps",
        ALL_PLATFORMS,
        "core/crates/cloak-core/src/agent_home.rs · desktop/crates/cloak-desktop-service/src/domains/agent_home.rs · desktop/crates/cloak-desktop/src/spheres/apps/agent_home.rs",
        "Rejects commits after PolicyEpoch drift, blocks delivery of tampered handoff digests, and prevents reporting Stopped without confirmation.",
        False,
        None,
    ),
    "PoidhReadAndIsolation": (
        "POIDH read & draft isolation",
        "Desktop app",
        ALL_PLATFORMS,
        "core/crates/cloak-core/src/poidh/ · desktop/crates/cloak-desktop/src/spheres/work/poidh.rs",
        "Prevents Local Access leakage into isolated drafts, fences stale reads with UUID tokens, handles unavailable detail caches honestly, and confirms clearnet links.",
        False,
        None,
    ),
    "YukonPublishFSM": (
        "Yukon supervised submission & reconcile",
        "Both apps",
        ALL_PLATFORMS,
        "core/crates/cloak-core/src/yukon_ops.rs · desktop/crates/cloak-desktop-service/src/domains/yukon.rs · desktop/crates/cloak-desktop/src/spheres/work/yukon.rs · windows/src/views/YukonView.tsx",
        "Enforces exact-effect ApprovalBindingV3 digests, blocks dispatch on tampered artifacts or trace/epoch drift, guarantees at-most-once dispatch, and keeps post-dispatch reconciliation honest.",
        False,
        None,
    ),
    "PoidhTxIntentAndSupervision": (
        "POIDH transaction supervision & journal",
        "Both apps",
        ALL_PLATFORMS,
        "core/crates/cloak-core/src/poidh/tx.rs · core/crates/cloak-core/src/poidh/mcp.rs · desktop/crates/cloak-desktop/src/spheres/work/poidh.rs",
        "Binds signing to human biometric approval, JCS intent hash, quote expiry, and v3 selectors, locks single dispatch, prevents terminal-state regression, and keeps MCP read-only.",
        False,
        None,
    ),
    "PoidhVoteAndAcceptance": (
        "POIDH weighted voting & pull-payment",
        "Both apps",
        ALL_PLATFORMS,
        "core/crates/cloak-core/src/poidh/rpc.rs · core/crates/cloak-core/src/poidh/tx.rs · desktop/crates/cloak-desktop/src/spheres/work/poidh.rs",
        "Blocks direct claim acceptance after external contributors join, enforces vote deadlines and single vote per round, and separates pull-payment withdrawal from claim acceptance.",
        False,
        None,
    ),
}


def _eval_ast_with_consts(node: ast.AST, consts: dict[str, Any]) -> Any:
    if isinstance(node, ast.Name) and node.id in consts:
        return consts[node.id]
    if isinstance(node, ast.Constant):
        return node.value
    if isinstance(node, ast.Tuple):
        return tuple(_eval_ast_with_consts(elt, consts) for elt in node.elts)
    if isinstance(node, ast.List):
        return [_eval_ast_with_consts(elt, consts) for elt in node.elts]
    if isinstance(node, ast.UnaryOp) and isinstance(node.op, ast.USub) and isinstance(node.operand, ast.Constant):
        return -node.operand.value
    return ast.literal_eval(node)


def _parse_check_py() -> tuple[list[tuple[Any, ...]], list[tuple[Any, ...]], list[tuple[Any, ...]], list[str]]:
    src = CHECK_PY_PATH.read_text(encoding="utf-8")
    tree = ast.parse(src, filename=str(CHECK_PY_PATH))
    consts: dict[str, Any] = {}
    model_checks = conform_checks = policy_checks = None
    lean_theorems: list[str] | None = None

    for node in tree.body:
        if isinstance(node, ast.Assign):
            for tgt in node.targets:
                if isinstance(tgt, ast.Name):
                    if tgt.id in ("POLICY_BOUNDARY", "POLICY_READONLY_BOUNDARY"):
                        consts[tgt.id] = ast.literal_eval(node.value)
                    elif tgt.id == "MODEL_CHECKS":
                        model_checks = _eval_ast_with_consts(node.value, consts)
                    elif tgt.id == "CONFORM_CHECKS":
                        conform_checks = _eval_ast_with_consts(node.value, consts)
                    elif tgt.id == "POLICY_CHECKS":
                        policy_checks = _eval_ast_with_consts(node.value, consts)
        elif isinstance(node, ast.FunctionDef) and node.name == "check_lean_theorems":
            for sub in ast.walk(node):
                if isinstance(sub, ast.Assign):
                    for tgt in sub.targets:
                        if isinstance(tgt, ast.Name) and tgt.id == "theorems":
                            lean_theorems = list(ast.literal_eval(sub.value))

    if model_checks is None or conform_checks is None or policy_checks is None or lean_theorems is None:
        raise RuntimeError("failed to parse MODEL_CHECKS / CONFORM_CHECKS / POLICY_CHECKS / Lean theorems from formal/check.py")
    return model_checks, conform_checks, policy_checks, lean_theorems


def _extract_cfg_properties(cfg_path: Path) -> tuple[list[str], bool]:
    """Extract declared INVARIANT(S) and PROPERTY/PROPERTIES names (excluding TypeOK) from a TLC .cfg."""
    text = cfg_path.read_text(encoding="utf-8")
    props: list[str] = []
    has_liveness = False
    section: str | None = None
    for raw_line in text.splitlines():
        line = raw_line.split("\\*", 1)[0].strip()
        if not line:
            continue
        m_single = re.match(r"^(INVARIANT|PROPERTY)\s+(\w+)$", line)
        if m_single:
            kind, name = m_single.group(1), m_single.group(2)
            if kind == "PROPERTY":
                has_liveness = True
            if name != "TypeOK" and name not in props:
                props.append(name)
            section = None
            continue
        if line in ("INVARIANTS", "PROPERTIES"):
            section = line
            if line == "PROPERTIES":
                has_liveness = True
            continue
        if re.match(r"^(SPECIFICATION|INIT|NEXT|CONSTANTS|CONSTANT|SYMMETRY|CHECK_DEADLOCK|CONSTRAINT|ACTION_CONSTRAINT)\b", line):
            section = None
            continue
        if section in ("INVARIANTS", "PROPERTIES"):
            token = line.split()[0]
            if re.match(r"^[A-Za-z_][A-Za-z0-9_]*$", token) and token != "TypeOK" and token not in props:
                props.append(token)
    return props, has_liveness


def build_catalog() -> dict[str, Any]:
    claims_doc = json.loads(CLAIMS_PATH.read_text(encoding="utf-8"))
    summary = claims_doc["suiteSummary"]
    model_checks, conform_checks, policy_checks, lean_theorems = _parse_check_py()

    on_disk_tla = sorted(p.stem for p in MODELS_DIR.glob("*.tla"))
    on_disk_cfg = sorted(p.stem for p in MODELS_DIR.glob("*.cfg"))

    by_spec: dict[str, list[tuple[Any, ...]]] = {}
    for entry in model_checks:
        spec = entry[0]
        by_spec.setdefault(spec, []).append(entry)

    # Fail closed if formal/CLAIMS.json, formal/check.py, or formal/models/ diverge.
    if len(on_disk_tla) != summary["tlaModelCount"]:
        raise RuntimeError(
            f"formal/CLAIMS.json tlaModelCount ({summary['tlaModelCount']}) != on-disk .tla count ({len(on_disk_tla)})"
        )
    if len(on_disk_cfg) != summary["tlaConfigCount"]:
        raise RuntimeError(
            f"formal/CLAIMS.json tlaConfigCount ({summary['tlaConfigCount']}) != on-disk .cfg count ({len(on_disk_cfg)})"
        )
    if set(on_disk_tla) != set(by_spec):
        missing = sorted(set(on_disk_tla) - set(by_spec))
        extra = sorted(set(by_spec) - set(on_disk_tla))
        raise RuntimeError(f"formal/check.py MODEL_CHECKS mismatch vs formal/models/*.tla (missing={missing}, extra={extra})")
    if len(model_checks) != summary["tlaConfigCount"]:
        raise RuntimeError(
            f"formal/check.py MODEL_CHECKS count ({len(model_checks)}) != formal/CLAIMS.json tlaConfigCount ({summary['tlaConfigCount']})"
        )
    if len(policy_checks) != summary["z3PolicyCheckCount"]:
        raise RuntimeError(
            f"formal/check.py POLICY_CHECKS count ({len(policy_checks)}) != formal/CLAIMS.json z3PolicyCheckCount ({summary['z3PolicyCheckCount']})"
        )
    if len(lean_theorems) != summary["lean4TheoremCount"]:
        raise RuntimeError(
            f"formal/check.py Lean 4 theorem count ({len(lean_theorems)}) != formal/CLAIMS.json lean4TheoremCount ({summary['lean4TheoremCount']})"
        )

    missing_meta = sorted(set(by_spec) - set(MODEL_META))
    extra_meta = sorted(set(MODEL_META) - set(by_spec))
    if missing_meta or extra_meta:
        raise RuntimeError(f"MODEL_META out of sync with formal/check.py (missing={missing_meta}, extra={extra_meta})")

    conform_specs = {entry[0] for entry in conform_checks}
    state_machines: list[dict[str, Any]] = []
    for spec_id, checks in by_spec.items():
        title, scope, platforms, mapped_code, spec_summary, dev_only, engine_extra = MODEL_META[spec_id]
        cfg_props, cfg_liveness = _extract_cfg_properties(MODELS_DIR / f"{spec_id}.cfg")
        has_liveness = cfg_liveness or any(row[3] == "liveness" for row in checks)
        invariants = list(cfg_props)
        for row in checks:
            prop = row[4]
            if prop and prop not in invariants:
                invariants.append(prop)
        if not invariants:
            raise RuntimeError(f"model {spec_id} produced empty invariant list")

        engine_parts: list[str] = []
        if has_liveness:
            engine_parts.append("safety + liveness")
        if engine_extra:
            engine_parts.append(engine_extra)
        engine = f"Everystate TLA+ ({' · '.join(engine_parts)})" if engine_parts else "Everystate TLA+"

        has_conform = spec_id in conform_specs
        if dev_only:
            evidence_status = "dev_only_modeled_and_ci_checked"
        elif has_conform:
            evidence_status = "modeled_and_ci_checked_with_trace_conformance"
        else:
            evidence_status = "modeled_and_ci_checked"

        state_machines.append(
            {
                "id": spec_id,
                "title": title,
                "name": f"{spec_id}.tla",
                "engine": engine,
                "scope": scope,
                "platforms": platforms,
                "configCount": len(checks),
                "evidenceStatus": evidence_status,
                "traceConformanceChecked": has_conform,
                "devOnly": dev_only,
                "mappedCode": mapped_code,
                "summary": spec_summary,
                "invariants": invariants,
            }
        )

    containment_policies = [
        {
            "id": "GuestBoundaryZ3",
            "title": "Sealed VM network & root boundary",
            "name": "cloak-guest-boundary.yaml (4 Z3 checks)",
            "engine": "OpenShell Z3 SMT",
            "scope": "Both apps",
            "platforms": ALL_PLATFORMS,
            "configCount": 4,
            "evidenceStatus": "modeled_and_ci_checked",
            "traceConformanceChecked": False,
            "devOnly": False,
            "mappedCode": "guest/image/init · guest/runner/main.go · reference/wrapper/sandbox",
            "summary": "Verifies 1 valid Sealed VM policy and rejects unsafe egress, L4 exfiltration, and root-escalation candidates (0 undecided).",
            "invariants": [
                "ValidCandidateWithinBoundary",
                "UnsafeEgressExceedsBoundary",
                "UnsafeL4ExfilExceedsBoundary",
                "UnsafeRootExceedsBoundary",
            ],
        },
        {
            "id": "GuestReadOnlyBoundaryZ3",
            "title": "Sealed VM read-only filesystem boundary",
            "name": "cloak-guest-readonly-boundary.yaml (2 Z3 filesystem checks)",
            "engine": "OpenShell Z3 SMT",
            "scope": "Both apps",
            "platforms": ALL_PLATFORMS,
            "configCount": 2,
            "evidenceStatus": "modeled_and_ci_checked",
            "traceConformanceChecked": False,
            "devOnly": False,
            "mappedCode": "reference/wrapper/sandbox · guest/image/init (read_write: [])",
            "summary": "Rejects write candidates targeting read-only /opt/cloak/wrapper and /var/lib/cloak-pay mounts (0 undecided).",
            "invariants": [
                "UnsafeWrapperWriteExceedsBoundary",
                "UnsafePayDiskWriteExceedsBoundary",
            ],
        },
    ]

    vc_theorems = [t.rsplit(".", 1)[-1] for t in lean_theorems if ".ValueConservation." in t]
    bc_theorems = [t.rsplit(".", 1)[-1] for t in lean_theorems if ".BinaryCarryGadget." in t]
    nf_theorems = [t.rsplit(".", 1)[-1] for t in lean_theorems if ".SpentNullifierMonotonicity." in t]
    if len(vc_theorems) + len(bc_theorems) + len(nf_theorems) != len(lean_theorems):
        raise RuntimeError("unexpected Lean 4 theorem module prefix in formal/check.py")

    lean4_toolchain = str(summary["lean4Toolchain"])
    lean4_models = [
        {
            "id": "CloakPPv2ValueConservation",
            "title": "Privacy Pools v2 value conservation (Lean 4)",
            "name": "formal/lean/CloakPPv2/ValueConservation.lean",
            "engine": f"Lean 4 ({lean4_toolchain})",
            "scope": "Protocol model (Shared engine)",
            "platforms": ALL_PLATFORMS,
            "configCount": len(vc_theorems),
            "evidenceStatus": "machine_checked_abstract_model",
            "traceConformanceChecked": False,
            "devOnly": False,
            "mappedCode": "wallet/privacy-pools-worker/src/adapter.mjs · wallet/engine/tests/ppv2_compat_vectors.rs",
            "summary": "Unbounded abstract 1x2 spend value-conservation, output-label inheritance, and 130-bit BitVec correspondence proofs (0 sorryAx; does not extract from Circom R1CS or prove Groth16 soundness).",
            "invariants": vc_theorems,
        },
        {
            "id": "CloakPPv2BinaryCarryGadget",
            "title": "Privacy Pools v2 GF(2) carry-witness gadget (Lean 4)",
            "name": "formal/lean/CloakPPv2/BinaryCarryGadget.lean",
            "engine": f"Lean 4 ({lean4_toolchain})",
            "scope": "Implementation-boundary gadget (Shared engine)",
            "platforms": ALL_PLATFORMS,
            "configCount": len(bc_theorems),
            "evidenceStatus": "machine_checked_abstract_model",
            "traceConformanceChecked": False,
            "devOnly": False,
            "mappedCode": "wallet/lean-interop/src/ppv2_binary_gadget.rs · wallet/lean-interop/tests/ppv2_binary_gadget.rs",
            "summary": "Unbounded completeness, soundness, carry-tamper rejection, and 128-bit overflow rejection for the degree-2 GF(2) ripple-carry 1x2 addition gadget mirrored bit-for-bit in Rust (0 sorryAx; does not cover Poseidon, Merkle paths, or ZK-WHIR hiding).",
            "invariants": bc_theorems,
        },
        {
            "id": "CloakPPv2SpentNullifierMonotonicity",
            "title": "Privacy Pools v2 nullifier monotonicity (Lean 4)",
            "name": "formal/lean/CloakPPv2/SpentNullifierMonotonicity.lean",
            "engine": f"Lean 4 ({lean4_toolchain})",
            "scope": "Protocol model (Shared engine)",
            "platforms": ALL_PLATFORMS,
            "configCount": len(nf_theorems),
            "evidenceStatus": "machine_checked_abstract_model",
            "traceConformanceChecked": False,
            "devOnly": False,
            "mappedCode": "wallet/engine/src/privacy_pools_live.rs · wallet/engine/tests/ppv2_recovery_demo_e2e.rs · wallet/engine/tests/ppv2_milestone1_process_crash.rs",
            "summary": "Hand-written abstract transition proofs that spent nullifier sets grow monotonically and verifier upgrades cannot revive spent notes (0 sorryAx; does not extract from Solidity bytecode).",
            "invariants": nf_theorems,
        },
    ]

    return {
        "schemaVersion": 2,
        "sourceManifest": "formal/CLAIMS.json",
        "checker": claims_doc["checker"],
        "tlaModelCount": summary["tlaModelCount"],
        "tlaConfigCount": summary["tlaConfigCount"],
        "z3EvaluatedCount": summary["z3PolicyCheckCount"],
        "z3UnsupportedCount": summary["z3UnsupportedCount"],
        "lean4TheoremCount": summary["lean4TheoremCount"],
        "lean4Toolchain": lean4_toolchain,
        "traceConformanceCheckCount": len(conform_checks),
        "z3SummaryNote": Z3_SUMMARY_NOTE,
        "scopeDisclaimer": SCOPE_DISCLAIMER,
        "statusLegend": STATUS_LEGEND,
        "stateMachines": state_machines,
        "containmentPolicies": containment_policies,
        "lean4Models": lean4_models,
    }


def render_catalog() -> str:
    return json.dumps(build_catalog(), indent=2, ensure_ascii=False) + "\n"


def main() -> int:
    ap = argparse.ArgumentParser(description="Generate or verify reference/formal-catalog.json from formal/ sources")
    ap.add_argument("--check", action="store_true", help="Fail closed if reference/formal-catalog.json drifted from formal/")
    args = ap.parse_args()

    rendered = render_catalog()
    if args.check:
        if not CATALOG_PATH.is_file() or CATALOG_PATH.read_text(encoding="utf-8") != rendered:
            print(
                f"FORMAL_CATALOG_DRIFT: {CATALOG_PATH.relative_to(ROOT)} is missing or out of sync with formal/CLAIMS.json and formal/check.py.\n"
                "Run `python3 scripts/generate_formal_catalog.py`.",
                file=sys.stderr,
            )
            return 1
        cat = json.loads(rendered)
        print(
            f"FORMAL_CATALOG_OK: {cat['tlaModelCount']} TLA+ models ({cat['tlaConfigCount']} configs), "
            f"{cat['z3EvaluatedCount']} Z3 checks ({cat['z3UnsupportedCount']} unsupported), "
            f"{cat['lean4TheoremCount']} Lean 4 theorems ({cat['traceConformanceCheckCount']} trace checks)."
        )
        return 0

    CATALOG_PATH.write_text(rendered, encoding="utf-8")
    cat = json.loads(rendered)
    print(
        f"FORMAL_CATALOG_WRITTEN: {CATALOG_PATH.relative_to(ROOT)} "
        f"({cat['tlaModelCount']} TLA+ models / {cat['tlaConfigCount']} configs / "
        f"{cat['z3EvaluatedCount']} Z3 / {cat['lean4TheoremCount']} Lean 4)."
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
