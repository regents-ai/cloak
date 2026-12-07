import { Channel, invoke } from "@tauri-apps/api/core";
import type { UnlistenFn } from "@tauri-apps/api/event";
import { open, save } from "@tauri-apps/plugin-dialog";
import type * as T from "../types/cloak";
import type { ChatLink, ChatMessage, SavedChats } from "./chatHistory";
import type { CloudRoute } from "./models";
import { parityIpc, pickLocalFile, triggerTextDownload } from "./parityIpc";
import { isTauriRuntime, onEvent, onSignal, rpc } from "./rpc";

export { isTauriRuntime, pickLocalFile, triggerTextDownload };
export type TrayScreen = "chat" | "apps" | "activity" | "library" | "voice" | "cloud" | "general" | "trust-proofs" | "tour" | "updates";
export const plural = (count: number, one: string, many: string) => `${count} ${count === 1 ? one : many}`;

const firstPicked = (v: string | string[] | null) => (typeof v === "string" ? v : Array.isArray(v) ? (v[0] ?? null) : null);

export async function pickFolderDialog(): Promise<string | null> {
  return isTauriRuntime() ? firstPicked(await open({ directory: true, multiple: false, title: "Select local folder or Obsidian vault" })) : null;
}
export async function saveVaultDialog(): Promise<string | null> {
  if (!isTauriRuntime()) return null;
  const s = await save({ title: "Export Backup", defaultPath: "regents-cloak-backup.cloakvault", filters: [{ name: "Cloak Backup", extensions: ["cloakvault"] }] });
  return typeof s === "string" && s.length > 0 ? s : null;
}
export async function openVaultDialog(): Promise<string | null> {
  return isTauriRuntime() ? firstPicked(await open({ directory: false, multiple: false, title: "Import Backup", filters: [{ name: "Cloak Backup", extensions: ["cloakvault"] }] })) : null;
}

export const RECORDING_EXTENSIONS = ["m4a", "mp3", "wav", "flac", "aac", "ogg", "opus", "mp4", "mov", "m4v"];
export const isRecording = (path: string) => RECORDING_EXTENSIONS.includes(path.split(".").pop()?.toLowerCase() ?? "");

export async function pickAttachmentFiles(): Promise<string[]> {
  if (!isTauriRuntime()) return [];
  const s = await open({
    directory: false, multiple: true, title: "Attach files or photos",
    filters: [
      { name: "Supported files & photos", extensions: ["txt", "md", "markdown", "json", "yaml", "yml", "toml", "csv", "log", "xml", "rs", "ts", "tsx", "js", "jsx", "py", "swift", "go", "java", "c", "cpp", "h", "pdf", "docx", "odt", "rtf", "png", "jpg", "jpeg", "webp", "gif", "bmp", ...RECORDING_EXTENSIONS] },
      { name: "All files", extensions: ["*"] },
    ],
  });
  return typeof s === "string" ? [s] : (s ?? []);
}

