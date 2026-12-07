// Dev-only browser preview fixtures (`pnpm dev` outside Tauri); dynamically imported behind `import.meta.env.DEV`.
import type { AppStateSnapshot } from "../types/cloak";

const BASE_STATE = {
  version: "0.7.3", platform: "windows", securityProfile: "privateCloud", firewallLevel: "standard",
  firewallSnapshot: {
    blockSecrets: true, tripwireHud: true, clipboardSecretGuard: false, maskEntities: true,
    neuralPiiEnabled: false, neuralPiiFailurePolicyIsBlock: true, rewriteMode: "review", privateTerms: [],
    spendGuardEnabled: true, dailyCapMicroUSD: 10_000_000, monthlyCapMicroUSD: 100_000_000, perCallCapMicroUSD: 500_000,
    nearTor: true, nearRequireSignature: true, tokenTor: true, boundlessAttribution: false, coverTraffic: true,
    allowedNetworks: ["base", "tempo", "ethereum", "arc"],
  },
  doorPort: 8742, doorPaused: false, doorState: { state: "open", port: 8742 }, defaultRoute: "local",
  defaultModel: "cloak-local", smartAutoFailover: false, doorModel: null, veniceAllTiers: false, venicePays: "key",
  proofFreshness: "tenMinutes", responseEffort: "medium", unfilteredLocal: false, freeMemory: "twoMinutes",
  localVoiceAutoSpeak: false, localUseDownloadedVoice: false, quickBarShortcut: "Alt+Space", quickBarRefusal: null,
  checkUpdatesAutomatically: true, updateFound: null, welcomed: true, completedCodingAgentQuickstart: false,
  spendTodayMicroUSD: 0, spendMonthMicroUSD: 0, spendReceipts: [], ledgerCorruption: null, connectedAppsCount: 0,
  activeLocalServerUrl: null, activeLocalModel: null, chatModels: {}, projects: [], activeProjectId: null,
  localContext: { useMemory: true, useAiProfile: false, syncHermes: false, shareMachineInfo: false },
  walletTermsAcceptedAt: null, autoWithdrawBeforeExpiry: false, veniceUncertainTopUp: null,
  surplusPrivacyLevel: "zero_retention", surplusRequireZdr: true, surplusTrustedOnly: true, surplusRouteObjective: "price",
  surplusMinDiscountPct: null, surplusProviderPin: null, surplusMaxTurnMicroUSD: 250_000,
  surplusPreferPermit2Upto: false, surplusUncertainPayment: null,
} as unknown as AppStateSnapshot;

let state: AppStateSnapshot = structuredClone(BASE_STATE);

const ARRAY_CMDS = new Set([
  "detect_coding_tools", "list_connected_apps", "get_pinned_apps", "list_recent_activity", "discover_local_servers",
  "list_rag_folders", "search_rag", "list_vault_wallets", "list_bridge_transfers", "started_commands", "get_cover_log",
  "clear_cover_log", "get_offline_data", "read_session_log", "list_voice_notes", "ran_agent_chats",
  "smart_private_suggestions", "list_private_inbox", "list_knowledge_snapshots", "list_unified_activity",
  "list_permission_grants", "list_permission_audit",
]);
const NULL_CMDS = new Set([
  "check_latest_crash", "reveal_wallet_private_key", "export_chat_receipt", "export_trust_receipt_bundle",
  "verify_trust_receipt_file", "export_cloud_spend_report", "get_tray_credit_glance", "get_active_permission_prompt",
]);
const STATIC_RESPONSES: Record<string, unknown> = {
  read_chats: { saving: true, chats: [] },
  get_launch_at_login: false, set_launch_at_login: false,
  shielded_wallet_dev_status: { available: false, enabled: false, reason: "Desktop app required" },
  get_phase3_runtime_status: { torRunning: false, torSocksAddr: null, zkapiReady: false, vmState: "stopped", managedLlamaRunning: false },
  list_gguf_catalog: { gpuBackend: "cpu", systemMemoryGib: 16, models: [] },
  get_provider_credentials_status: { hasNearKey: false, hasVeniceKey: false, hasSurplusKey: false, nearSidecarAvailable: false, nearSidecarPath: null, senderSidecarAvailable: false, torSocksAvailable: false, torSocksAddr: null, activeLocalServerUrl: null },
  get_rag_index_size: { files: 0, chunks: 0, bytes: 0 }, clear_rag_index: { files: 0, chunks: 0, bytes: 0 },
  read_local_memory: { userMd: "", memoryMd: "" }, get_ai_profile: { entries: [], enabledCategories: [] },
  read_license_notices: "See Credits dialog in the desktop app.",
};

export function previewRpc<T>(cmd: string, args?: Record<string, unknown>): T {
  if (cmd === "get_app_state") return structuredClone(state) as T;
  if (cmd === "set_security_profile" && args?.profile) { state = { ...state, securityProfile: args.profile as AppStateSnapshot["securityProfile"] }; return structuredClone(state) as T; }
  if (cmd === "set_free_memory" && args?.freeMemory) { state = { ...state, freeMemory: args.freeMemory as AppStateSnapshot["freeMemory"] }; return structuredClone(state) as T; }
  if (cmd === "set_door_paused" && typeof args?.paused === "boolean") { state = { ...state, doorPaused: args.paused }; return structuredClone(state) as T; }
  if (cmd === "restore_defaults") { state = structuredClone(BASE_STATE); return structuredClone(state) as T; }
  if (ARRAY_CMDS.has(cmd)) return [] as unknown as T;
  if (NULL_CMDS.has(cmd)) return null as unknown as T;
  if (cmd in STATIC_RESPONSES) return structuredClone(STATIC_RESPONSES[cmd]) as T;
  return undefined as unknown as T;
}
