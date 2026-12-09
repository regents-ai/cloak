// Dev-only browser preview fixtures (`pnpm dev` outside Tauri); dynamically imported behind `import.meta.env.DEV`.
import type * as T from "../types/cloak";
import { IDLE_NETWORK_TELEMETRY } from "./networkTelemetry";
import { buildTaskmarketFixtureBundle, readBreakUiFromUrl, type BreakUiState, type TaskmarketFixtureBundle } from "../dev/taskmarketBreakUiFixtures";

const EMPTY_SPEND = { spentTodayMicroUsd: 0, reservedMicroUsd: 0, spentThisMonthMicroUsd: 0, reservedThisMonthMicroUsd: 0, corruptLedgerReason: null, quarantinedFile: null, recentReceipts: [] };
const EMPTY_CATALOG: T.GgufCatalogSnapshotDto = { gpuBackend: "cpu", modelsDir: "", llamaServerAvailable: false, memoryGb: 16, freeDiskBytes: 256_000_000_000, models: [], activeDownloads: [] };
const EMPTY_OVERRIDES: T.UserModelOverridesReportDto = { path: null, overrides: [], diagnostics: [] };
const kv = (mode: "ephemeral" | "sealed"): T.EncryptedKvCacheStatusDto => ({ directory: "", mode, entryCount: 0, usedBytes: 0, maxBytes: 2_147_483_648 });
const BASE_STATE: T.AppStateSnapshot = {
  securityProfile: "privateCloud", firewallLevel: "standard", firewallCustomHighlights: [], doorPort: 8742, door: { state: "open", port: 8742 }, doorPaused: false,
  firewallSnapshot: { securityProfile: "privateCloud", blockSecrets: true, tripwireHud: true, maskEntities: true, neuralPiiFailurePolicyIsBlock: true, rewriteMode: "review", tokenTor: true, nearTor: false, nearRequireSignature: true, cover: true, clipboardSecretGuard: false, boundlessAttribution: false },
  defaultRoute: "local", defaultModel: "cloak-local", localServerUrl: null, doorModel: "cloak-local", smartAutoFailover: false, chatModels: {}, privateWords: "",
  localVoiceAutoSpeak: false, localUseDownloadedVoice: false, neuralPii: false, responseEffort: "medium", welcomed: true, completedCodingAgentQuickstart: false,
  veniceAllTiers: false, venicePays: "key", proofFreshness: "tenMinutes", freeMemory: "twoMinutes", quickBarShortcut: "Alt+Space", quickBarRefusal: null,
  checkUpdatesAutomatically: true, updateAvailable: null, unfilteredLocal: false, projectProfiles: [], activeProjectId: null, nearShareTraces: false,
  localUseMemory: true, localSyncHermesMemory: false, localShareMachineInfo: false, walletTermsAccepted: false, walletTermsAcceptedAt: null,
  anonFundsTermsAccepted: true, anonFundsTermsAcceptedAt: null, spendSnapshot: EMPTY_SPEND, platform: "windows", autoWithdrawBeforeExpiry: false,
  spendPolicy: { enabled: true, dailyLimitMicroUsd: 10_000_000, monthlyLimitMicroUsd: 100_000_000, perCallLimitMicroUsd: 500_000, allowedNetworks: ["base", "tempo", "ethereum", "arc"] },
  surplusPrivacyLevel: "zero_retention", surplusRequireZdr: true, surplusTrustedOnly: true, surplusRouteObjective: "price", surplusMinDiscountPct: null,
  surplusProviderPin: null, surplusMaxTurnMicroUSD: 250_000, surplusPreferPermit2Upto: false, surplusUncertainPayment: null, veniceUncertainTopUp: null, localUseAiProfile: false, trayCreditGlance: null,
};
let breakUi: BreakUiState = readBreakUiFromUrl();
let tmBundle: TaskmarketFixtureBundle = buildTaskmarketFixtureBundle(breakUi.dataset, breakUi.platform);
let state: T.AppStateSnapshot = { ...structuredClone(BASE_STATE), platform: breakUi.platform, securityProfile: tmBundle.snapshot.networkGate.securityProfile };
let aiProfile: T.AiProfileData = { entries: [], enabledCategories: ["about_me", "how_i_work"] };
let tmSnap: T.TaskmarketSnapshotDto = structuredClone(tmBundle.snapshot);

