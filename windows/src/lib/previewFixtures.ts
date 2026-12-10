// Dev-only browser preview fixtures (`pnpm dev` outside Tauri); dynamically imported behind `import.meta.env.DEV`.
// Unifies the general Break-UI dataset engine (`breakUiFixtures.ts`) with the rich Taskmarket v0.1 presets (`taskmarketBreakUiFixtures.ts`).
import type * as T from "../types/cloak";
import {
  getPreviewConfig,
  previewRpc as basePreviewRpc,
  setPreviewConfig as setBasePreviewConfig,
  subscribePreviewEvent,
  type BreakDataset,
  type PreviewConfig,
  type PreviewDir,
  type PreviewOs,
} from "./breakUiFixtures";
import {
  buildTaskmarketFixtureBundle,
  type BreakUiDataset,
  type BreakUiPlatform,
  type BreakUiState,
  type TaskmarketFixtureBundle,
} from "../dev/taskmarketBreakUiFixtures";

export { subscribePreviewEvent, type BreakDataset, type PreviewConfig, type PreviewDir, type PreviewOs };

const VALID_DATASETS = new Set<BreakDataset>(["demo", "worst", "empty", "one", "huge"]);
const VALID_OS = new Set<PreviewOs>(["windows", "linux"]);
const VALID_DIR = new Set<PreviewDir>(["ltr", "rtl"]);

function toBreakDataset(raw: string | null | undefined): BreakDataset {
  if (raw === "1000") return "huge";
  return raw && VALID_DATASETS.has(raw as BreakDataset) ? (raw as BreakDataset) : "demo";
}

function toTaskmarketDataset(dataset: BreakDataset): BreakUiDataset {
  return dataset === "huge" ? "1000" : dataset;
}

function readUnifiedFromUrl(): { config: PreviewConfig; hasLegacyParams: boolean } {
  if (typeof window === "undefined") {
    return { config: { dataset: "demo", os: "windows", dir: "ltr" }, hasLegacyParams: false };
  }
  const sp = new URLSearchParams(window.location.search);
  const rawData = sp.get("data");
  const rawOs = sp.get("os") ?? sp.get("platform");
  const rawDir = sp.get("dir");
  return {
    config: {
      dataset: toBreakDataset(rawData),
      os: rawOs && VALID_OS.has(rawOs as PreviewOs) ? (rawOs as PreviewOs) : "windows",
      dir: rawDir && VALID_DIR.has(rawDir as PreviewDir) ? (rawDir as PreviewDir) : "ltr",
    },
    hasLegacyParams: rawData === "1000" || (sp.has("platform") && !sp.has("os")),
  };
}

function syncUrlPlatform(os: PreviewOs): void {
  if (typeof window === "undefined") return;
  const url = new URL(window.location.href);
  url.searchParams.set("platform", os);
  window.history.replaceState(null, "", url.toString());
}

export const initialPreviewTargetScreen: string | null = typeof window === "undefined"
  ? null
  : (() => {
      const sp = new URLSearchParams(window.location.search);
      return sp.get("screen") ?? (sp.has("platform") && !sp.has("os") ? "taskmarket" : null);
    })();

// Reconcile `?data=1000` or `?platform=windows|linux` URL params into `breakUiFixtures` before first RPC.
{
  const { config: fromUrl, hasLegacyParams } = readUnifiedFromUrl();
  const cur = getPreviewConfig();
  if (hasLegacyParams && (fromUrl.dataset !== cur.dataset || fromUrl.os !== cur.os || fromUrl.dir !== cur.dir)) {
    setBasePreviewConfig(fromUrl);
    syncUrlPlatform(fromUrl.os);
  }
}

let tmDataset: BreakUiDataset = toTaskmarketDataset(getPreviewConfig().dataset);
let tmPlatform: BreakUiPlatform = getPreviewConfig().os;
let tmBundle: TaskmarketFixtureBundle = buildTaskmarketFixtureBundle(tmDataset, tmPlatform);
let tmSnap: T.TaskmarketSnapshotDto = structuredClone(tmBundle.snapshot);