export const cloakIpc = {
  getAppState: (): Promise<T.AppStateSnapshot> => rpc("get_app_state"),
  setSecurityProfile: (profile: T.SecurityProfile): Promise<T.AppStateSnapshot> => rpc("set_security_profile", { profile }),
  applyFirewallPreset: (preset: T.FirewallPreset): Promise<T.AppStateSnapshot> => rpc("apply_firewall_preset", { preset }),
  updateFirewallRule: (patch: T.FirewallRulePatch): Promise<T.AppStateSnapshot> => rpc("update_firewall_rule", { patch }),
  getNeuralPiiStatus: (): Promise<T.NeuralPiiStatusSnapshot> => rpc("get_neural_pii_status"),
  downloadNeuralPiiModel: (): Promise<T.NeuralPiiStatusSnapshot> => rpc("download_neural_pii_model"),
  removeNeuralPiiModel: (): Promise<T.NeuralPiiStatusSnapshot> => rpc("remove_neural_pii_model"),
  updateSpendPolicy: (patch: T.SpendPolicyPatch): Promise<T.AppStateSnapshot> => rpc("update_spend_policy", { patch }),
  setDoorPaused: (paused: boolean): Promise<T.AppStateSnapshot> => rpc("set_door_paused", { paused }),
  setLocalVoiceAutoSpeak: (enabled: boolean): Promise<T.AppStateSnapshot> => rpc("set_local_voice_auto_speak", { enabled }),
  setLocalUseDownloadedVoice: (enabled: boolean): Promise<T.AppStateSnapshot> => rpc("set_local_use_downloaded_voice", { enabled }),
  getOfflineVoiceStatus: (): Promise<T.OfflineVoiceStatusDto> => rpc("get_offline_voice_status"),
  downloadOfflineVoice: (): Promise<T.OfflineVoiceStatusDto> => rpc("download_offline_voice"),
  pauseOfflineVoiceDownload: (): Promise<T.OfflineVoiceStatusDto> => rpc("pause_offline_voice_download"),
  cancelOfflineVoiceDownload: (): Promise<T.OfflineVoiceStatusDto> => rpc("cancel_offline_voice_download"),
  removeOfflineVoice: (): Promise<T.OfflineVoiceStatusDto> => rpc("remove_offline_voice"),
  onVoiceDownloadProgress: (cb: (s: T.OfflineVoiceStatusDto) => void): Promise<UnlistenFn> => onEvent("cloak://voice-download-progress", cb),
  setResponseEffort: (effort: T.ResponseEffort): Promise<T.AppStateSnapshot> => rpc("set_response_effort", { effort }),
  setQuickBarShortcut: (shortcut: string | null): Promise<T.AppStateSnapshot> => rpc("set_quick_bar_shortcut", { shortcut }),
  setCheckUpdatesAutomatically: (on: boolean): Promise<T.AppStateSnapshot> => rpc("set_check_updates_automatically", { on }),
  setUnfilteredLocal: (on: boolean): Promise<T.AppStateSnapshot> => rpc("set_unfiltered_local", { on }),
  setFreeMemory: (freeMemory: T.FreeMemory): Promise<T.AppStateSnapshot> => rpc("set_free_memory", { freeMemory }),
  setDoorPort: (port: number): Promise<T.AppStateSnapshot> => rpc("set_door_port", { port }),
  openDoorAgain: (): Promise<void> => rpc("open_door_again"),
  clearSpendReceipts: (): Promise<T.AppStateSnapshot> => rpc("clear_spend_receipts"),
  revealLedgerBackup: (): Promise<void> => rpc("reveal_ledger_backup"),
  resetSpendLedger: (): Promise<T.AppStateSnapshot> => rpc("reset_spend_ledger"),
  setDoorModel: (model: string): Promise<T.AppStateSnapshot> => rpc("set_door_model", { model }),
  setVeniceAllTiers: (on: boolean): Promise<T.AppStateSnapshot> => rpc("set_venice_all_tiers", { on }),
  setVenicePays: (pays: T.VenicePays): Promise<T.AppStateSnapshot> => rpc("set_venice_pays", { pays }),
  setProofFreshness: (freshness: T.ProofFreshness): Promise<T.AppStateSnapshot> => rpc("set_proof_freshness", { freshness }),
  restoreDefaults: (): Promise<T.AppStateSnapshot> => rpc("restore_defaults"),
  markWelcomed: (): Promise<T.AppStateSnapshot> => rpc("mark_welcomed"),
  markCodingAgentQuickstartCompleted: (): Promise<T.AppStateSnapshot> => rpc("mark_coding_agent_quickstart_completed"),
  synthesizeSpeech: (text: string): Promise<ArrayBuffer> => rpc("synthesize_speech", { text }),
  setDefaultRoute: (route: T.DoorRoute, smartAutoFailover?: boolean): Promise<T.AppStateSnapshot> => rpc("set_default_route", { route, smartAutoFailover }),
  setChatModel: (route: CloudRoute, model: string): Promise<T.AppStateSnapshot> => rpc("set_chat_model", { route, model }),
  smartPrivateSuggestions: (): Promise<T.SmartPrivateSuggestionDto[]> => rpc("smart_private_suggestions"),
  setSmartPrivatePreset: (preset: T.SmartPrivatePreset): Promise<void> => rpc("set_smart_private_preset", { preset }),
  detectCodingTools: (): Promise<T.DetectedCodingTool[]> => rpc("detect_coding_tools"),
  wireCodingTool: (toolId: string): Promise<T.WireOutcome> => rpc("wire_coding_tool", { toolId }),
  unwireCodingTool: (toolId: string): Promise<boolean> => rpc("unwire_coding_tool", { toolId }),
  testDoorConnection: (): Promise<T.DoorConnectionCheck> => rpc("test_door_connection"),
  listConnectedApps: (): Promise<T.ConnectedAppDto[]> => rpc("list_connected_apps"),
  createConnectedApp: (name: string): Promise<T.CreatedAppResponse> => rpc("create_connected_app", { name }),
  removeConnectedApp: (appId: string): Promise<boolean> => rpc("remove_connected_app", { appId }),
  setAppPinned: (appId: string, pinned: boolean): Promise<void> => rpc("set_app_pinned", { appId, pinned }),
  setAppPaused: (appId: string, paused: boolean): Promise<void> => rpc("set_app_paused", { appId, paused }),
  getPinnedApps: (): Promise<T.PinnedAppDto[]> => rpc("get_pinned_apps"),
  setPinnedAppCloud: (appId: string, cloud: boolean, provider: T.DoorRoute | null): Promise<void> => rpc("set_pinned_app_cloud", { appId, cloud, provider }),
  setAppRules: (appId: string, rules: T.AppRulesDto): Promise<void> => rpc("set_app_rules", { appId, rules }),
  listRecentActivity: (): Promise<T.ActivityEntryDto[]> => rpc("list_recent_activity"),
  scrubPreview: (text: string, maskEntities: boolean): Promise<T.ScrubPreviewResult> => rpc("scrub_preview", { text, maskEntities }),
  readClipboardText: (): Promise<string | null> =>
    (isTauriRuntime() ? invoke<string>("plugin:clipboard-manager|read_text") : navigator.clipboard.readText()).catch(() => null),
  sendChatTurn: (request: T.ChatTurnRequest, onReply: (piece: string) => void): Promise<T.ChatTurnResponse> => {
    if (!isTauriRuntime()) return rpc("send_chat_turn", { request });
    const pieces = new Channel<string>(); pieces.onmessage = onReply;
    return rpc("send_chat_turn", { request, onReply: pieces });
  },
  reviewChatTurn: (request: T.ChatTurnRequest): Promise<T.ChatTurnReview> => rpc("review_chat_turn", { request }),
  readChatAttachment: (path: string): Promise<T.ChatAttachment> => rpc("read_chat_attachment", { path }),
  stopChatTurn: (turnId: string): Promise<void> => rpc("stop_chat_turn", { turnId }),
  startAgentTask: (request: T.AgentTaskRequest, onUpdate: (u: T.AgentTaskUpdate) => void): Promise<T.AgentTaskEnd> => {
    if (!isTauriRuntime()) return rpc("start_agent_task", { request });
    const updates = new Channel<T.AgentTaskUpdate>(); updates.onmessage = onUpdate;
    return rpc("start_agent_task", { request, onUpdate: updates });
  },
  stopAgentTask: (chatId: string): Promise<void> => rpc("stop_agent_task", { chatId }),
  ranAgentChats: (): Promise<string[]> => rpc("ran_agent_chats"),
  exportChatReceipt: (request: T.SentRequest, signature: T.NearSignature | null, restoredCount?: number | null): Promise<string | null> =>
    rpc("export_chat_receipt", { request, signature, restoredCount: restoredCount ?? null }),
  readChats: (): Promise<SavedChats> => rpc("read_chats"),
  createChat: (id: string, created: number, continuedFrom: ChatLink | null): Promise<boolean> => rpc("create_chat", { id, created, continuedFrom }),
  deleteChat: (id: string, turnIds?: string[]): Promise<void> => rpc("delete_chat", { id, turnIds: turnIds ?? null }),
  setChatSaving: (saving: boolean, turnIds?: string[]): Promise<void> => rpc("set_chat_saving", { saving, turnIds: turnIds ?? null }),
  prepareForUpdate: (): Promise<void> => rpc("prepare_for_update"),
  saveChatMessage: (chat: string, message: ChatMessage): Promise<void> => rpc("save_chat_message", { chat, message }),
  toggleQuickBar: (): Promise<void> => rpc("toggle_quick_bar"),
  toggleCommandWheel: (): Promise<void> => rpc("toggle_command_wheel"),
  openChatWithDraft: (text: string): Promise<void> => rpc("open_chat_with_draft", { text }),
  openMainWindow: (screen: TrayScreen): Promise<void> => rpc("open_main_window", { screen }),
  openNewChat: (route: T.DoorRoute): Promise<void> => rpc("open_new_chat", { route }),
  previewTripwireHud: (): Promise<void> => rpc("preview_tripwire_hud"),
  resolveTripwireDecision: (promptId: string, decision: T.TripwireDecision): Promise<void> => rpc("resolve_tripwire_decision", { promptId, decision }),
  discoverLocalServers: (): Promise<T.DiscoveredLocalServerDto[]> => rpc("discover_local_servers"),
  setLocalServer: (baseUrl: string | null, model?: string): Promise<T.AppStateSnapshot> => rpc("set_local_server", { baseUrl, model }),
  listRagFolders: (): Promise<T.RagFolderDto[]> => rpc("list_rag_folders"),
  addRagFolder: (path: string): Promise<T.RagFolderDto> => rpc("add_rag_folder", { path }),
  removeRagFolder: (folderId: string): Promise<boolean> => rpc("remove_rag_folder", { folderId }),
  reindexRagFolder: (folderId: string): Promise<T.RagFolderDto> => rpc("reindex_rag_folder", { folderId }),
  getRagIndexSize: (): Promise<T.RagIndexSize> => rpc("get_rag_index_size"),
  clearRagIndex: (): Promise<T.RagIndexSize> => rpc("clear_rag_index"),
  searchRag: (query: string, limit?: number): Promise<T.RagHitDto[]> => rpc("search_rag", { query, limit }),
  getProviderCredentialsStatus: (): Promise<T.ProviderCredentialsStatusDto> => rpc("get_provider_credentials_status"),
  setNearApiKey: (apiKey: string | null): Promise<T.ProviderCredentialsStatusDto> => rpc("set_near_api_key", { apiKey }),
  verifyNearTee: (model?: string): Promise<T.NearAttestationResultDto> => rpc("verify_near_tee", { model }),
  setVeniceApiKey: (apiKey: string | null): Promise<T.ProviderCredentialsStatusDto> => rpc("set_venice_api_key", { apiKey }),
  testVeniceConnection: (): Promise<T.VeniceConnectionCheckDto> => rpc("test_venice_connection"),
  listProviderModels: (route: CloudRoute): Promise<unknown> => rpc("list_provider_models", { route }),
  listVaultWallets: (): Promise<T.VaultWalletDto[]> => rpc("list_vault_wallets"),
  createLocalWallet: (kind: T.VaultWalletKind, label: string): Promise<T.VaultWalletDto> => rpc("create_local_wallet", { kind, label }),
  exportCloakvault: (passphrase: string, destinationPath: string): Promise<T.VaultExportResultDto> => rpc("export_cloakvault", { passphrase, destinationPath }),
  inspectCloakvault: (sourcePath: string, passphrase: string): Promise<T.VaultInspectResultDto> => rpc("inspect_cloakvault", { sourcePath, passphrase }),
  importCloakvault: (sourcePath: string, passphrase: string): Promise<T.VaultImportResultDto> => rpc("import_cloakvault", { sourcePath, passphrase }),
  getWalletBalances: (): Promise<T.ChainBalanceSummaryDto> => rpc("get_wallet_balances"),
  quoteChainBridge: (request: T.BridgeQuoteRequestDto): Promise<T.BridgeQuoteDto> => rpc("quote_chain_bridge", { request }),
  executeChainBridge: (request: T.BridgeExecuteRequestDto): Promise<T.BridgeTransferRecordDto> => rpc("execute_chain_bridge", { request }),
  listBridgeTransfers: (): Promise<T.BridgeTransferRecordDto[]> => rpc("list_bridge_transfers"),
  refreshBridgeTransferStatus: (requestId: string): Promise<T.BridgeTransferRecordDto> => rpc("refresh_bridge_transfer_status", { requestId }),
  listGgufCatalog: (): Promise<T.GgufCatalogSnapshotDto> => rpc("list_gguf_catalog"),
  getLocalModelsEnhanced: (): Promise<T.LocalModelsEnhancedDto> => rpc("get_local_models_enhanced"),
  checkLocalModelUpdates: (): Promise<T.ModelUpdateInfoDto[]> => rpc("check_local_model_updates"),
  togglePinLocalModel: (modelId: string): Promise<string[]> => rpc("toggle_pin_local_model", { modelId }),
  getUserModelOverrides: (): Promise<T.UserModelOverridesReportDto> => rpc("get_user_model_overrides"),
  openUserModelOverrides: (): Promise<T.UserModelOverridesReportDto> => rpc("open_user_model_overrides"),
  getKvCacheStatus: (): Promise<T.EncryptedKvCacheStatusDto> => rpc("get_kv_cache_status"),
  shredKvCache: (): Promise<T.ShredKvCacheOutcomeDto> => rpc("shred_kv_cache"),
  setKvCachePersistent: (persistent: boolean): Promise<T.EncryptedKvCacheStatusDto> => rpc("set_kv_cache_persistent", { persistent }),
  downloadGgufModel: (modelId: string): Promise<T.GgufModelStatusDto> => rpc("download_gguf_model", { modelId }),
  downloadUnfilteredAdapter: (modelId: string): Promise<T.UnfilteredAdapterDto> => rpc("download_unfiltered_adapter", { modelId }),
  pauseGgufDownload: (modelId: string): Promise<boolean> => rpc("pause_gguf_download", { modelId }),
  cancelGgufDownload: (modelId: string): Promise<boolean> => rpc("cancel_gguf_download", { modelId }),
  deleteGgufModel: (modelId: string): Promise<boolean> => rpc("delete_gguf_model", { modelId }),
  showGgufModel: (modelId: string): Promise<void> => rpc("show_gguf_model", { modelId }),
  getRewordingModel: (): Promise<T.RewordingModelDto> => rpc("get_rewording_model"),
  downloadRewordingModel: (): Promise<T.RewordingModelDto> => rpc("download_rewording_model"),
  rewordTexts: (rewordId: string, texts: string[]): Promise<T.RewordOutcomeDto> => rpc("reword_texts", { rewordId, texts }),
  cancelReword: (rewordId: string): Promise<void> => rpc("cancel_reword", { rewordId }),
  getManagedLlamaStatus: (): Promise<T.ManagedLlamaStatusDto> => rpc("get_managed_llama_status"),
  startManagedLlama: (modelId: string): Promise<T.ManagedLlamaStatusDto> => rpc("start_managed_llama", { modelId }),
  stopManagedLlama: (): Promise<T.ManagedLlamaStatusDto> => rpc("stop_managed_llama"),
  startedCommands: (): Promise<string[][]> => rpc("started_commands"),
  readMemory: (): Promise<T.MemoryDto> => rpc("read_memory"),
  getPhase3RuntimeStatus: (): Promise<T.Phase3RuntimeStatusDto> => rpc("get_phase3_runtime_status"),
  startTorDaemon: (): Promise<T.Phase3RuntimeStatusDto> => rpc("start_tor_daemon"),
  stopTorDaemon: (): Promise<T.Phase3RuntimeStatusDto> => rpc("stop_tor_daemon"),
  startZkapiVm: (): Promise<T.Phase3RuntimeStatusDto> => rpc("start_zkapi_vm"),
  stopZkapiVm: (): Promise<T.Phase3RuntimeStatusDto> => rpc("stop_zkapi_vm"),
  onModelDownloadProgress: (h: (e: T.ModelDownloadProgressEvent) => void): Promise<UnlistenFn> => onEvent("cloak://model-download-progress", h),
  onStateChanged: (h: (s: T.AppStateSnapshot) => void): Promise<UnlistenFn> => onEvent("cloak://state-changed", h),
  onAppsChanged: (h: () => void): Promise<UnlistenFn> => onSignal("cloak://apps-changed", h),
  onActivityChanged: (h: () => void): Promise<UnlistenFn> => onSignal("cloak://activity-changed", h),
  onChatOutgoing: (h: (s: T.SentRequest) => void): Promise<UnlistenFn> => onEvent("cloak://chat-outgoing", h),
  onChatCompose: (h: (t: string) => void): Promise<UnlistenFn> => onEvent("cloak://chat-compose", h),
  onChatNew: (h: (r: T.DoorRoute) => void): Promise<UnlistenFn> => onEvent("cloak://chat-new", h),
  onOpenScreen: (h: (s: TrayScreen) => void): Promise<UnlistenFn> => onEvent("cloak://open-screen", h),
  onTorChanged: (h: () => void): Promise<UnlistenFn> => onSignal("cloak://tor-changed", h),
  getCoverLog: (): Promise<T.CoverEntry[]> => rpc("get_cover_log"),
  clearCoverLog: (which: "lastHour" | "all"): Promise<T.CoverEntry[]> => rpc("clear_cover_log", { which }),
  onCoverLogChanged: (h: () => void): Promise<UnlistenFn> => onSignal("cloak://cover-log-changed", h),
  getOfflineData: (): Promise<T.OfflineDatasetDto[]> => rpc("get_offline_data"),
  setOfflineDataLevel: (datasetId: string, level: number): Promise<T.OfflineDatasetDto[]> => rpc("set_offline_data_level", { datasetId, level }),
  downloadOfflineData: (datasetId: string, level: number): Promise<T.OfflineDatasetDto[]> => rpc("download_offline_data", { datasetId, level }),
  cancelOfflineData: (datasetId: string): Promise<T.OfflineDatasetDto[]> => rpc("cancel_offline_data", { datasetId }),
  removeOfflineData: (datasetId: string): Promise<T.OfflineDatasetDto[]> => rpc("remove_offline_data", { datasetId }),
  openOfflineDataFolder: (datasetId: string): Promise<void> => rpc("open_offline_data_folder", { datasetId }),
  onOfflineDataChanged: (h: (d: T.OfflineDatasetDto[]) => void): Promise<UnlistenFn> => onEvent("cloak://offline-data-changed", h),
  readSessionLog: (): Promise<string[]> => rpc("read_session_log"),
  getLaunchAtLogin: (): Promise<boolean> => rpc("get_launch_at_login"),
  setLaunchAtLogin: (on: boolean): Promise<boolean> => rpc("set_launch_at_login", { on }),
  onQuickBarHidden: (h: () => void): Promise<UnlistenFn> => onSignal("cloak://quickbar-hidden", h),
  onCommandWheelOpened: (h: (p: { holdMode: boolean }) => void): Promise<UnlistenFn> => onEvent("cloak://commandwheel-opened", h),
  onCommandWheelReleased: (h: () => void): Promise<UnlistenFn> => onSignal("cloak://commandwheel-released", h),
  onCommandWheelHidden: (h: () => void): Promise<UnlistenFn> => onSignal("cloak://commandwheel-hidden", h),
  getTrustProofsSnapshot: (): Promise<T.TrustProofsSnapshotDto> => rpc("get_trust_proofs_snapshot"),
  exportTrustReceiptBundle: (): Promise<T.ExportTrustBundleResultDto | null> => rpc("export_trust_receipt_bundle"),
  verifyTrustReceiptFile: (): Promise<T.VerifyReceiptBundleResultDto | null> => rpc("verify_trust_receipt_file"),
  sendExpiryTestAlert: (): Promise<T.ExpiryTestAlertResultDto> => rpc("send_expiry_test_alert"),
  onTripwirePrompt: (h: (p: T.TripwirePromptEvent) => void): Promise<UnlistenFn> => onEvent("cloak://tripwire-prompt", h),
  transcribeVoiceWav: (wavBytes: Uint8Array): Promise<string> => isTauriRuntime() ? invoke("transcribe_voice_wav", wavBytes) : rpc("transcribe_voice_wav"),
  listVoiceNotes: (): Promise<T.VoiceNoteDto[]> => rpc("list_voice_notes"),
  saveVoiceTranscript: (input: T.VoiceNoteInputDto): Promise<T.VoiceNoteDto> => rpc("save_voice_transcript", { ...input }),
  summarizeVoiceNote: (id: string): Promise<T.VoiceNoteDto> => rpc("summarize_voice_note", { id }),
  deleteVoiceNote: (id: string): Promise<void> => rpc("delete_voice_note", { id }),
  upsertProjectProfile: (input: T.ProjectProfileInputDto): Promise<T.AppStateSnapshot> => rpc("upsert_project_profile", { input }),
  deleteProjectProfile: (projectId: string): Promise<T.AppStateSnapshot> => rpc("delete_project_profile", { projectId }),
  setActiveProjectProfile: (projectId: string | null): Promise<T.AppStateSnapshot> => rpc("set_active_project_profile", { projectId }),
  listNearTraces: (): Promise<T.NearTracesSnapshotDto> => rpc("list_near_traces"),
  exportNearTrace: (chatId: string, model: string, createdMs: number, turns: T.NearTraceTurnInput[]): Promise<T.NearTracesSnapshotDto> =>
    rpc("export_near_trace", { chatId, model, createdMs, turns }),
  removeNearTrace: (chatId: string): Promise<T.NearTracesSnapshotDto> => rpc("remove_near_trace", { chatId }),
  setNearShareTraces: (enabled: boolean, deleteFiles: boolean): Promise<T.NearTracesSnapshotDto> => rpc("set_near_share_traces", { enabled, deleteFiles }),
  openNearTracesFolder: (): Promise<void> => rpc("open_near_traces_folder"),
  scrubClipboardSecrets: (): Promise<T.ClipboardScrubResultDto> => rpc("scrub_clipboard_secrets"),
  clearClipboard: (): Promise<void> => rpc("clear_clipboard"),
  copyPrivateKey: (privateKeyHex: string): Promise<void> =>
    isTauriRuntime() ? invoke("copy_private_key", { privateKeyHex }) : navigator.clipboard.writeText(privateKeyHex),
  onClipboardSecretDetected: (h: (a: T.ClipboardSecretAlertDto) => void): Promise<UnlistenFn> => onEvent("cloak://clipboard-secret-detected", h),
  readLocalMemory: (): Promise<T.LocalMemorySnapshotDto> => rpc("read_local_memory"),
  saveLocalMemory: (userMd: string, memoryMd: string): Promise<T.LocalMemorySnapshotDto> => rpc("save_local_memory", { userMd, memoryMd }),
  importHermesMemory: (): Promise<T.LocalMemorySnapshotDto> => rpc("import_hermes_memory"),
  openLocalMemoryFolder: (): Promise<void> => rpc("open_local_memory_folder"),
  setLocalContextSettings: (opts: { useMemory?: boolean; useAiProfile?: boolean; syncHermes?: boolean; shareMachineInfo?: boolean }): Promise<T.AppStateSnapshot> =>
    rpc("set_local_context_settings", opts),
  checkLatestCrash: (): Promise<T.CrashNoticeDto | null> => rpc("check_latest_crash"),
  generateDiagnosticReport: (): Promise<T.DiagnosticReportDto> => rpc("generate_diagnostic_report"),
  readLicenseNotices: (): Promise<string> => rpc("read_license_notices"),
  submitCloakFeedback: (input: {
    kind: "feedback" | "bug_report" | "screenshot";
    message: string;
    appVersion: string;
    activeView?: string | null;
    images: { name: string; base64Data: string; isCurrentScreen?: boolean }[];
  }): Promise<{ ok: boolean; id: string; riskLevel: string; attachmentCount: number; secretsRedacted: boolean; message: string }> =>
    rpc("submit_cloak_feedback", { input }),
  scrubFeedbackSecrets: (text: string): Promise<{ scrubbed: string; count: number }> =>
    rpc("scrub_feedback_secrets", { text }),
  acceptWalletTerms: (): Promise<T.AppStateSnapshot> => rpc("accept_wallet_terms"),
  revealWalletPrivateKey: (walletId: string): Promise<T.RevealedPrivateKeyDto | null> => rpc("reveal_wallet_private_key", { walletId }),
  getZkapiWalletStatus: (retry = false): Promise<T.ZkApiWalletStatusDto> => rpc("get_zkapi_wallet_status", { retry }),
  quoteZkapiDeposit: (microUsd: number): Promise<T.ZkApiQuote> => rpc("quote_zkapi_deposit", { microUsd }),
  estimateZkapiWithdrawalFee: (): Promise<T.ZkApiWithdrawalFee> => rpc("estimate_zkapi_withdrawal_fee"),
  quoteZkapiWithdrawal: (): Promise<T.ZkApiQuote> => rpc("quote_zkapi_withdrawal"),
  quoteZkapiSendEth: (destination: string, amountWei: string): Promise<T.ZkApiQuote> => rpc("quote_zkapi_send_eth", { destination, amountWei }),
  approveZkapiQuote: (route: T.ZkApiRoute, quoteId: string): Promise<T.ZkApiApproveOutcome> => rpc("approve_zkapi_quote", { route, quoteId }),
  setAutoWithdrawBeforeExpiry: (on: boolean): Promise<T.AppStateSnapshot> => rpc("set_auto_withdraw_before_expiry", { on }),
  getVeniceCreditBalance: (): Promise<T.VeniceCreditBalanceDto> => rpc("get_venice_credit_balance"),
  getVeniceOnchainHoldings: (address: string): Promise<T.VeniceOnChainHoldingsDto> => rpc("get_venice_onchain_holdings", { address }),
  getCloudSpendSummary: (timeframe: string, provider: string): Promise<T.CloudSpendSummaryDto> => rpc("get_cloud_spend_summary", { timeframe, provider }),
  exportCloudSpendReport: (format: "csv" | "json", timeframe: string, provider: string): Promise<T.CloudSpendExportResultDto | null> =>
    rpc("export_cloud_spend_report", { format, timeframe, provider }),
  topUpVeniceCredit: (amountMicroUsd: number): Promise<T.VeniceTopUpOutcome> => rpc("top_up_venice_credit", { amountMicroUsd }),
  clearVeniceUncertainTopUp: (): Promise<T.AppStateSnapshot> => rpc("clear_venice_uncertain_top_up"),
  closeBoundlessChannel: (model: string): Promise<void> => rpc("close_boundless_channel", { model }),
  withdrawBoundlessChannel: (): Promise<T.BoundlessWithdrawReceipt> => rpc("withdraw_boundless_channel"),
  sendArcUsdc: (to: string, amountMicroUsd: number): Promise<T.ArcTransferReceipt> => rpc("send_arc_usdc", { to, amountMicroUsd }),
  circleGatewayDeposit: (amountMicroUsd: number): Promise<T.CircleGatewayDepositReceipt> => rpc("circle_gateway_deposit", { amountMicroUsd }),
  circleGatewayEstimate: (recipient: string, amountMicroUsd: number): Promise<T.GatewayBridgeQuote> => rpc("circle_gateway_estimate", { recipient, amountMicroUsd }),
  circleGatewayTransfer: (recipient: string, amountMicroUsd: number, maxFeeMicroUsd: number): Promise<T.CircleGatewayTransferReceipt> =>
    rpc("circle_gateway_transfer", { recipient, amountMicroUsd, maxFeeMicroUsd }),
  circleGatewayStatus: (transferId: string): Promise<T.CircleGatewayStatus> => rpc("circle_gateway_status", { transferId }),
  listArcBridges: (): Promise<T.ArcBridges> => rpc("list_arc_bridges"),
  circleCctpBurn: (recipient: string, amountMicroUsd: number): Promise<T.CircleCctpBurnReceipt> => rpc("circle_cctp_burn", { recipient, amountMicroUsd }),
  checkCctpBurn: (burnTxHash: string): Promise<T.CctpBurnCheck> => rpc("check_cctp_burn", { burnTxHash }),
  circleCctpMint: (burnTxHash: string, gasWallet?: T.CctpMintGasWallet): Promise<T.CircleCctpMintReceipt> =>
    rpc("circle_cctp_mint", { burnTxHash, gasWallet: gasWallet ?? null }),
  clearCctpBurn: (burnTxHash: string): Promise<void> => rpc("clear_cctp_burn", { burnTxHash }),
  getRegentsAccountState: (): Promise<T.RegentsAccountStatusDto> => rpc("get_regents_account_state"),
  startRegentsDeviceLink: (): Promise<T.PendingDeviceLinkDto> => rpc("start_regents_device_link"),
  pollRegentsDeviceLink: (): Promise<T.RegentsAccountPollResultDto> => rpc("poll_regents_device_link"),
  cancelRegentsDeviceLink: (): Promise<void> => rpc("cancel_regents_device_link"),
  openRegentsDeviceLinkBrowser: (): Promise<void> => rpc("open_regents_device_link_browser"),
  refreshRegentsAccount: (): Promise<T.RegentsAccountStatusDto> => rpc("refresh_regents_account"),
  disconnectRegentsAccount: (): Promise<T.RegentsAccountStatusDto> => rpc("disconnect_regents_account"),
  getPhoneCompanionStatus: (syncWallets = false): Promise<T.PhoneCompanionStatusDto> => rpc("get_phone_companion_status", { syncWallets }),
  createPhonePairingInvite: (tailscaleOrigin?: string | null): Promise<T.PhonePairingInviteDto> =>
    rpc("create_phone_pairing_invite", { tailscaleOrigin: tailscaleOrigin ?? null }),
  approvePhonePairing: (requestId: string): Promise<T.PhoneCompanionStatusDto> => rpc("approve_phone_pairing", { requestId }),
  revokePhonePairing: (): Promise<T.PhoneCompanionStatusDto> => rpc("revoke_phone_pairing"),
  stagePhoneGuardianVault: (passphrase: string): Promise<T.PhoneCompanionStatusDto> => rpc("stage_phone_guardian_vault", { passphrase }),
  clearPhoneGuardianVault: (): Promise<T.PhoneCompanionStatusDto> => rpc("clear_phone_guardian_vault"),
  cancelPhoneApproval: (approvalId: string): Promise<T.PhoneCompanionStatusDto> => rpc("cancel_phone_approval", { approvalId }),
  ackPhoneTransfer: (transferId: string): Promise<T.PhoneCompanionStatusDto> => rpc("ack_phone_transfer", { transferId }),
  listMeshPeers: (): Promise<T.MeshPeerConfigDto[]> => rpc("list_mesh_peers"),
  pairMeshPeer: (peer: T.MeshPeerConfigDto): Promise<T.MeshPeerConfigDto> => rpc("pair_mesh_peer", { peer }),
  unpairMeshPeer: (peerId: string): Promise<boolean> => rpc("unpair_mesh_peer", { peerId }),
  onPhoneCompanionUpdated: (h: () => void): Promise<UnlistenFn> => onSignal("cloak://phone-companion-updated", h),
  ...parityIpc,
};