export function setPreviewBreakUiState(next: BreakUiState): { appState: T.AppStateSnapshot } {
  breakUi = next;
  tmBundle = buildTaskmarketFixtureBundle(next.dataset, next.platform);
  tmSnap = structuredClone(tmBundle.snapshot);
  state = {
    ...structuredClone(BASE_STATE),
    platform: next.platform,
    securityProfile: tmSnap.networkGate.securityProfile,
    firewallSnapshot: { ...BASE_STATE.firewallSnapshot, securityProfile: tmSnap.networkGate.securityProfile },
  };
  return { appState: structuredClone(state) };
}

const ARRAY_CMDS = new Set(["detect_coding_tools", "list_connected_apps", "get_pinned_apps", "list_recent_activity", "discover_local_servers", "list_rag_folders", "search_rag", "list_vault_wallets", "list_bridge_transfers", "started_commands", "get_cover_log", "clear_cover_log", "get_offline_data", "read_session_log", "list_voice_notes", "ran_agent_chats", "smart_private_suggestions", "list_private_inbox", "list_knowledge_snapshots", "list_unified_activity", "list_permission_grants", "list_permission_audit", "list_mesh_peers", "list_provider_definitions", "check_local_model_updates", "toggle_pin_local_model"]);
const NULL_CMDS = new Set(["check_latest_crash", "reveal_wallet_private_key", "export_chat_receipt", "export_trust_receipt_bundle", "verify_trust_receipt_file", "export_cloud_spend_report", "get_active_permission_prompt", "get_active_tripwire_prompt"]);
const STATE_CMDS = new Set(["get_app_state", "set_door_port", "clear_spend_receipts", "reset_spend_ledger", "set_chat_model", "set_local_server", "upsert_project_profile", "delete_project_profile", "set_active_project_profile"]);
const PHASE3_STOPPED: T.Phase3RuntimeStatusDto = { torState: "stopped", torBootstrapPercent: 0, torSummary: "Tor stopped (preview)", torBinaryPath: null, coverTargetCount: 12, hypervPreflight: { ready: false, remediationPowershell: null, summary: "Preview mode", checks: [] }, vmState: "stopped", vmSummary: "Sealed VM stopped", zkapiReady: false, torStop: null, vmStop: null, vmLastCheck: null };
const REWORDING_MODEL: T.RewordingModelDto = { id: "small-lead-gguf-grammar", name: "Rewriter", state: "notInstalled", totalBytes: 1_500_000_000, downloadedBytes: 0, needsMemoryGb: 2, fits: true, blocked: null, canReword: false };
const ZERO_RAG: T.RagIndexSize = { fileCount: 0, chunkCount: 0, bytes: 0 };
const STATIC_RESPONSES: Record<string, unknown> = {
  read_chats: { saving: true, chats: [] }, get_launch_at_login: false, set_launch_at_login: false,
  get_phase3_runtime_status: PHASE3_STOPPED, start_tor_daemon: PHASE3_STOPPED, stop_tor_daemon: PHASE3_STOPPED, start_zkapi_vm: PHASE3_STOPPED, stop_zkapi_vm: PHASE3_STOPPED,
  list_gguf_catalog: EMPTY_CATALOG, get_rewording_model: REWORDING_MODEL, download_rewording_model: REWORDING_MODEL,
  get_rag_index_size: ZERO_RAG, clear_rag_index: ZERO_RAG, open_user_model_overrides: EMPTY_OVERRIDES,
  get_kv_cache_status: kv("ephemeral"), shred_kv_cache: { shreddedCount: 0, status: kv("ephemeral") }, set_kv_cache_persistent: kv("sealed"),
  get_local_models_enhanced: { catalog: EMPTY_CATALOG, recommendedModelIds: [], pinnedModelIds: [], userOverrides: EMPTY_OVERRIDES, kvCache: kv("ephemeral") } satisfies T.LocalModelsEnhancedDto,
  get_managed_llama_status: { running: false, modelId: null, modelName: null, baseUrl: null, gpuBackend: "cpu", hasVisionMmproj: false, summary: "Stopped (preview)", stop: null } satisfies T.ManagedLlamaStatusDto,
  get_provider_credentials_status: { hasNearKey: false, hasVeniceKey: false, hasSurplusKey: false, nearSidecarAvailable: false, nearSidecarPath: null, senderSidecarAvailable: false, torSocksAvailable: false, activeLocalServerUrl: null } satisfies T.ProviderCredentialsStatusDto,
  read_local_memory: { userMd: "", memoryMd: "", userLimit: 4000, memoryLimit: 8000, hasHermesMemories: false } satisfies T.LocalMemorySnapshotDto,
  read_memory: { parts: [{ name: "Shell (preview)", bytes: 42_000_000 }], total: 42_000_000 } satisfies T.MemoryDto,
  get_neural_pii_status: { status: { state: "notDownloaded" }, totalBytes: 12_687_769, formattedSize: "12.1 MB", modelVersion: "1.7.2", isInstalledOnDisk: false, buildInfo: null } satisfies T.NeuralPiiStatusSnapshot,
  get_offline_voice_status: { state: "notDownloaded", downloadedBytes: 0, totalBytes: 418_066_432, currentFile: null, error: null, modelId: "Supertone/supertonic-3", revision: "3cadd1ee", loaded: false } satisfies T.OfflineVoiceStatusDto,
  get_regents_account_state: { connected: false, suspendedByProfile: false, profileNotice: null, deviceId: null, account: null } satisfies T.RegentsAccountStatusDto,
  get_phone_companion_status: { available: false, detectedLanOrigin: null, savedTailscaleOrigin: null, fingerprint: "0000000000000000", pairedDeviceName: null, pendingDeviceName: null, requestId: null, inviting: false, hasGuardianBundle: false, inbox: [], approvals: [], problem: null } satisfies T.PhoneCompanionStatusDto,
  get_wallet_balances: { totalFormattedUsd: "$0.00", totalEthText: null, isEthOnly: false, isLowBalance: false, exceedsBetaGuidance: false, chains: [] } satisfies T.ChainBalanceSummaryDto,
  get_venice_credit_balance: { apiKeyUsd: null, apiKeyDiem: null, apiKeyCanSpend: null, walletCreditUsd: null, walletCreditStop: null, walletBaseUsdcMicro: null, topUpLeastMicroUsd: null, viaTor: true } satisfies T.VeniceCreditBalanceDto,
  get_cloud_spend_summary: { timeframe: "30d", reportedCount: 0, estimatedCount: 0, unresolvedCount: 0, diemCreditsMicroUsd: 0, accountCreditsUsdMicroUsd: 0, walletStablecoinMicroUsd: 0, totalComputeMicroUsd: 0, providerBreakdowns: [] } satisfies T.CloudSpendSummaryDto,
  get_trust_proofs_snapshot: { profile: "privateCloud", hardware: { allowsNear: true, model: "deepseek-ai/DeepSeek-V3.1", nearTor: false, torRunning: false, helperInstalled: false, requireSignature: true, freshness: "tenMinutes", check: null, checkStop: null, sessions: [] }, release: { version: "0.9.4", binarySha256: null, signature: { status: "unverified", detail: "Browser preview", signer: null, thumbprint: null }, updateKeyId: null, commands: [] }, expiry: { state: "noDeposit" }, expiryCare: { status: "unverified", detail: "No active deposit", autoWithdrawBeforeExpiry: false, reminders: [] }, receipts: [] } satisfies T.TrustProofsSnapshotDto,
  list_arc_bridges: { cctpBurns: [], gatewayTransfers: [] } satisfies T.ArcBridges, list_near_traces: { shareTraces: false, tracesDir: "", exported: [] } satisfies T.NearTracesSnapshotDto,
  list_surplus_providers: { providers: [] } satisfies T.SurplusProviderCatalog, surplus_permit2_status: { address: "0x0000000000000000000000000000000000000000", usdcBalanceMicroUsd: 0, allowanceMicroUsd: 0, approved: false } satisfies T.SurplusPermit2Status,
  test_door_connection: { ok: true, latencyMs: 1, summary: "Local Door reachable (preview)" } satisfies T.DoorConnectionCheck,
  verify_near_tee: { ok: false, model: "deepseek-ai/DeepSeek-V3.1", modelServers: 0, gpus: 0, modelKeyFingerprint: null, tlsProtocol: null, tlsKeyExchange: null, hybridPqc: false, summary: "Desktop runtime required to run NEAR TEE attestation." } satisfies T.NearAttestationResultDto,
  test_venice_connection: { ok: false, modelCount: 0, sampleModels: [], viaTor: true, latencyMs: 0, summary: "Desktop runtime required to test Venice API key." } satisfies T.VeniceConnectionCheckDto,
  probe_surplus_route: { ok: false, model: "openai/gpt-4o-mini", latencyMs: 0, receipt: null, summary: "Desktop runtime required to probe Surplus route." } satisfies T.SurplusRouteProbeResult,
  run_secret_firewall_demo: { secretBlocked: true, bytesSent: 0, detectedSecretKinds: ["Stripe API Key"], maskedPiiOutput: "Email [EMAIL_1] about [TERM_1]", restoredPiiOutput: "Email alice@example.com about ProjectOrion", piiRoundtripExact: true, shieldedEntityCount: 2, summary: "Secret blocked (0 bytes sent) and 2 entities round-tripped." } satisfies T.SecretFirewallDemoResult,
  generate_diagnostic_report: { text: "Regents Cloak v0.9.4 preview diagnostic report (0 secrets)." } satisfies T.DiagnosticReportDto,
  read_license_notices: "See Credits dialog in the desktop app.", scrub_clipboard_secrets: { scrubbedCount: 1 }, scrub_feedback_secrets: { scrubbed: "", count: 0 },
  submit_cloak_feedback: { ok: true, id: "fb_preview000000000", riskLevel: "clean", attachmentCount: 0, secretsRedacted: false, message: "Preview mode feedback received." },
  get_network_telemetry: { ...IDLE_NETWORK_TELEMETRY, watcherActive: true, backend: "Browser preview" } satisfies T.NetworkTelemetrySnapshotDto,
};

