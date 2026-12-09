// Dev-only browser preview fixtures (`pnpm dev` outside Tauri); dynamically imported behind `import.meta.env.DEV`.
import type * as T from "../types/cloak";
import { IDLE_NETWORK_TELEMETRY } from "./networkTelemetry";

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
let state: T.AppStateSnapshot = structuredClone(BASE_STATE);
let aiProfile: T.AiProfileData = { entries: [], enabledCategories: ["about_me", "how_i_work"] };
const tmSnap: T.TaskmarketSnapshotDto = {
  config: { enabled: false, paused: false, adapter: "directApi", baseUrl: "https://api.taskmarket.dev/api", chainId: 84532, securityProfile: "privateCloud", requireTor: false, torSocksPort: null, requireBiometricOnFinancialOps: true, computePolicy: "localOnly", wallet: { walletAddress: null, singleAuthoritativeComputer: true, dedicatedTaskmarketWallet: true }, grant: { rollingFeeAllowanceMicroUsd: 500_000, expiresAt: null, maxActiveCommitments: 1 }, withdrawalPins: {}, bundledCliPath: null, bundledCliWalletDir: null },
  networkGate: { allowed: true, securityProfile: "privateCloud", requireTor: false, torSocksPort: null, computePolicy: "localOnly", reason: null },
  capabilities: { browse: "allowed", prepare: "allowed", claim: "ask", submit: "ask", fund: "ask", accept: "ask", reject: "ask", release: "ask", stake: "unsupported", paidBid: "unsupported", withdraw: "ownerOnly", xmtpEnabled: false },
  walletStatus: { configured: false, walletAddress: null, keyStoredInVault: false, secretBacking: "Preview Vault" },
  operations: [], artifacts: [], events: [], queuedNotificationIds: [], spendSnapshot: structuredClone(EMPTY_SPEND), lastSpendPersistenceError: null, modelLeaderboard: [], playbookCount: 0,
  platformIsolation: { platform: "windows", available: ["browse", "post", "review", "pureFileChecks"], note: "Browsing, posting, review, and pure CSV/JSON/text file checks are available. Untrusted command checks are disabled unless packaged sandbox verification passes — never host shell." },
};

