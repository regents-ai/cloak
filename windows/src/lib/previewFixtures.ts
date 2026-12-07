/**
 * Dev-only browser preview fixtures (`pnpm dev` outside Tauri).
 * Dynamically imported behind `import.meta.env.DEV` so production desktop builds ship zero bytes of mock state.
 */

import type { AppStateSnapshot } from "../types/cloak";

const BASE_STATE: AppStateSnapshot = {
  version: "0.7.3",
  platform: "windows",
  securityProfile: "privateCloud",
  firewallLevel: "standard",
  firewallSnapshot: {
    blockSecrets: true,
    tripwireHud: true,
    clipboardSecretGuard: false,
    maskEntities: true,
    neuralPiiEnabled: false,
    neuralPiiFailurePolicyIsBlock: true,
    rewriteMode: "review",
    privateTerms: [],
    spendGuardEnabled: true,
    dailyCapMicroUSD: 10_000_000,
    monthlyCapMicroUSD: 100_000_000,
    perCallCapMicroUSD: 500_000,
    nearTor: true,
    nearRequireSignature: true,
    tokenTor: true,
    boundlessAttribution: false,
    coverTraffic: true,
    allowedNetworks: ["base", "tempo", "ethereum", "arc"],
  },
  doorPort: 8742,
  doorPaused: false,
  doorState: { state: "open", port: 8742 },
  defaultRoute: "local",
  defaultModel: "cloak-local",
  smartAutoFailover: false,
  doorModel: null,
  veniceAllTiers: false,
  venicePays: "key",
  proofFreshness: "tenMinutes",
  responseEffort: "medium",
  unfilteredLocal: false,
  freeMemory: "twoMinutes",
  localVoiceAutoSpeak: false,
  localUseDownloadedVoice: false,
  quickBarShortcut: "Alt+Space",
  quickBarRefusal: null,
  checkUpdatesAutomatically: true,
  updateFound: null,
  welcomed: true,
  completedCodingAgentQuickstart: false,
  spendTodayMicroUSD: 0,
  spendMonthMicroUSD: 0,
  spendReceipts: [],
  ledgerCorruption: null,
  connectedAppsCount: 0,
  activeLocalServerUrl: null,
  activeLocalModel: null,
  chatModels: {},
  projects: [],
  activeProjectId: null,
  localContext: {
    useMemory: true,
    useAiProfile: false,
    syncHermes: false,
    shareMachineInfo: false,
  },
  walletTermsAcceptedAt: null,
  autoWithdrawBeforeExpiry: false,
  veniceUncertainTopUp: null,
  surplusPrivacyLevel: "zero_retention",
  surplusRequireZdr: true,
  surplusTrustedOnly: true,
  surplusRouteObjective: "price",
  surplusMinDiscountPct: null,
  surplusProviderPin: null,
  surplusMaxTurnMicroUSD: 250_000,
  surplusPreferPermit2Upto: false,
  surplusUncertainPayment: null,
} as unknown as AppStateSnapshot;

let state: AppStateSnapshot = structuredClone(BASE_STATE);

const ARRAY_COMMANDS = new Set([
  "detect_coding_tools",
  "list_connected_apps",
  "get_pinned_apps",
  "list_recent_activity",
  "discover_local_servers",
  "list_rag_folders",
  "search_rag",
  "list_vault_wallets",
  "list_bridge_transfers",
  "started_commands",
  "get_cover_log",
  "clear_cover_log",
  "get_offline_data",
  "read_session_log",
  "list_voice_notes",
  "ran_agent_chats",
  "smart_private_suggestions",
  "list_private_inbox",
  "list_knowledge_snapshots",
  "list_unified_activity",
  "list_permission_grants",
  "list_permission_audit",
]);

const NULL_COMMANDS = new Set([
  "check_latest_crash",
  "reveal_wallet_private_key",
  "export_chat_receipt",
  "export_trust_receipt_bundle",
  "verify_trust_receipt_file",
  "export_cloud_spend_report",
  "get_tray_credit_glance",
  "get_active_permission_prompt",
]);

export function previewRpc<T>(cmd: string, args?: Record<string, unknown>): T {
  if (cmd === "get_app_state") return structuredClone(state) as T;
  if (cmd === "set_security_profile" && args?.profile) {
    state = { ...state, securityProfile: args.profile as AppStateSnapshot["securityProfile"] };
    return structuredClone(state) as T;
  }
  if (cmd === "set_free_memory" && args?.freeMemory) {
    state = { ...state, freeMemory: args.freeMemory as AppStateSnapshot["freeMemory"] };
    return structuredClone(state) as T;
  }
  if (cmd === "set_door_paused" && typeof args?.paused === "boolean") {
    state = { ...state, doorPaused: args.paused };
    return structuredClone(state) as T;
  }
  if (cmd === "restore_defaults") {
    state = structuredClone(BASE_STATE);
    return structuredClone(state) as T;
  }
  if (ARRAY_COMMANDS.has(cmd)) return [] as unknown as T;
  if (NULL_COMMANDS.has(cmd)) return null as unknown as T;
  if (cmd === "read_chats") return { saving: true, chats: [] } as unknown as T;
  if (cmd === "get_launch_at_login" || cmd === "set_launch_at_login") return false as unknown as T;
  if (cmd === "shielded_wallet_dev_status") {
    return { available: false, enabled: false, reason: "Desktop app required" } as unknown as T;
  }
  if (cmd === "get_phase3_runtime_status") {
    return {
      torRunning: false,
      torSocksAddr: null,
      zkapiReady: false,
      vmState: "stopped",
      managedLlamaRunning: false,
    } as unknown as T;
  }
  if (cmd === "list_gguf_catalog") {
    return { gpuBackend: "cpu", systemMemoryGib: 16, models: [] } as unknown as T;
  }
  if (cmd === "get_provider_credentials_status") {
    return {
      hasNearKey: false,
      hasVeniceKey: false,
      hasSurplusKey: false,
      nearSidecarAvailable: false,
      nearSidecarPath: null,
      senderSidecarAvailable: false,
      torSocksAvailable: false,
      torSocksAddr: null,
      activeLocalServerUrl: null,
    } as unknown as T;
  }
  if (cmd === "get_rag_index_size" || cmd === "clear_rag_index") {
    return { files: 0, chunks: 0, bytes: 0 } as unknown as T;
  }
  if (cmd === "read_local_memory") return { userMd: "", memoryMd: "" } as unknown as T;
  if (cmd === "get_ai_profile") return { entries: [], enabledCategories: [] } as unknown as T;
  if (cmd === "read_license_notices") return "See Credits dialog in the desktop app." as unknown as T;
  return undefined as unknown as T;
}
