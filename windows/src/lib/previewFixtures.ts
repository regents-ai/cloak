// Dev-only browser preview fixtures (`pnpm dev` outside Tauri); dynamically imported behind `import.meta.env.DEV`.
import type * as T from "../types/cloak";

const BASE_STATE: T.AppStateSnapshot = {
  securityProfile: "privateCloud", firewallLevel: "standard",
  firewallSnapshot: { securityProfile: "privateCloud", blockSecrets: true, tripwireHud: true, maskEntities: true, neuralPiiFailurePolicyIsBlock: true, spendGuardEnabled: true, rewriteMode: "review", tokenTor: true, nearTor: false, nearRequireSignature: true, cover: true, clipboardSecretGuard: false, boundlessAttribution: false },
  firewallCustomHighlights: [], doorPort: 8742, door: { state: "open", port: 8742 }, doorPaused: false,
  defaultRoute: "local", defaultModel: "cloak-local", localServerUrl: null, doorModel: "cloak-local",
  smartAutoFailover: false, chatModels: {}, privateWords: "", localVoiceAutoSpeak: false,
  localUseDownloadedVoice: false, neuralPii: false, responseEffort: "medium", welcomed: true,
  completedCodingAgentQuickstart: false, veniceAllTiers: false, venicePays: "key",
  proofFreshness: "tenMinutes", freeMemory: "twoMinutes", quickBarShortcut: "Alt+Space", quickBarRefusal: null,
  checkUpdatesAutomatically: true, updateAvailable: null, unfilteredLocal: false,
  projectProfiles: [], activeProjectId: null, nearShareTraces: false,
  localUseMemory: true, localSyncHermesMemory: false, localShareMachineInfo: false,
  walletTermsAccepted: false, walletTermsAcceptedAt: null,
  anonFundsTermsAccepted: true, anonFundsTermsAcceptedAt: null,
  spendSnapshot: { spentTodayMicroUsd: 0, reservedMicroUsd: 0, spentThisMonthMicroUsd: 0, reservedThisMonthMicroUsd: 0, corruptLedgerReason: null, quarantinedFile: null, recentReceipts: [] },
  spendPolicy: { enabled: true, dailyLimitMicroUsd: 10_000_000, monthlyLimitMicroUsd: 100_000_000, perCallLimitMicroUsd: 500_000, allowedNetworks: ["base", "tempo", "ethereum", "arc"] },
  platform: "windows", autoWithdrawBeforeExpiry: false, surplusPrivacyLevel: "zero_retention", surplusRequireZdr: true,
  surplusTrustedOnly: true, surplusRouteObjective: "price", surplusMinDiscountPct: null, surplusProviderPin: null,
  surplusMaxTurnMicroUSD: 250_000, surplusPreferPermit2Upto: false, surplusUncertainPayment: null,
  veniceUncertainTopUp: null, localUseAiProfile: false, trayCreditGlance: null,
};
let state: T.AppStateSnapshot = structuredClone(BASE_STATE);
let aiProfile: T.AiProfileData = { entries: [], enabledCategories: ["about_me", "how_i_work"] };
let tmSnap: T.TaskmarketSnapshotDto = {
  config: { enabled: false, paused: false, adapter: "directApi", baseUrl: "https://api.taskmarket.dev/api", chainId: 84532, securityProfile: "privateCloud", requireTor: false, torSocksPort: null, requireBiometricOnFinancialOps: true, computePolicy: "localOnly", wallet: { walletAddress: null, singleAuthoritativeComputer: true, dedicatedTaskmarketWallet: true }, grant: { allowedCategories: ["data-cleaning", "json-extraction", "csv-normalization", "text-summary"], rollingFeeAllowanceMicroUsd: 500_000, feeSpentMicroUsd: 0, expiresAt: null, maxActiveCommitments: 1, allowBrowse: true, allowPrepare: true, askClaim: true, askSubmit: true, askFund: true, askAccept: true, askReject: true, askRelease: true, allowStake: false, allowPaidBids: false }, escrowAuthority: { requirePerTaskApproval: true, maxSingleEscrowMicroUsd: 25_000_000 }, withdrawalPins: {}, bundledCliPath: null, bundledCliWalletDir: null },
  networkGate: { allowed: true, securityProfile: "privateCloud", requireTor: false, torSocksPort: null, computePolicy: "localOnly", reason: null },
  capabilities: { browse: "allowed", prepare: "allowed", claim: "ask", submit: "ask", fund: "ask", accept: "ask", reject: "ask", release: "ask", stake: "unsupported", paidBid: "unsupported", withdraw: "ownerOnly", xmtpEnabled: false },
  walletStatus: { configured: false, walletAddress: null, keyStoredInVault: false, dedicatedTaskmarketWallet: true, secretBacking: "Preview Vault" },
  operations: [], artifacts: [], events: [], queuedNotificationIds: [], spendSnapshot: structuredClone(BASE_STATE.spendSnapshot), lastSpendPersistenceError: null, modelLeaderboard: [], playbookCount: 0,
  platformIsolation: { platform: "windows", available: ["browse", "post", "review", "pureFileChecks"], untrustedCommandChecksEnabled: false, note: "Browsing, posting, review, and pure CSV/JSON/text file checks are available. Untrusted command checks are disabled unless packaged sandbox verification passes — never host shell." },
};