const ARRAY_CMDS = new Set(["detect_coding_tools", "list_connected_apps", "get_pinned_apps", "list_recent_activity", "discover_local_servers", "list_rag_folders", "search_rag", "list_vault_wallets", "list_bridge_transfers", "started_commands", "get_cover_log", "clear_cover_log", "get_offline_data", "read_session_log", "list_voice_notes", "ran_agent_chats", "smart_private_suggestions", "list_private_inbox", "list_knowledge_snapshots", "list_unified_activity", "list_permission_grants", "list_permission_audit", "list_mesh_peers", "check_local_model_updates", "toggle_pin_local_model"]);
const NULL_CMDS = new Set(["check_latest_crash", "reveal_wallet_private_key", "export_chat_receipt", "export_trust_receipt_bundle", "verify_trust_receipt_file", "export_cloud_spend_report", "get_active_permission_prompt"]);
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
  list_pinned_model_artifacts: { artifacts: [], profiles: [], evaluations: [], activeArtifactId: null } satisfies T.PinnedArtifactStoreDto,
  get_platform_isolation_posture: { platform: "windows", level: "stagingDirectoryOnly", mechanism: "Private staging workspace (Job Objects are process/resource limits only)", note: "Preview mode" } satisfies T.PlatformIsolationPostureDto,
  check_local_offline_readiness: { workflowName: "Offline Local Chat", readyOffline: false, items: [], summary: "Preview mode" } satisfies T.OfflineReadinessReportDto,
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
  tmSnap.networkGate = { allowed: state.securityProfile === "privateCloud" && !tmSnap.config.requireTor, securityProfile: state.securityProfile, requireTor: tmSnap.config.requireTor, torSocksPort: null, computePolicy: tmSnap.config.computePolicy, reason: state.securityProfile !== "privateCloud" ? "Cloud allowed required" : tmSnap.config.requireTor ? "Tor SOCKS5 unavailable (preview)" : null };
  const handlers: Record<string, () => unknown> = {
    update_config: () => { Object.assign(tmSnap.config, defined(p, new Set(["securityProfile", "torSocksPort", "walletAddress"]))); if ("walletAddress" in p) tmSnap.config.wallet.walletAddress = (p.walletAddress as string | null) ?? null; return structuredClone(tmSnap); },
    update_grant: () => { Object.assign(tmSnap.config.grant, defined(p)); return structuredClone(tmSnap); },
    pin_withdrawal: () => { const pin = { chainId: Number(p.chainId), pinnedAddress: String(p.address ?? "") }; tmSnap.config.withdrawalPins[String(pin.chainId)] = pin; return structuredClone(pin); },
    verify_withdrawal: () => { const pin = tmSnap.config.withdrawalPins[String(p.chainId)]; return pin && (!p.serverReported || pin.pinnedAddress.toLowerCase() === String(p.serverReported).toLowerCase()) ? { verified: true, pinnedAddress: pin.pinnedAddress } : { verified: false, reason: "Withdrawal pin missing or mismatched" }; },
    create_wallet: () => { const addr = "0x71C7656EC7ab88b098defB751B7401B5f6d8976F"; tmSnap.config.wallet.walletAddress = addr; tmSnap.walletStatus = { configured: true, walletAddress: addr, keyStoredInVault: true, secretBacking: "Preview Vault" }; return structuredClone(tmSnap.walletStatus); },
    list_submissions: () => ({ taskId: String(p.taskId ?? "task-1"), count: 1, submissions: [{ submissionId: "sub-preview-1", workerAddress: "0x90F8bf6A479f320ead074411a4B0e7944Ea8c9C1", status: "submitted", artifactCount: 1, artifacts: [] }] } satisfies T.TaskmarketSubmissionListDto),
    get_submission_manifest: () => ({ taskId: String(p.taskId ?? "task-1"), submissionId: String(p.submissionId ?? "sub-preview-1"), artifacts: [{ key: "deliverables/result.csv", fileName: "result.csv", mimeType: "text/csv", sizeBytes: 1024, role: "deliverable", sha256: "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855", hasSha256: true }], allArtifactsHaveSha256: true } satisfies T.TaskmarketSubmissionManifestDto),
    browse_tasks: () => ({ raw: { tasks: [] }, tasks: [] }),
    wallet_balance: () => ({ chainId: tmSnap.config.chainId, walletAddress: String(p.walletAddress ?? tmSnap.config.wallet.walletAddress ?? "0x0"), nativeSymbol: "ETH", nativeWei: "0", stableSymbol: "USDC", stableMicroUsd: 0, rpcError: "Preview mode" }),
    create_isolated_workspace: () => { const tid = String((p.task as { id?: string } | undefined)?.id ?? p.taskId ?? "task"); return { taskId: tid, workspacePath: `preview/workspaces/${tid}`, promptSeed: `Work strictly inside preview/workspaces/${tid}. Read TASK_BRIEF.md (untrusted brief) and satisfy CHECKS.json.` }; },
    recommend_model: () => ({ category: "docs-writing", modelId: "inkling-mini-ora-2.6bpw", adapterId: null, rationale: "Balanced local writing & synthesis", fitsHardware: true, installed: false, missingCapability: null }),
    record_outcome: () => { tmSnap.playbookCount += 1; return { entry: p, leaderboard: tmSnap.modelLeaderboard, playbookCount: tmSnap.playbookCount }; },
    match_playbook: () => ({ matches: [], leaderboard: tmSnap.modelLeaderboard }),
    export_lora_jsonl: () => ({ outputPath: "preview/lora-training.jsonl", exportedCount: tmSnap.playbookCount }),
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
    if (op) Object.assign(op, action === "approve_op" ? { approvedByHuman: true, biometricVerified: Boolean(p.biometricVerified), phase: "approved", updatedAt: now } : { phase: "completed", paymentOutcome: "confirmed", taskActionOutcome: "confirmed", indexingOutcome: "confirmed", updatedAt: now });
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
  taskmarket_action: (a) => handleTaskmarket(String(a?.action ?? ""), (a?.params ?? {}) as Record<string, unknown>),
  get_hermes_status: () => ({ detected: true, hasDesktopApp: true, desktopAppPath: "/Applications/Hermes.app", desktopVariant: "full", hasCli: true, cliPath: "/usr/local/bin/hermes", activeProfile: "default", profiles: [{ name: "default", homeDir: "~/.hermes", configPath: "~/.hermes/config.yaml", isActive: true, providerWired: false, activeModelRouted: false, localAuxEnabled: false, contextMcpWired: false, pluginInstalled: false, hasMemories: true }] }) satisfies T.HermesInstallationStatusDto,
  wire_hermes_privacy: (a) => {
    const o = (a?.options ?? {}) as T.HermesWireOptionsDto;
    return { profileName: o.profileName ?? "default", configPath: "~/.hermes/config.yaml", pluginPath: "~/.hermes/plugins/model-providers/cloak", wire: { toolId: "hermes", toolName: "Hermes", mode: "nativeConfig", configPath: "~/.hermes/config.yaml", summary: "Privacy ON for Hermes (preview).", launchHint: "Open Hermes Desktop or run `hermes`." }, activeModelSwitched: o.switchActiveModel ?? true, localAuxEnabled: Boolean(o.localAuxEnabled) } satisfies T.HermesWireOutcomeDto;
  },
  unwire_hermes_privacy: () => true,
  audit_hermes_cloud_migration: (a) => ({ profileName: (a?.profileName as string | null) ?? "default", scannedFiles: 2, secretFindingCount: 0, piiFindingCount: 0, clean: true, findings: [], summary: "Scanned 2 file(s) in Hermes profile `default`: no secrets or personal identifiers detected (.env excluded)." }) satisfies T.HermesCloudAuditReportDto,
  export_hermes_cloud_bundle: (a) => ({ profileName: (a?.profileName as string | null) ?? "default", outputDir: "~/cloak-hermes-bundle", exportedAt: new Date().toISOString(), files: [], excludedFiles: [".env (never exported)"], totalSecretsRedacted: 0, totalPiiMasked: 0, bundleSha256: "preview0000", summary: "Exported scrubbed Hermes bundle (preview)." }) satisfies T.HermesCloudBundleExportDto,
  get_hermes_remote_mcp_status: () => ({ allowedByProfile: true, blockedReason: null, activeLeases: [] }) satisfies T.HermesRemoteMcpStatusDto,
  create_hermes_remote_mcp_lease: () => ({ lease: { id: "lease-1", label: "Hermes Cloud", tokenPrefix: "cloak-rmcp-preview", createdAt: new Date().toISOString(), expiresAt: new Date(Date.now() + 3600000).toISOString(), remainingMinutes: 60, allowedTools: ["cloak_get_profile", "cloak_search_library", "cloak_get_projects"], callCount: 0, secretsRedactedCount: 0 }, oneTimeToken: "cloak-rmcp-preview", sshTunnelCommand: "ssh -N -R 127.0.0.1:8743:127.0.0.1:8742 <user>@<host>", tailscaleServeCommand: "tailscale serve --https=8743 http://127.0.0.1:8742/v1/context/mcp", remoteHermesYamlSnippet: "mcp_servers:\n  cloak-desktop-vault:\n    url: http://127.0.0.1:8743/v1/context/mcp" }) satisfies T.HermesRemoteMcpCreateOutcomeDto,
  revoke_hermes_remote_mcp_lease: () => 1,
};

export function previewRpc<TRes>(cmd: string, args?: Record<string, unknown>): TRes {
  if (cmd in RPC_HANDLERS) return RPC_HANDLERS[cmd](args) as TRes;
  if (STATE_CMDS.has(cmd)) return structuredClone(state) as TRes;
  if (ARRAY_CMDS.has(cmd)) return [] as unknown as TRes;
  if (NULL_CMDS.has(cmd)) return null as unknown as TRes;
  return cmd in STATIC_RESPONSES ? (structuredClone(STATIC_RESPONSES[cmd]) as TRes) : (undefined as unknown as TRes);
}