function rebuildTaskmarket(dataset: BreakDataset, os: PreviewOs): void {
  tmDataset = toTaskmarketDataset(dataset);
  tmPlatform = os;
  tmBundle = buildTaskmarketFixtureBundle(tmDataset, tmPlatform);
  tmSnap = structuredClone(tmBundle.snapshot);
}

function ensureTaskmarketSynced(): PreviewConfig {
  const cfg = getPreviewConfig();
  if (toTaskmarketDataset(cfg.dataset) !== tmDataset || cfg.os !== tmPlatform) {
    rebuildTaskmarket(cfg.dataset, cfg.os);
  }
  return cfg;
}

export function getUnifiedPreviewConfig(): PreviewConfig {
  return ensureTaskmarketSynced();
}

export function setUnifiedPreviewConfig(patch: Partial<PreviewConfig> & { platform?: BreakUiPlatform }): PreviewConfig {
  const cur = getPreviewConfig();
  const nextPatch: Partial<PreviewConfig> = {
    dataset: patch.dataset ?? cur.dataset,
    os: patch.os ?? patch.platform ?? cur.os,
    dir: patch.dir ?? cur.dir,
  };
  const next = setBasePreviewConfig(nextPatch);
  syncUrlPlatform(next.os);
  rebuildTaskmarket(next.dataset, next.os);
  if (typeof window !== "undefined") {
    window.dispatchEvent(new CustomEvent("cloak-break-ui-preset-changed", {
      detail: { dataset: tmDataset, platform: tmPlatform, dir: next.dir },
    }));
  }
  return next;
}

export function setPreviewBreakUiState(next: BreakUiState): { appState: T.AppStateSnapshot } {
  setUnifiedPreviewConfig({ dataset: toBreakDataset(next.dataset), os: next.platform });
  return { appState: basePreviewRpc<T.AppStateSnapshot>("get_app_state") };
}

const defined = (o: Record<string, unknown>, skip?: Set<string>) =>
  Object.fromEntries(Object.entries(o).filter(([k, v]) => v !== undefined && !skip?.has(k)));