const ARRAY_CMDS = new Set(["detect_coding_tools", "list_connected_apps", "get_pinned_apps", "list_recent_activity", "discover_local_servers", "list_rag_folders", "search_rag", "list_vault_wallets", "list_bridge_transfers", "started_commands", "get_cover_log", "clear_cover_log", "get_offline_data", "read_session_log", "list_voice_notes", "ran_agent_chats", "smart_private_suggestions", "list_private_inbox", "list_knowledge_snapshots", "list_unified_activity", "list_permission_grants", "list_permission_audit"]);
const NULL_CMDS = new Set(["check_latest_crash", "reveal_wallet_private_key", "export_chat_receipt", "export_trust_receipt_bundle", "verify_trust_receipt_file", "export_cloud_spend_report", "get_active_permission_prompt"]);
const STATE_MUTATION_CMDS = new Set(["get_app_state", "set_door_port", "clear_spend_receipts", "reset_spend_ledger", "set_chat_model", "set_local_server", "upsert_project_profile", "delete_project_profile", "set_active_project_profile"]);
const PHASE3_STOPPED: T.Phase3RuntimeStatusDto = {
  torState: "stopped", torBootstrapPercent: 0, torSummary: "Tor stopped (preview)", torSocksAddr: null, torBinaryPath: null, coverTrafficLockedOn: true, coverTargetCount: 12,
  hypervPreflight: { ready: false, osSupported: true, osVersion: "Windows 11", vmComputeAvailable: false, computeCoreDllFound: false, guestKernelFound: false, guestInitrdFound: false, paymentDiskFound: false, torBinaryFound: false, niclessGuaranteed: true, remediationPowershell: null, summary: "Preview mode", checks: [] },
  vmState: "stopped", vmSummary: "Sealed VM stopped", zkapiReady: false, torStop: null, vmStop: null, vmLastCheck: null,
};
const REWORDING_MODEL: T.RewordingModelDto = { id: "small-lead-gguf-grammar", name: "Rewriter", state: "notInstalled", totalBytes: 1_500_000_000, downloadedBytes: 0, needsMemoryGb: 2, fits: true, blocked: null, canReword: false };
const STATIC_RESPONSES: Record<string, unknown> = {
  read_chats: { saving: true, chats: [] }, get_launch_at_login: false, set_launch_at_login: false,
  shielded_wallet_dev_status: { enabled: true, devToggleAvailable: false, gateSource: "public-beta", sidecarPresent: false, sidecarVerified: false, sidecarMessage: "Desktop app required", transportMode: "offline", torSocksAddr: null },
  get_phase3_runtime_status: PHASE3_STOPPED, start_tor_daemon: PHASE3_STOPPED, stop_tor_daemon: PHASE3_STOPPED, start_zkapi_vm: PHASE3_STOPPED, stop_zkapi_vm: PHASE3_STOPPED,
  list_gguf_catalog: { gpuBackend: "cpu", modelsDir: "", llamaServerAvailable: false, llamaServerPath: null, memoryGb: 16, models: [], activeDownloads: [] } satisfies T.GgufCatalogSnapshotDto,
  get_managed_llama_status: { running: false, modelId: null, modelName: null, baseUrl: null, gpuBackend: "cpu", hasVisionMmproj: false, summary: "Stopped (preview)", stop: null } satisfies T.ManagedLlamaStatusDto,
  get_rewording_model: REWORDING_MODEL, download_rewording_model: REWORDING_MODEL,
  get_provider_credentials_status: { hasNearKey: false, hasVeniceKey: false, hasSurplusKey: false, nearSidecarAvailable: false, nearSidecarPath: null, senderSidecarAvailable: false, torSocksAvailable: false, torSocksAddr: null, activeLocalServerUrl: null } satisfies T.ProviderCredentialsStatusDto,
  get_rag_index_size: { fileCount: 0, chunkCount: 0, bytes: 0 } satisfies T.RagIndexSize, clear_rag_index: { fileCount: 0, chunkCount: 0, bytes: 0 } satisfies T.RagIndexSize,
  read_local_memory: { userMd: "", memoryMd: "", userLimit: 4000, memoryLimit: 8000, hasHermesMemories: false, memoriesDir: "", useMemory: true, syncHermes: false, shareMachineInfo: false } satisfies T.LocalMemorySnapshotDto,
  read_memory: { parts: [{ name: "Shell (preview)", bytes: 42_000_000 }], total: 42_000_000 } satisfies T.MemoryDto,
  get_neural_pii_status: { status: { state: "notDownloaded" }, totalBytes: 12_687_769, formattedSize: "12.1 MB", modelVersion: "1.7.2", isInstalledOnDisk: false, isLoaded: false, buildInfo: null } satisfies T.NeuralPiiStatusSnapshot,
  get_offline_voice_status: { state: "notDownloaded", downloadedBytes: 0, totalBytes: 418_066_432, currentFile: null, error: null, modelId: "Supertone/supertonic-3", revision: "3cadd1ee", voiceName: "M1", loaded: false } satisfies T.OfflineVoiceStatusDto,
  get_regents_account_state: { connected: false, suspendedByProfile: false, allowedInCurrentProfile: true, profileNotice: null, deviceId: null, account: null, sessionExpiresAtUnix: null } satisfies T.RegentsAccountStatusDto,
  get_phone_companion_status: { available: false, deviceName: "Preview PC", detectedLanOrigin: null, savedTailscaleOrigin: null, fingerprint: "0000000000000000", pairedDeviceName: null, pendingDeviceName: null, requestId: null, inviting: false, hasGuardianBundle: false, outboxCount: 0, inbox: [], approvals: [], problem: null } satisfies T.PhoneCompanionStatusDto,
  get_wallet_balances: { totalFormattedUsd: "$0.00", totalEthText: null, isEthOnly: false, isLowBalance: false, exceedsBetaGuidance: false, chains: [] } satisfies T.ChainBalanceSummaryDto,
  get_venice_credit_balance: { apiKeyUsd: null, apiKeyDiem: null, apiKeyCanSpend: null, walletCreditUsd: null, walletCanConsume: null, walletCreditStop: null, walletBaseUsdcMicro: null, topUpLeastMicroUsd: null, viaTor: true } satisfies T.VeniceCreditBalanceDto,
  get_cloud_spend_summary: { timeframe: "30d", providerFilter: "all", generatedAt: new Date().toISOString(), totalRequests: 0, reportedCount: 0, estimatedCount: 0, unresolvedCount: 0, diemCreditsMicroUsd: 0, accountCreditsUsdMicroUsd: 0, walletStablecoinMicroUsd: 0, totalComputeMicroUsd: 0, providerBreakdowns: [] } satisfies T.CloudSpendSummaryDto,
  get_trust_proofs_snapshot: {
    profile: "privateCloud",
    hardware: { allowsNear: true, model: "deepseek-ai/DeepSeek-V3.1", nearTor: false, torRunning: false, helperInstalled: false, requireSignature: true, freshness: "tenMinutes", check: null, checkStop: null, sessions: [] },
    release: { version: "0.9.4", binarySha256: null, signature: { status: "unverified", detail: "Browser preview", signer: null, thumbprint: null }, updateKeyId: null, commands: [] },
    expiry: { state: "noDeposit" }, expiryCare: { status: "unverified", scheduledCount: 0, expectedCount: 0, detail: "No active deposit", autoWithdrawBeforeExpiry: false, reminders: [] }, receipts: [],
  } satisfies T.TrustProofsSnapshotDto,
  list_arc_bridges: { cctpBurns: [], gatewayTransfers: [] } satisfies T.ArcBridges,
  list_near_traces: { shareTraces: false, tracesDir: "", exported: [] } satisfies T.NearTracesSnapshotDto,
  list_surplus_providers: { zdrRoutingAvailable: true, minPrivacyAvailable: true, providers: [] } satisfies T.SurplusProviderCatalog,
  surplus_permit2_status: { address: "0x0000000000000000000000000000000000000000", usdcBalanceMicroUsd: 0, ethBalanceWei: "0", allowanceMicroUsd: 0, approved: false } satisfies T.SurplusPermit2Status,
  test_door_connection: { ok: true, statusCode: 200, latencyMs: 1, summary: "Local Door reachable (preview)" } satisfies T.DoorConnectionCheck,
  verify_near_tee: { ok: false, model: "deepseek-ai/DeepSeek-V3.1", modelServers: 0, gpus: 0, modelKeyFingerprint: null, gatewayTlsSha256: null, tlsProtocol: null, tlsKeyExchange: null, hybridPqc: false, summary: "Desktop runtime required to run NEAR TEE attestation." } satisfies T.NearAttestationResultDto,
  test_venice_connection: { ok: false, modelCount: 0, sampleModels: [], viaTor: true, latencyMs: 0, summary: "Desktop runtime required to test Venice API key." } satisfies T.VeniceConnectionCheckDto,
  probe_surplus_route: { ok: false, model: "openai/gpt-4o-mini", latencyMs: 0, receipt: null, summary: "Desktop runtime required to probe Surplus route." } satisfies T.SurplusRouteProbeResult,
  run_secret_firewall_demo: { secretBlocked: true, bytesSent: 0, detectedSecretKinds: ["Stripe API Key"], samplePiiInput: "Email alice@example.com about ProjectOrion", maskedPiiOutput: "Email [EMAIL_1] about [TERM_1]", restoredPiiOutput: "Email alice@example.com about ProjectOrion", piiRoundtripExact: true, shieldedEntityCount: 2, summary: "Secret blocked (0 bytes sent) and 2 entities round-tripped." } satisfies T.SecretFirewallDemoResult,
  generate_diagnostic_report: { generatedAt: new Date().toISOString(), hasCrash: false, text: "Regents Cloak v0.9.4 preview diagnostic report (0 secrets)." } satisfies T.DiagnosticReportDto,
  read_license_notices: "See Credits dialog in the desktop app.", scrub_clipboard_secrets: { scrubbedCount: 1 },
  submit_cloak_feedback: { ok: true, id: "fb_preview000000000", riskLevel: "clean", attachmentCount: 0, secretsRedacted: false, message: "Preview mode feedback received." },
  scrub_feedback_secrets: { scrubbed: "", count: 0 },
  list_mesh_peers: [],
  get_local_models_enhanced: {
    catalog: { gpuBackend: "cpu", modelsDir: "", llamaServerAvailable: false, llamaServerPath: null, memoryGb: 16, models: [], activeDownloads: [] },
    recommendedModelIds: [], pinnedModelIds: [], userOverrides: { path: null, overrides: [], diagnostics: [] },
    kvCache: { directory: "", mode: "ephemeral", entryCount: 0, usedBytes: 0, maxBytes: 2_147_483_648 },
    memoryGovernor: { activeHeavy: null, activeHeavyModelId: null, activeHeavyBytes: 0, residentHeavySlots: [], memoryBudgetBytes: 12_000_000_000, activeAuxiliaries: [], activeAuxiliaryBytes: 0, totalEstimatedBytes: 0, heavyIdleTimeoutSecs: 900, pressureEvictions: 0 },
  } satisfies T.LocalModelsEnhancedDto,
  get_kv_cache_status: { directory: "", mode: "ephemeral", entryCount: 0, usedBytes: 0, maxBytes: 2_147_483_648 } satisfies T.EncryptedKvCacheStatusDto,
  shred_kv_cache: { shreddedCount: 0, status: { directory: "", mode: "ephemeral", entryCount: 0, usedBytes: 0, maxBytes: 2_147_483_648 } } satisfies T.ShredKvCacheOutcomeDto,
  set_kv_cache_persistent: { directory: "", mode: "sealed", entryCount: 0, usedBytes: 0, maxBytes: 2_147_483_648 } satisfies T.EncryptedKvCacheStatusDto,
  check_local_model_updates: [], toggle_pin_local_model: [],
  get_user_model_overrides: { path: null, overrides: [], diagnostics: [] } satisfies T.UserModelOverridesReportDto,
  open_user_model_overrides: { path: null, overrides: [], diagnostics: [] } satisfies T.UserModelOverridesReportDto,
  get_network_telemetry: {
    uploadBps: 0, downloadBps: 0, torUploadBps: 0, torDownloadBps: 0, directUploadBps: 0, directDownloadBps: 0,
    totalUploadBytes: 0, totalDownloadBytes: 0, torTotalUploadBytes: 0, torTotalDownloadBytes: 0,
    directTotalUploadBytes: 0, directTotalDownloadBytes: 0, txHistory: Array(16).fill(0), rxHistory: Array(16).fill(0),
    torState: "off", cloudTorRunning: false, walletTorRunning: false, policyProfile: "privateCloud", verdict: "quiet", anomalyMessage: null,
    processes: [], externalSockets: [], watcherActive: true, backend: "Browser preview",
  } satisfies T.NetworkTelemetrySnapshotDto,
};