const defined = (o: Record<string, unknown>, skip?: Set<string>) => Object.fromEntries(Object.entries(o).filter(([k, v]) => v !== undefined && !skip?.has(k)));
function handleTaskmarket(action: string, p: Record<string, unknown>): unknown {
  const now = new Date().toISOString();
  tmSnap.config.securityProfile = state.securityProfile;
  const torOk = !tmSnap.config.requireTor || tmBundle.torRunning || Boolean(tmSnap.config.torSocksPort || tmSnap.config.torSocksUnixPath);
  tmSnap.networkGate = {
    allowed: state.securityProfile === "privateCloud" && torOk,
    securityProfile: state.securityProfile,
    requireTor: tmSnap.config.requireTor,
    torSocksPort: tmSnap.config.torSocksPort,
    torSocksUnixPath: tmSnap.config.torSocksUnixPath ?? null,
    computePolicy: tmSnap.config.computePolicy,
    reason: state.securityProfile !== "privateCloud" ? "Cloud allowed required" : !torOk ? "Tor SOCKS5 unavailable (preview)" : null,
  };
  const handlers: Record<string, () => unknown> = {
    update_config: () => { Object.assign(tmSnap.config, defined(p, new Set(["securityProfile", "torSocksPort", "walletAddress"]))); if ("walletAddress" in p) tmSnap.config.wallet.walletAddress = (p.walletAddress as string | null) ?? null; return structuredClone(tmSnap); },
    update_grant: () => { Object.assign(tmSnap.config.grant, defined(p)); return structuredClone(tmSnap); },
    pin_withdrawal: () => { const pin = { chainId: Number(p.chainId), pinnedAddress: String(p.address ?? "") }; tmSnap.config.withdrawalPins[String(pin.chainId)] = pin; return structuredClone(pin); },
    verify_withdrawal: () => { const pin = tmSnap.config.withdrawalPins[String(p.chainId)]; return pin && (!p.serverReported || pin.pinnedAddress.toLowerCase() === String(p.serverReported).toLowerCase()) ? { verified: true, pinnedAddress: pin.pinnedAddress } : { verified: false, reason: "Withdrawal pin missing or mismatched against live server" }; },
    create_wallet: () => { const addr = "0x71C7656EC7ab88b098defB751B7401B5f6d8976F"; tmSnap.config.wallet.walletAddress = addr; tmSnap.walletStatus = { configured: true, walletAddress: addr, keyStoredInVault: true, secretBacking: breakUi.platform === "linux" ? "Linux Secret Service" : "Windows DPAPI" }; return structuredClone(tmSnap.walletStatus); },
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
    create_isolated_workspace: () => { const tid = String((p.task as { id?: string } | undefined)?.id ?? p.taskId ?? "task"); return { taskId: tid, workspacePath: breakUi.platform === "linux" ? `/home/dev/.local/share/regents-cloak/taskmarket/workspaces/${tid}` : `C:\\Users\\dev\\AppData\\Local\\Regents\\Cloak\\taskmarket\\workspaces\\${tid}`, promptSeed: `Work strictly inside isolated workspace for ${tid}. Read TASK_BRIEF.md (untrusted brief) and satisfy CHECKS.json.` }; },
    recommend_model: () => {
      const rawTask = (p.task ?? p.rawTask) as { id?: string } | undefined;
      if (rawTask?.id && tmBundle.recommendations[rawTask.id]) return structuredClone(tmBundle.recommendations[rawTask.id]);
      return { category: "docs-writing", modelId: "inkling-mini-ora-2.6bpw", adapterId: null, rationale: "Balanced local writing & synthesis", fitsHardware: true, installed: false, missingCapability: null };
    },
    record_outcome: () => { tmSnap.playbookCount += 1; return { entry: p, leaderboard: tmSnap.modelLeaderboard, playbookCount: tmSnap.playbookCount }; },
    match_playbook: () => ({ matches: structuredClone(tmBundle.playbookMatches), leaderboard: structuredClone(tmSnap.modelLeaderboard) }),
    export_lora_jsonl: () => ({ outputPath: tmBundle.exportPath, exportedCount: tmSnap.playbookCount }),
    legal_status: () => structuredClone(tmBundle.legalStatus),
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

const RPC_HANDLERS: Record<string, (args?: Record<string, unknown>) => unknown> = {
  set_security_profile: (a) => { if (a?.profile) { const p = a.profile as T.SecurityProfile; state = { ...state, securityProfile: p, firewallSnapshot: { ...state.firewallSnapshot, securityProfile: p } }; } return structuredClone(state); },
  apply_firewall_preset: (a) => { if (a?.preset) state = { ...state, firewallLevel: a.preset as T.FirewallPreset }; return structuredClone(state); },
  update_firewall_rule: (a) => { if (a?.patch) state = { ...state, firewallSnapshot: { ...state.firewallSnapshot, ...(a.patch as Partial<T.FirewallSettingsSnapshot>) } }; return structuredClone(state); },
  update_spend_policy: (a) => { if (a?.patch) state = { ...state, spendPolicy: { ...state.spendPolicy, ...(a.patch as Partial<T.SpendPolicyDto>) } }; return structuredClone(state); },
  update_settings: (a) => {
    if (a?.patch) {
      const { acceptWalletTerms, clearVeniceUncertainTopUp, clearSurplusUncertainPayment, smartPrivatePreset: _, ...rest } = a.patch as T.AppSettingsPatch;
      state = { ...state, ...(defined(rest) as Partial<T.AppStateSnapshot>), ...(acceptWalletTerms && { walletTermsAccepted: true, walletTermsAcceptedAt: new Date().toISOString() }), ...(clearVeniceUncertainTopUp && { veniceUncertainTopUp: null }), ...(clearSurplusUncertainPayment && { surplusUncertainPayment: null }) };
    }
    return structuredClone(state);
  },
  set_default_route: (a) => { state = { ...state, defaultRoute: (a?.route as T.DoorRoute) ?? state.defaultRoute, smartAutoFailover: typeof a?.smartAutoFailover === "boolean" ? a.smartAutoFailover : state.smartAutoFailover }; return structuredClone(state); },
  restore_defaults: () => { state = structuredClone(BASE_STATE); return structuredClone(state); },
  get_ai_profile: () => structuredClone(aiProfile),
  toggle_ai_profile_category: (a) => { if (a?.category) { const cat = a.category as T.AiProfileCategory; aiProfile = { ...aiProfile, enabledCategories: a.enabled ? Array.from(new Set([...aiProfile.enabledCategories, cat])) : aiProfile.enabledCategories.filter((c) => c !== cat) }; } return structuredClone(aiProfile); },
  add_ai_profile_entry: (a) => { const now = new Date().toISOString(), entry: T.AiProfileEntry = { id: `preview-${Date.now()}`, category: (a?.category as T.AiProfileCategory) ?? "about_me", text: String(a?.text ?? ""), status: "approved", source: "manual", createdAt: now, updatedAt: now }; aiProfile = { ...aiProfile, entries: [entry, ...aiProfile.entries] }; return structuredClone(entry); },
  scrub_preview: (a) => { const raw = String(a?.text ?? ""), has = /sk-[A-Za-z0-9_-]{8,}/.test(raw); return { scrubbed: raw.replace(/sk-[A-Za-z0-9_-]{8,}/g, "[REDACTED_SECRET]"), secretCount: has ? 1 : 0, secretKinds: has ? ["OpenAI API Key"] : [], entityCount: 0 } satisfies T.ScrubPreviewResult; },
  send_chat_turn: (a) => { const req = a?.request as T.ChatTurnRequest | undefined; return { id: req?.turnId ?? "preview-turn", route: req?.route ?? "local", model: req?.model ?? "cloak-local", reply: "Preview mode: start the Regents Cloak desktop app to run live local or cloud inference.", blocked: false, blockReason: null, failure: null, stopped: false, secretKinds: [], entitiesMasked: 0, costMicroUsd: 0, tokens: null, restoredCount: 0, nearSignature: null, sentRequest: null, guarantees: ["Preview only"], timestamp: new Date().toISOString() } satisfies T.ChatTurnResponse; },
  get_phase3_runtime_status: () => ({ ...PHASE3_STOPPED, torState: tmBundle.torRunning ? "running" : "stopped", torBootstrapPercent: tmBundle.torRunning ? 100 : 0, torSummary: tmBundle.torRunning ? "Tor running (preview)" : "Tor stopped (preview)" } satisfies T.Phase3RuntimeStatusDto),
  taskmarket_action: (a) => handleTaskmarket(String(a?.action ?? ""), (a?.params ?? {}) as Record<string, unknown>),
};

export function previewRpc<TRes>(cmd: string, args?: Record<string, unknown>): TRes {
  if (cmd in RPC_HANDLERS) return RPC_HANDLERS[cmd](args) as TRes;
  if (STATE_CMDS.has(cmd)) return structuredClone(state) as TRes;
  if (ARRAY_CMDS.has(cmd)) return [] as unknown as TRes;
  if (NULL_CMDS.has(cmd)) return null as unknown as TRes;
  return cmd in STATIC_RESPONSES ? (structuredClone(STATIC_RESPONSES[cmd]) as TRes) : (undefined as unknown as TRes);
}