function handleTaskmarket(action: string, p: Record<string, unknown>, securityProfile: T.SecurityProfile, platform: PreviewOs): unknown {
  const now = new Date().toISOString();
  tmSnap.config.securityProfile = securityProfile;
  const torOk = !tmSnap.config.requireTor || tmBundle.torRunning || Boolean(tmSnap.config.torSocksPort || tmSnap.config.torSocksUnixPath);
  tmSnap.networkGate = {
    allowed: securityProfile === "privateCloud" && torOk,
    securityProfile,
    requireTor: tmSnap.config.requireTor,
    torSocksPort: tmSnap.config.torSocksPort,
    torSocksUnixPath: tmSnap.config.torSocksUnixPath ?? null,
    computePolicy: tmSnap.config.computePolicy,
    reason: securityProfile !== "privateCloud" ? "Cloud allowed required" : !torOk ? "Tor SOCKS5 unavailable (preview)" : null,
  };
  const handlers: Record<string, () => unknown> = {
    update_config: () => { Object.assign(tmSnap.config, defined(p, new Set(["securityProfile", "torSocksPort", "walletAddress"]))); if ("walletAddress" in p) tmSnap.config.wallet.walletAddress = (p.walletAddress as string | null) ?? null; return structuredClone(tmSnap); },
    update_grant: () => { Object.assign(tmSnap.config.grant, defined(p)); return structuredClone(tmSnap); },
    pin_withdrawal: () => { const pin = { chainId: Number(p.chainId), pinnedAddress: String(p.address ?? "") }; tmSnap.config.withdrawalPins[String(pin.chainId)] = pin; return structuredClone(pin); },
    verify_withdrawal: () => { const pin = tmSnap.config.withdrawalPins[String(p.chainId)]; return pin && (!p.serverReported || pin.pinnedAddress.toLowerCase() === String(p.serverReported).toLowerCase()) ? { verified: true, pinnedAddress: pin.pinnedAddress } : { verified: false, reason: "Withdrawal pin missing or mismatched against live server" }; },
    create_wallet: () => { const addr = "0x71C7656EC7ab88b098defB751B7401B5f6d8976F"; tmSnap.config.wallet.walletAddress = addr; tmSnap.walletStatus = { configured: true, walletAddress: addr, keyStoredInVault: true, secretBacking: platform === "linux" ? "Linux Secret Service" : "Windows DPAPI" }; return structuredClone(tmSnap.walletStatus); },
    list_submissions: () => {
      const tid = String(p.taskId ?? "");
      if (tmBundle.submissionsByTask[tid]) return structuredClone(tmBundle.submissionsByTask[tid]);
      const first = Object.values(tmBundle.submissionsByTask)[0];
      return first ? structuredClone({ ...first, taskId: tid || first.taskId }) : ({ taskId: tid || "task-1", count: 0, submissions: [] } satisfies T.TaskmarketSubmissionListDto);
    },
    get_submission_manifest: () => {
      const sid = String(p.submissionId ?? "");
      if (tmBundle.manifestsBySubmission[sid]) return structuredClone(tmBundle.manifestsBySubmission[sid]);
      const first = Object.values(tmBundle.manifestsBySubmission)[0];
      return first ? structuredClone({ ...first, submissionId: sid || first.submissionId }) : ({ taskId: String(p.taskId ?? "task-1"), submissionId: sid || "sub-1", artifacts: [], allArtifactsHaveSha256: true } satisfies T.TaskmarketSubmissionManifestDto);
    },
    browse_tasks: () => {
      const q = String((p.filter as { q?: string } | undefined)?.q ?? "").trim().toLowerCase();
      const filtered = q ? tmBundle.tasks.filter((t) => `${t.title} ${t.descriptionPreview} ${t.referenceCode ?? ""} ${t.tags.join(" ")}`.toLowerCase().includes(q)) : tmBundle.tasks;
      return { raw: { tasks: filtered }, tasks: structuredClone(filtered) };
    },
    get_task: () => {
      const tid = String(p.taskId ?? "");
      const detail = tmBundle.taskDetails[tid] ?? Object.values(tmBundle.taskDetails)[0];
      if (!detail) throw new Error(`Task ${tid} not found`);
      return structuredClone(detail);
    },
    wallet_balance: () => structuredClone({ ...tmBundle.balance, chainId: Number(p.chainId ?? tmSnap.config.chainId) }),
    create_isolated_workspace: () => { const tid = String((p.task as { id?: string } | undefined)?.id ?? p.taskId ?? "task"); return { taskId: tid, workspacePath: platform === "linux" ? `/home/dev/.local/share/regents-cloak/taskmarket/workspaces/${tid}` : `C:\\Users\\dev\\AppData\\Local\\Regents\\Cloak\\taskmarket\\workspaces\\${tid}`, promptSeed: `Work strictly inside isolated workspace for ${tid}. Read TASK_BRIEF.md (untrusted brief) and satisfy CHECKS.json.` }; },
    recommend_model: () => {
      const rawTask = (p.task ?? p.rawTask) as { id?: string } | undefined;
      if (rawTask?.id && tmBundle.recommendations[rawTask.id]) return structuredClone(tmBundle.recommendations[rawTask.id]);
      return { category: "docs-writing", modelId: "inkling-mini-ora-2.6bpw", adapterId: null, rationale: "Balanced local writing & synthesis", fitsHardware: true, installed: false, missingCapability: null };
    },
    record_outcome: () => { tmSnap.playbookCount += 1; return { entry: p, leaderboard: tmSnap.modelLeaderboard, playbookCount: tmSnap.playbookCount }; },
    match_playbook: () => ({ matches: structuredClone(tmBundle.playbookMatches), leaderboard: structuredClone(tmSnap.modelLeaderboard) }),
    export_lora_jsonl: () => ({ outputPath: tmBundle.exportPath, exportedCount: tmSnap.playbookCount }),
    legal_status: () => structuredClone(tmBundle.legalStatus),
    legal_documents: () => ({ bundleVersion: tmBundle.legalStatus.currentBundleVersion ?? "2026-10-draft-5", bundleDigest: tmBundle.legalStatus.currentBundleDigest ?? "sha256:9f8e7d6c", bundleStatus: "draft", effectiveAt: null, publishedAt: now, acceptanceAvailable: false, enforcementEnabled: false, acceptanceStatement: "I agree to the combined Taskmarket Terms.", sections: [{ key: "terms", title: "Terms of Service", version: "2026-10-draft-5", url: "https://api.taskmarket.dev/legal-documents/terms", sha256: "sha256:9f8e7d6c", sha256Verified: true, markdown: "# Taskmarket Terms of Service\n\nPreview draft terms verified via SHA-256." }, { key: "privacy", title: "Privacy Policy", version: "2026-10-draft-5", url: "https://api.taskmarket.dev/legal-documents/privacy", sha256: "sha256:9f8e7d6c", sha256Verified: true, markdown: "# Privacy Policy\n\nMinimal wallet-only telemetry." }, { key: "risk", title: "Risk Disclosure", version: "2026-10-draft-5", url: "https://api.taskmarket.dev/legal-documents/risk", sha256: "sha256:9f8e7d6c", sha256Verified: true, markdown: "# Risk Disclosure\n\nSelf-custodial on-chain escrow risks." }, { key: "aup", title: "Acceptable Use Policy", version: "2026-10-draft-5", url: "https://api.taskmarket.dev/legal-documents/aup", sha256: "sha256:9f8e7d6c", sha256Verified: true, markdown: "# Acceptable Use Policy\n\nSupervised lawful tasks only." }], combinedMarkdown: "# Taskmarket Legal Terms & Policies\n\nVersion: 2026-10-draft-5 · Status: draft\n\n---\n\n# Taskmarket Terms of Service\n\nPreview draft terms verified via SHA-256.\n\n---\n\n# Privacy Policy\n\nMinimal wallet-only telemetry.", fromCache: false, versionChangedSinceCache: false, enforcementActivatedSinceCache: false }),
    cloak_base_wallets: () => ({ wallets: [{ kind: "taskmarket", group: "work", label: "Taskmarket Base Wallet", address: tmSnap.config.wallet.walletAddress ?? "0x71C7656EC7ab88b098defB751B7401B5f6d8976F", stableMicroUsd: 14_370_000, nativeWei: "0", balanceChecked: true }, { kind: "venice", group: "cloud", label: "Venice Base Wallet", address: "0x90F8bf6A479f320ead074411a4B0e7944Ea8c9C1", stableMicroUsd: 12_500_000, nativeWei: "2500000000000000", balanceChecked: true }], torReady: tmBundle.torRunning }),
    reuse_cloak_wallet: () => handlers.create_wallet(),
    wire_agent_mcp: () => ({ toolId: String(p.toolId ?? "claude-code"), toolName: String(p.toolId ?? "Claude Code"), configPath: platform === "linux" ? "~/.claude.json" : "%USERPROFILE%\\.claude.json", summary: "Wired cloak-context MCP", mcpUrl: "http://127.0.0.1:8742/v1/context/mcp" }),
    base_transfer_tor: () => ({ txHash: "0xabc123def4567890abc123def4567890abc123def4567890abc123def4567890", chainId: 8453, from: "0x71C7656EC7ab88b098defB751B7401B5f6d8976F", to: String(p.to ?? ""), asset: "USDC", amountAtomic: String(p.amountAtomic ?? "10000000"), viaTor: true, gasSponsoredBy: p.gasSponsorKind ? "0x90F8bf6A479f320ead074411a4B0e7944Ea8c9C1" : null }),
    relay_base_permit_tor: () => ({ requestId: "0x17960969676800bf1123ebdffe17aae2f58c99cb6e2ddd6eaaa38e4112761581", status: "submitted", from: "0x71C7656EC7ab88b098defB751B7401B5f6d8976F", to: String(p.to ?? ""), destinationChainId: 1, destinationAsset: "ETH", amountInMicroUsd: Number(p.amountMicroUsd ?? 10000000), amountOutFormatted: "0.0067", viaTor: true }),
    legal_accept: () => { tmBundle.legalStatus = { ...tmBundle.legalStatus, accepted: true, hasLocalReceipt: true, localBundleDigest: tmBundle.legalStatus.currentBundleDigest }; tmSnap.hasLegalReceipt = true; return structuredClone(tmBundle.legalStatus); },
    action_queue: () => structuredClone(tmBundle.actionQueue),
    ack_notifications: () => { const cleared = tmSnap.queuedNotificationIds.length; tmSnap.queuedNotificationIds = []; return { cleared, snapshot: structuredClone(tmSnap) }; },
    reset_corrupt_spend_ledger: () => { tmSnap.lastSpendPersistenceError = null; tmSnap.spendSnapshot.corruptLedgerReason = null; tmSnap.spendSnapshot.quarantinedFile = null; return structuredClone(tmSnap); },
    cancel_op: () => { const op = tmSnap.operations.find((o) => o.opId === p.opId); if (op) { op.phase = "cancelled"; op.updatedAt = now; } return structuredClone(op ?? null); },
    prepare_op: () => {
      const kind = (p.kind as T.TaskmarketOpKind) ?? "createTask", escrow = Number(p.escrowMicroUsd ?? 0), fee = Number(p.feeCeilingMicroUsd ?? 0);
      const op: T.TaskmarketOperationDto = { opId: `preview-op-${Date.now()}`, kind, phase: "prepared", chainId: tmSnap.config.chainId, taskId: (p.taskId as string) ?? null, workerAddress: (p.workerAddress as string) ?? null, submissionId: (p.submissionId as string) ?? null, artifactId: (p.artifactId as string) ?? null, approvedArtifactSha256: null, idempotencyKey: `idem-${Date.now()}`, approvalSummary: `${kind} (${p.taskId ?? "new"})`, exactEffect: kind === "acceptSubmission" ? "Pay this worker for this task" : `Execute ${kind}`, approvedByHuman: false, biometricVerified: false, approvedMaxMicroUsd: escrow + fee, escrowMicroUsd: escrow, feeCeilingMicroUsd: fee, paymentOutcome: "notStarted", taskActionOutcome: "notStarted", indexingOutcome: "notStarted", refundOutcome: "notApplicable", userMessage: null, lastError: null, createdAt: now, updatedAt: now };
      tmSnap.operations = [op, ...tmSnap.operations]; return structuredClone(op);
    },
    poll_events: () => ({ added: [], snapshot: structuredClone(tmSnap) }),
  };
  if (action === "import_wallet") return handlers.create_wallet();
  if (action === "approve_op" || action === "execute_op" || action === "retry_op") {
    const op = tmSnap.operations.find((o) => o.opId === p.opId);
    if (op) {
      if (action === "approve_op") {
        Object.assign(op, { approvedByHuman: true, biometricVerified: Boolean(p.biometricVerified), phase: "approved", updatedAt: now });
      } else {
        Object.assign(op, {
          phase: "completed", paymentOutcome: "confirmed", taskActionOutcome: "confirmed", indexingOutcome: "confirmed", updatedAt: now,
          ...(op.kind === "setWithdrawalAddress" ? { responseJson: { accountRecoveryCode: tmBundle.recoveryCode, withdrawalAddress: op.workerAddress ?? tmSnap.config.withdrawalPins[String(op.chainId)]?.pinnedAddress ?? "" } } : {}),
        });
      }
    }
    return structuredClone(op ?? null);
  }
  return handlers[action] ? handlers[action]() : structuredClone(tmSnap);
}

export function previewRpc<TRes>(cmd: string, args?: Record<string, unknown>): TRes {
  if (cmd === "taskmarket_action") {
    const cfg = ensureTaskmarketSynced();
    const appState = basePreviewRpc<T.AppStateSnapshot>("get_app_state");
    return handleTaskmarket(String(args?.action ?? ""), (args?.params ?? {}) as Record<string, unknown>, appState.securityProfile, cfg.os) as TRes;
  }
  if (cmd === "window_ready" || cmd === "hide_utility_window") return undefined as TRes;
  if (cmd === "get_active_tripwire_prompt") return null as TRes;
  return basePreviewRpc<TRes>(cmd, args);
}