export function previewRpc<TRes>(cmd: string, args?: Record<string, unknown>): TRes {
  if (cmd === "set_security_profile" && args?.profile) {
    const profile = args.profile as T.SecurityProfile;
    state = { ...state, securityProfile: profile, firewallSnapshot: { ...state.firewallSnapshot, securityProfile: profile } };
    return structuredClone(state) as TRes;
  }
  if (cmd === "apply_firewall_preset" && args?.preset) { state = { ...state, firewallLevel: args.preset as T.FirewallPreset }; return structuredClone(state) as TRes; }
  if (cmd === "update_firewall_rule" && args?.patch) { state = { ...state, firewallSnapshot: { ...state.firewallSnapshot, ...(args.patch as Partial<T.FirewallSettingsSnapshot>) } }; return structuredClone(state) as TRes; }
  if (cmd === "update_spend_policy" && args?.patch) { state = { ...state, spendPolicy: { ...state.spendPolicy, ...(args.patch as Partial<T.SpendPolicyDto>) } }; return structuredClone(state) as TRes; }
  if (cmd === "update_settings" && args?.patch) {
    const { acceptWalletTerms, clearVeniceUncertainTopUp, clearSurplusUncertainPayment, smartPrivatePreset: _, ...rest } = args.patch as T.AppSettingsPatch;
    state = {
      ...state, ...(Object.fromEntries(Object.entries(rest).filter(([, v]) => v !== undefined)) as Partial<T.AppStateSnapshot>),
      ...(acceptWalletTerms && { walletTermsAccepted: true, walletTermsAcceptedAt: new Date().toISOString() }),
      ...(clearVeniceUncertainTopUp && { veniceUncertainTopUp: null }), ...(clearSurplusUncertainPayment && { surplusUncertainPayment: null }),
    };
    return structuredClone(state) as TRes;
  }
  if (cmd === "set_default_route") {
    state = { ...state, defaultRoute: (args?.route as T.DoorRoute) ?? state.defaultRoute, smartAutoFailover: typeof args?.smartAutoFailover === "boolean" ? args.smartAutoFailover : state.smartAutoFailover };
    return structuredClone(state) as TRes;
  }
  if (STATE_MUTATION_CMDS.has(cmd)) return structuredClone(state) as TRes;
  if (cmd === "restore_defaults") { state = structuredClone(BASE_STATE); return structuredClone(state) as TRes; }
  if (cmd === "get_ai_profile") return structuredClone(aiProfile) as TRes;
  if (cmd === "toggle_ai_profile_category" && args?.category) {
    const cat = args.category as T.AiProfileCategory;
    aiProfile = { ...aiProfile, enabledCategories: args.enabled ? Array.from(new Set([...aiProfile.enabledCategories, cat])) : aiProfile.enabledCategories.filter((c) => c !== cat) };
    return structuredClone(aiProfile) as TRes;
  }
  if (cmd === "add_ai_profile_entry") {
    const now = new Date().toISOString(), entry: T.AiProfileEntry = { id: `preview-${Date.now()}`, category: (args?.category as T.AiProfileCategory) ?? "about_me", text: String(args?.text ?? ""), status: "approved", source: "manual", createdAt: now, updatedAt: now };
    aiProfile = { ...aiProfile, entries: [entry, ...aiProfile.entries] };
    return structuredClone(entry) as TRes;
  }
  if (cmd === "scrub_preview") {
    const raw = String(args?.text ?? ""), hasSecret = /sk-[A-Za-z0-9_-]{8,}/.test(raw);
    return { scrubbed: raw.replace(/sk-[A-Za-z0-9_-]{8,}/g, "[REDACTED_SECRET]"), secretCount: hasSecret ? 1 : 0, secretKinds: hasSecret ? ["OpenAI API Key"] : [], entityCount: 0 } satisfies T.ScrubPreviewResult as TRes;
  }
  if (cmd === "send_chat_turn") {
    const req = args?.request as T.ChatTurnRequest | undefined;
    return { id: req?.turnId ?? "preview-turn", route: req?.route ?? "local", model: req?.model ?? "cloak-local", reply: "Preview mode: start the Regents Cloak desktop app to run live local or cloud inference.", blocked: false, blockReason: null, failure: null, stopped: false, secretsDetected: 0, secretKinds: [], entitiesMasked: 0, costMicroUsd: 0, tokens: null, restoredCount: 0, nearSignature: null, sentRequest: null, guarantees: ["Preview only"], timestamp: new Date().toISOString() } satisfies T.ChatTurnResponse as TRes;
  }
  if (cmd === "taskmarket_action") {
    const action = String(args?.action ?? ""), p = (args?.params ?? {}) as Record<string, unknown>, now = new Date().toISOString();
    tmSnap.config.securityProfile = state.securityProfile;
    tmSnap.networkGate = { allowed: state.securityProfile === "privateCloud" && !tmSnap.config.requireTor, securityProfile: state.securityProfile, requireTor: tmSnap.config.requireTor, torSocksPort: null, computePolicy: tmSnap.config.computePolicy, reason: state.securityProfile !== "privateCloud" ? "Cloud allowed required" : tmSnap.config.requireTor ? "Tor SOCKS5 unavailable (preview)" : null };
    if (action === "update_config") {
      Object.assign(tmSnap.config, Object.fromEntries(Object.entries(p).filter(([k, v]) => v !== undefined && k !== "securityProfile" && k !== "torSocksPort" && k !== "walletAddress")));
      if ("walletAddress" in p) tmSnap.config.wallet.walletAddress = (p.walletAddress as string | null) ?? null;
    } else if (action === "update_grant") {
      Object.assign(tmSnap.config.grant, Object.fromEntries(Object.entries(p).filter(([, v]) => v !== undefined)));
    } else if (action === "pin_withdrawal") {
      const pin: T.TaskmarketWithdrawalPin = { chainId: Number(p.chainId), pinnedAddress: String(p.address ?? ""), pinnedAt: now };
      tmSnap.config.withdrawalPins[String(pin.chainId)] = pin;
      return structuredClone(pin) as TRes;
    } else if (action === "verify_withdrawal") {
      const pin = tmSnap.config.withdrawalPins[String(p.chainId)];
      const ok = Boolean(pin && (!p.serverReported || pin.pinnedAddress.toLowerCase() === String(p.serverReported).toLowerCase()));
      return (ok ? { verified: true, pinnedAddress: pin.pinnedAddress } : { verified: false, reason: "Withdrawal pin missing or mismatched" }) as TRes;
    } else if (action === "create_wallet" || action === "import_wallet") {
      const addr = "0x71C7656EC7ab88b098defB751B7401B5f6d8976F";
      tmSnap.config.wallet.walletAddress = addr;
      tmSnap.walletStatus = { configured: true, walletAddress: addr, keyStoredInVault: true, dedicatedTaskmarketWallet: true, secretBacking: "Preview Vault" };
      return structuredClone(tmSnap.walletStatus) as TRes;
    } else if (action === "list_submissions") {
      const tid = String(p.taskId ?? "task-1");
      return { taskId: tid, count: 1, submissions: [{ submissionId: "sub-preview-1", workerAddress: "0x90F8bf6A479f320ead074411a4B0e7944Ea8c9C1", status: "submitted", submittedAt: now, artifactCount: 1, artifacts: [] }] } satisfies T.TaskmarketSubmissionListDto as TRes;
    } else if (action === "get_submission_manifest") {
      return { taskId: String(p.taskId ?? "task-1"), submissionId: String(p.submissionId ?? "sub-preview-1"), artifacts: [{ key: "deliverables/result.csv", fileName: "result.csv", mimeType: "text/csv", sizeBytes: 1024, role: "deliverable", sha256: "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855", hasSha256: true }], allArtifactsHaveSha256: true } satisfies T.TaskmarketSubmissionManifestDto as TRes;
    } else if (action === "browse_tasks") return { raw: { tasks: [] }, tasks: [] } as TRes;
    else if (action === "wallet_balance") return { chainId: tmSnap.config.chainId, walletAddress: String(p.walletAddress ?? tmSnap.config.wallet.walletAddress ?? "0x0"), nativeSymbol: "ETH", nativeWei: "0", stableSymbol: "USDC", stableMicroUsd: 0, rpcError: "Preview mode" } as TRes;
    else if (action === "create_isolated_workspace") {
      const tid = String((p.task as { id?: string } | undefined)?.id ?? p.taskId ?? "task");
      return { taskId: tid, workspacePath: `preview/workspaces/${tid}`, briefPath: `preview/workspaces/${tid}/TASK_BRIEF.md`, checksPath: `preview/workspaces/${tid}/CHECKS.json`, promptSeed: `Work strictly inside preview/workspaces/${tid}. Read TASK_BRIEF.md (untrusted brief) and satisfy CHECKS.json.` } as TRes;
    } else if (action === "recommend_model") return { category: "docs-writing", modelId: "inkling-mini-ora-2.6bpw", adapterId: null, rationale: "Balanced local writing & synthesis", estimatedComputeCostUsd: 0, estimatedLatencySecs: 25, fitsHardware: true, installed: false, missingCapability: null } as TRes;
    else if (action === "record_outcome") { tmSnap.playbookCount += 1; return { entry: p, leaderboard: tmSnap.modelLeaderboard, playbookCount: tmSnap.playbookCount } as TRes; }
    else if (action === "match_playbook") return { matches: [], leaderboard: tmSnap.modelLeaderboard } as TRes;
    else if (action === "export_lora_jsonl") return { outputPath: "preview/lora-training.jsonl", exportedCount: tmSnap.playbookCount } as TRes;
    else if (action === "prepare_op") {
      const kind = (p.kind as T.TaskmarketOpKind) ?? "createTask", escrow = Number(p.escrowMicroUsd ?? 0), fee = Number(p.feeCeilingMicroUsd ?? 0);
      const op: T.TaskmarketOperationDto = { opId: `preview-op-${Date.now()}`, kind, phase: "prepared", chainId: tmSnap.config.chainId, taskId: (p.taskId as string) ?? null, workerAddress: (p.workerAddress as string) ?? null, submissionId: (p.submissionId as string) ?? null, artifactId: (p.artifactId as string) ?? null, approvedArtifactSha256: null, idempotencyKey: `idem-${Date.now()}`, requestPath: "/tasks", approvalSummary: `${kind} (${p.taskId ?? "new"})`, exactEffect: kind === "acceptSubmission" ? "Pay this worker for this task" : `Execute ${kind}`, approvedByHuman: false, biometricVerified: false, approvedAt: null, approvedMaxMicroUsd: escrow + fee, escrowMicroUsd: escrow, feeCeilingMicroUsd: fee, paymentTxHash: null, paymentOutcome: "notStarted", taskActionOutcome: "notStarted", indexingOutcome: "notStarted", refundOutcome: "notApplicable", userMessage: null, lastError: null, createdAt: now, updatedAt: now };
      tmSnap.operations = [op, ...tmSnap.operations];
      return structuredClone(op) as TRes;
    } else if (action === "approve_op") {
      const op = tmSnap.operations.find((o) => o.opId === p.opId);
      if (op) { op.approvedByHuman = true; op.biometricVerified = Boolean(p.biometricVerified); op.approvedAt = now; op.phase = "approved"; op.updatedAt = now; }
      return structuredClone(op ?? null) as TRes;
    } else if (action === "execute_op" || action === "retry_op") {
      const op = tmSnap.operations.find((o) => o.opId === p.opId);
      if (op) { op.phase = "completed"; op.paymentOutcome = "confirmed"; op.taskActionOutcome = "confirmed"; op.indexingOutcome = "confirmed"; op.updatedAt = now; }
      return structuredClone(op ?? null) as TRes;
    } else if (action === "poll_events") return { added: [], snapshot: structuredClone(tmSnap) } as TRes;
    return structuredClone(tmSnap) as TRes;
  }
  if (ARRAY_CMDS.has(cmd)) return [] as unknown as TRes;
  if (NULL_CMDS.has(cmd)) return null as unknown as TRes;
  return cmd in STATIC_RESPONSES ? (structuredClone(STATIC_RESPONSES[cmd]) as TRes) : (undefined as unknown as TRes);
}
