import { Channel, invoke } from "@tauri-apps/api/core";
import type { UnlistenFn } from "@tauri-apps/api/event";
import { open, save } from "@tauri-apps/plugin-dialog";
import type {
  ActivityEntryDto,
  AgentTaskEnd,
  AgentTaskRequest,
  AgentTaskUpdate,
  AppRulesDto,
  AppStateSnapshot,
  ArcBridges,
  ArcTransferReceipt,
  BoundlessWithdrawReceipt,
  BridgeExecuteRequestDto,
  BridgeQuoteDto,
  BridgeQuoteRequestDto,
  BridgeTransferRecordDto,
  CctpBurnCheck,
  CctpMintGasWallet,
  ChainBalanceSummaryDto,
  ChatAttachment,
  ChatTurnRequest,
  ChatTurnResponse,
  ChatTurnReview,
  CircleCctpBurnReceipt,
  CircleCctpMintReceipt,
  CircleGatewayDepositReceipt,
  CircleGatewayStatus,
  CircleGatewayTransferReceipt,
  ClipboardScrubResultDto,
  ClipboardSecretAlertDto,
  CloudSpendExportResultDto,
  CloudSpendSummaryDto,
  ConnectedAppDto,
  CoverEntry,
  CrashNoticeDto,
  CreatedAppResponse,
  DetectedCodingTool,
  DiagnosticReportDto,
  DiscoveredLocalServerDto,
  DoorConnectionCheck,
  DoorRoute,
  ExpiryTestAlertResultDto,
  ExportTrustBundleResultDto,
  FirewallPreset,
  FirewallRulePatch,
  FreeMemory,
  GatewayBridgeQuote,
  GgufCatalogSnapshotDto,
  GgufModelStatusDto,
  LocalMemorySnapshotDto,
  ManagedLlamaStatusDto,
  MemoryDto,
  ModelDownloadProgressEvent,
  NearAttestationResultDto,
  NearSignature,
  NearTraceTurnInput,
  NearTracesSnapshotDto,
  NeuralPiiStatusSnapshot,
  OfflineDatasetDto,
  OfflineVoiceStatusDto,
  PendingDeviceLinkDto,
  Phase3RuntimeStatusDto,
  PhoneCompanionStatusDto,
  PhonePairingInviteDto,
  PinnedAppDto,
  ProjectProfileInputDto,
  ProofFreshness,
  ProviderCredentialsStatusDto,
  RagFolderDto,
  RagHitDto,
  RagIndexSize,
  RegentsAccountPollResultDto,
  RegentsAccountStatusDto,
  ResponseEffort,
  RevealedPrivateKeyDto,
  RewordOutcomeDto,
  RewordingModelDto,
  ScrubPreviewResult,
  SecurityProfile,
  SentRequest,
  SmartPrivatePreset,
  SmartPrivateSuggestionDto,
  SpendPolicyPatch,
  TripwireDecision,
  TripwirePromptEvent,
  TrustProofsSnapshotDto,
  UnfilteredAdapterDto,
  VaultExportResultDto,
  VaultImportResultDto,
  VaultInspectResultDto,
  VaultWalletDto,
  VaultWalletKind,
  VeniceConnectionCheckDto,
  VeniceCreditBalanceDto,
  VeniceOnChainHoldingsDto,
  VenicePays,
  VeniceTopUpOutcome,
  VerifyReceiptBundleResultDto,
  VoiceNoteDto,
  VoiceNoteInputDto,
  WireOutcome,
  ZkApiApproveOutcome,
  ZkApiQuote,
  ZkApiRoute,
  ZkApiWalletStatusDto,
  ZkApiWithdrawalFee,
} from "../types/cloak";
import type { ChatLink, ChatMessage, SavedChats } from "./chatHistory";
import type { CloudRoute } from "./models";
import { isTauriRuntime, onEvent, onSignal, rpc } from "./rpc";

export { isTauriRuntime };

export const EVENT_STATE_CHANGED = "cloak://state-changed";
export const EVENT_TRIPWIRE_PROMPT = "cloak://tripwire-prompt";
export const EVENT_MODEL_DOWNLOAD_PROGRESS = "cloak://model-download-progress";
export const EVENT_CHAT_OUTGOING = "cloak://chat-outgoing";
export const EVENT_CHAT_COMPOSE = "cloak://chat-compose";
export const EVENT_CHAT_NEW = "cloak://chat-new";
export const EVENT_OPEN_SCREEN = "cloak://open-screen";
export const EVENT_TOR_CHANGED = "cloak://tor-changed";
export const EVENT_QUICKBAR_HIDDEN = "cloak://quickbar-hidden";
export const EVENT_COVER_LOG_CHANGED = "cloak://cover-log-changed";
export const EVENT_CLIPBOARD_SECRET = "cloak://clipboard-secret-detected";
export const EVENT_OFFLINE_DATA_CHANGED = "cloak://offline-data-changed";
export const EVENT_VOICE_DOWNLOAD_PROGRESS = "cloak://voice-download-progress";

export type TrayScreen = "chat" | "apps" | "cloud" | "general" | "tour" | "updates";

export function plural(count: number, one: string, many: string): string {
  return `${count} ${count === 1 ? one : many}`;
}

export async function pickFolderDialog(): Promise<string | null> {
  if (!isTauriRuntime()) return null;
  const selected = await open({ directory: true, multiple: false, title: "Select local folder or Obsidian vault" });
  return typeof selected === "string" ? selected : Array.isArray(selected) ? (selected[0] ?? null) : null;
}

export async function saveVaultDialog(): Promise<string | null> {
  if (!isTauriRuntime()) return null;
  const selected = await save({
    title: "Export Backup",
    defaultPath: "regents-cloak-backup.cloakvault",
    filters: [{ name: "Cloak Backup", extensions: ["cloakvault"] }],
  });
  return typeof selected === "string" && selected.length > 0 ? selected : null;
}

export async function openVaultDialog(): Promise<string | null> {
  if (!isTauriRuntime()) return null;
  const selected = await open({
    directory: false,
    multiple: false,
    title: "Import Backup",
    filters: [{ name: "Cloak Backup", extensions: ["cloakvault"] }],
  });
  return typeof selected === "string" ? selected : Array.isArray(selected) ? (selected[0] ?? null) : null;
}

export const RECORDING_EXTENSIONS = ["m4a", "mp3", "wav", "flac", "aac", "ogg", "opus", "mp4", "mov", "m4v"];

export function isRecording(path: string): boolean {
  return RECORDING_EXTENSIONS.includes(path.split(".").pop()?.toLowerCase() ?? "");
}

export async function pickAttachmentFiles(): Promise<string[]> {
  if (!isTauriRuntime()) return [];
  const selected = await open({
    directory: false,
    multiple: true,
    title: "Attach files or photos",
    filters: [
      {
        name: "Supported files & photos",
        extensions: [
          "txt", "md", "markdown", "json", "yaml", "yml", "toml", "csv", "log", "xml",
          "rs", "ts", "tsx", "js", "jsx", "py", "swift", "go", "java", "c", "cpp", "h",
          "pdf", "docx", "odt", "rtf", "png", "jpg", "jpeg", "webp", "gif", "bmp",
          ...RECORDING_EXTENSIONS,
        ],
      },
      { name: "All files", extensions: ["*"] },
    ],
  });
  return typeof selected === "string" ? [selected] : (selected ?? []);
}

export const cloakIpc = {
  getAppState: (): Promise<AppStateSnapshot> => rpc("get_app_state"),
  setSecurityProfile: (profile: SecurityProfile): Promise<AppStateSnapshot> => rpc("set_security_profile", { profile }),
  applyFirewallPreset: (preset: FirewallPreset): Promise<AppStateSnapshot> => rpc("apply_firewall_preset", { preset }),
  updateFirewallRule: (patch: FirewallRulePatch): Promise<AppStateSnapshot> => rpc("update_firewall_rule", { patch }),
  getNeuralPiiStatus: (): Promise<NeuralPiiStatusSnapshot> => rpc("get_neural_pii_status"),
  downloadNeuralPiiModel: (): Promise<NeuralPiiStatusSnapshot> => rpc("download_neural_pii_model"),
  removeNeuralPiiModel: (): Promise<NeuralPiiStatusSnapshot> => rpc("remove_neural_pii_model"),
  updateSpendPolicy: (patch: SpendPolicyPatch): Promise<AppStateSnapshot> => rpc("update_spend_policy", { patch }),
  setDoorPaused: (paused: boolean): Promise<AppStateSnapshot> => rpc("set_door_paused", { paused }),
  setLocalVoiceAutoSpeak: (enabled: boolean): Promise<AppStateSnapshot> => rpc("set_local_voice_auto_speak", { enabled }),
  setLocalUseDownloadedVoice: (enabled: boolean): Promise<AppStateSnapshot> => rpc("set_local_use_downloaded_voice", { enabled }),
  getOfflineVoiceStatus: (): Promise<OfflineVoiceStatusDto> => rpc("get_offline_voice_status"),
  downloadOfflineVoice: (): Promise<OfflineVoiceStatusDto> => rpc("download_offline_voice"),
  pauseOfflineVoiceDownload: (): Promise<OfflineVoiceStatusDto> => rpc("pause_offline_voice_download"),
  cancelOfflineVoiceDownload: (): Promise<OfflineVoiceStatusDto> => rpc("cancel_offline_voice_download"),
  removeOfflineVoice: (): Promise<OfflineVoiceStatusDto> => rpc("remove_offline_voice"),
  onVoiceDownloadProgress: (cb: (status: OfflineVoiceStatusDto) => void): Promise<UnlistenFn> => onEvent(EVENT_VOICE_DOWNLOAD_PROGRESS, cb),
  setResponseEffort: (effort: ResponseEffort): Promise<AppStateSnapshot> => rpc("set_response_effort", { effort }),
  setQuickBarShortcut: (shortcut: string | null): Promise<AppStateSnapshot> => rpc("set_quick_bar_shortcut", { shortcut }),
  setCheckUpdatesAutomatically: (on: boolean): Promise<AppStateSnapshot> => rpc("set_check_updates_automatically", { on }),
  setUnfilteredLocal: (on: boolean): Promise<AppStateSnapshot> => rpc("set_unfiltered_local", { on }),
  setFreeMemory: (freeMemory: FreeMemory): Promise<AppStateSnapshot> => rpc("set_free_memory", { freeMemory }),
  setDoorPort: (port: number): Promise<AppStateSnapshot> => rpc("set_door_port", { port }),
  openDoorAgain: (): Promise<void> => rpc("open_door_again"),
  clearSpendReceipts: (): Promise<AppStateSnapshot> => rpc("clear_spend_receipts"),
  revealLedgerBackup: (): Promise<void> => rpc("reveal_ledger_backup"),
  resetSpendLedger: (): Promise<AppStateSnapshot> => rpc("reset_spend_ledger"),
  setDoorModel: (model: string): Promise<AppStateSnapshot> => rpc("set_door_model", { model }),
  setVeniceAllTiers: (on: boolean): Promise<AppStateSnapshot> => rpc("set_venice_all_tiers", { on }),
  setVenicePays: (pays: VenicePays): Promise<AppStateSnapshot> => rpc("set_venice_pays", { pays }),
  setProofFreshness: (freshness: ProofFreshness): Promise<AppStateSnapshot> => rpc("set_proof_freshness", { freshness }),
  restoreDefaults: (): Promise<AppStateSnapshot> => rpc("restore_defaults"),
  markWelcomed: (): Promise<AppStateSnapshot> => rpc("mark_welcomed"),
  markCodingAgentQuickstartCompleted: (): Promise<AppStateSnapshot> => rpc("mark_coding_agent_quickstart_completed"),
  synthesizeSpeech: (text: string): Promise<ArrayBuffer> => rpc("synthesize_speech", { text }),
  setDefaultRoute: (route: DoorRoute, smartAutoFailover?: boolean): Promise<AppStateSnapshot> =>
    rpc("set_default_route", { route, smartAutoFailover }),
  setChatModel: (route: CloudRoute, model: string): Promise<AppStateSnapshot> => rpc("set_chat_model", { route, model }),
  smartPrivateSuggestions: (): Promise<SmartPrivateSuggestionDto[]> => rpc("smart_private_suggestions"),
  setSmartPrivatePreset: (preset: SmartPrivatePreset): Promise<void> => rpc("set_smart_private_preset", { preset }),
  detectCodingTools: (): Promise<DetectedCodingTool[]> => rpc("detect_coding_tools"),
  wireCodingTool: (toolId: string): Promise<WireOutcome> => rpc("wire_coding_tool", { toolId }),
  unwireCodingTool: (toolId: string): Promise<boolean> => rpc("unwire_coding_tool", { toolId }),
  testDoorConnection: (): Promise<DoorConnectionCheck> => rpc("test_door_connection"),
  listConnectedApps: (): Promise<ConnectedAppDto[]> => rpc("list_connected_apps"),
  createConnectedApp: (name: string): Promise<CreatedAppResponse> => rpc("create_connected_app", { name }),
  removeConnectedApp: (appId: string): Promise<boolean> => rpc("remove_connected_app", { appId }),
  setAppPinned: (appId: string, pinned: boolean): Promise<void> => rpc("set_app_pinned", { appId, pinned }),
  setAppPaused: (appId: string, paused: boolean): Promise<void> => rpc("set_app_paused", { appId, paused }),
  getPinnedApps: (): Promise<PinnedAppDto[]> => rpc("get_pinned_apps"),
  setPinnedAppCloud: (appId: string, cloud: boolean, provider: DoorRoute | null): Promise<void> =>
    rpc("set_pinned_app_cloud", { appId, cloud, provider }),
  setAppRules: (appId: string, rules: AppRulesDto): Promise<void> => rpc("set_app_rules", { appId, rules }),
  listRecentActivity: (): Promise<ActivityEntryDto[]> => rpc("list_recent_activity"),
  scrubPreview: (text: string, maskEntities: boolean): Promise<ScrubPreviewResult> => rpc("scrub_preview", { text, maskEntities }),
  readClipboardText: (): Promise<string | null> =>
    (isTauriRuntime() ? invoke<string>("plugin:clipboard-manager|read_text") : navigator.clipboard.readText()).catch(() => null),
  sendChatTurn: (request: ChatTurnRequest, onReply: (piece: string) => void): Promise<ChatTurnResponse> => {
    const pieces = new Channel<string>();
    pieces.onmessage = onReply;
    return rpc("send_chat_turn", { request, onReply: pieces });
  },
  reviewChatTurn: (request: ChatTurnRequest): Promise<ChatTurnReview> => rpc("review_chat_turn", { request }),
  readChatAttachment: (path: string): Promise<ChatAttachment> => rpc("read_chat_attachment", { path }),
  stopChatTurn: (turnId: string): Promise<void> => rpc("stop_chat_turn", { turnId }),
  startAgentTask: (request: AgentTaskRequest, onUpdate: (update: AgentTaskUpdate) => void): Promise<AgentTaskEnd> => {
    const updates = new Channel<AgentTaskUpdate>();
    updates.onmessage = onUpdate;
    return rpc("start_agent_task", { request, onUpdate: updates });
  },
  stopAgentTask: (chatId: string): Promise<void> => rpc("stop_agent_task", { chatId }),
  ranAgentChats: (): Promise<string[]> => rpc("ran_agent_chats"),
  exportChatReceipt: (request: SentRequest, signature: NearSignature | null, restoredCount?: number | null): Promise<string | null> =>
    rpc("export_chat_receipt", { request, signature, restoredCount: restoredCount ?? null }),
  readChats: (): Promise<SavedChats> => rpc("read_chats"),
  createChat: (id: string, created: number, continuedFrom: ChatLink | null): Promise<boolean> =>
    rpc("create_chat", { id, created, continuedFrom }),
  deleteChat: (id: string, turnIds?: string[]): Promise<void> => rpc("delete_chat", { id, turnIds: turnIds ?? null }),
  setChatSaving: (saving: boolean, turnIds?: string[]): Promise<void> => rpc("set_chat_saving", { saving, turnIds: turnIds ?? null }),
  prepareForUpdate: (): Promise<void> => rpc("prepare_for_update"),
  saveChatMessage: (chat: string, message: ChatMessage): Promise<void> => rpc("save_chat_message", { chat, message }),
  toggleQuickBar: (): Promise<void> => rpc("toggle_quick_bar"),
  openChatWithDraft: (text: string): Promise<void> => rpc("open_chat_with_draft", { text }),
  openMainWindow: (screen: TrayScreen): Promise<void> => rpc("open_main_window", { screen }),
  openNewChat: (route: DoorRoute): Promise<void> => rpc("open_new_chat", { route }),
  previewTripwireHud: (): Promise<void> => rpc("preview_tripwire_hud"),
  resolveTripwireDecision: (promptId: string, decision: TripwireDecision): Promise<void> =>
    rpc("resolve_tripwire_decision", { promptId, decision }),
  discoverLocalServers: (): Promise<DiscoveredLocalServerDto[]> => rpc("discover_local_servers"),
  setLocalServer: (baseUrl: string | null, model?: string): Promise<AppStateSnapshot> => rpc("set_local_server", { baseUrl, model }),
  listRagFolders: (): Promise<RagFolderDto[]> => rpc("list_rag_folders"),
  addRagFolder: (path: string): Promise<RagFolderDto> => rpc("add_rag_folder", { path }),
  removeRagFolder: (folderId: string): Promise<boolean> => rpc("remove_rag_folder", { folderId }),
  reindexRagFolder: (folderId: string): Promise<RagFolderDto> => rpc("reindex_rag_folder", { folderId }),
  getRagIndexSize: (): Promise<RagIndexSize> => rpc("get_rag_index_size"),
  clearRagIndex: (): Promise<RagIndexSize> => rpc("clear_rag_index"),
  searchRag: (query: string, limit?: number): Promise<RagHitDto[]> => rpc("search_rag", { query, limit }),
  getProviderCredentialsStatus: (): Promise<ProviderCredentialsStatusDto> => rpc("get_provider_credentials_status"),
  setNearApiKey: (apiKey: string | null): Promise<ProviderCredentialsStatusDto> => rpc("set_near_api_key", { apiKey }),
  verifyNearTee: (model?: string): Promise<NearAttestationResultDto> => rpc("verify_near_tee", { model }),
  setVeniceApiKey: (apiKey: string | null): Promise<ProviderCredentialsStatusDto> => rpc("set_venice_api_key", { apiKey }),
  testVeniceConnection: (): Promise<VeniceConnectionCheckDto> => rpc("test_venice_connection"),
  listProviderModels: (route: CloudRoute): Promise<unknown> => rpc("list_provider_models", { route }),
  listVaultWallets: (): Promise<VaultWalletDto[]> => rpc("list_vault_wallets"),
  createLocalWallet: (kind: VaultWalletKind, label: string): Promise<VaultWalletDto> => rpc("create_local_wallet", { kind, label }),
  exportCloakvault: (passphrase: string, destinationPath: string): Promise<VaultExportResultDto> =>
    rpc("export_cloakvault", { passphrase, destinationPath }),
  inspectCloakvault: (sourcePath: string, passphrase: string): Promise<VaultInspectResultDto> =>
    rpc("inspect_cloakvault", { sourcePath, passphrase }),
  importCloakvault: (sourcePath: string, passphrase: string): Promise<VaultImportResultDto> =>
    rpc("import_cloakvault", { sourcePath, passphrase }),
  getWalletBalances: (): Promise<ChainBalanceSummaryDto> => rpc("get_wallet_balances"),
  quoteChainBridge: (request: BridgeQuoteRequestDto): Promise<BridgeQuoteDto> => rpc("quote_chain_bridge", { request }),
  executeChainBridge: (request: BridgeExecuteRequestDto): Promise<BridgeTransferRecordDto> => rpc("execute_chain_bridge", { request }),
  listBridgeTransfers: (): Promise<BridgeTransferRecordDto[]> => rpc("list_bridge_transfers"),
  refreshBridgeTransferStatus: (requestId: string): Promise<BridgeTransferRecordDto> => rpc("refresh_bridge_transfer_status", { requestId }),
  listGgufCatalog: (): Promise<GgufCatalogSnapshotDto> => rpc("list_gguf_catalog"),
  downloadGgufModel: (modelId: string): Promise<GgufModelStatusDto> => rpc("download_gguf_model", { modelId }),
  downloadUnfilteredAdapter: (modelId: string): Promise<UnfilteredAdapterDto> => rpc("download_unfiltered_adapter", { modelId }),
  pauseGgufDownload: (modelId: string): Promise<boolean> => rpc("pause_gguf_download", { modelId }),
  cancelGgufDownload: (modelId: string): Promise<boolean> => rpc("cancel_gguf_download", { modelId }),
  deleteGgufModel: (modelId: string): Promise<boolean> => rpc("delete_gguf_model", { modelId }),
  showGgufModel: (modelId: string): Promise<void> => rpc("show_gguf_model", { modelId }),
  getRewordingModel: (): Promise<RewordingModelDto> => rpc("get_rewording_model"),
  downloadRewordingModel: (): Promise<RewordingModelDto> => rpc("download_rewording_model"),
  rewordTexts: (rewordId: string, texts: string[]): Promise<RewordOutcomeDto> => rpc("reword_texts", { rewordId, texts }),
  cancelReword: (rewordId: string): Promise<void> => rpc("cancel_reword", { rewordId }),
  getManagedLlamaStatus: (): Promise<ManagedLlamaStatusDto> => rpc("get_managed_llama_status"),
  startManagedLlama: (modelId: string): Promise<ManagedLlamaStatusDto> => rpc("start_managed_llama", { modelId }),
  stopManagedLlama: (): Promise<ManagedLlamaStatusDto> => rpc("stop_managed_llama"),
  startedCommands: (): Promise<string[][]> => rpc("started_commands"),
  readMemory: (): Promise<MemoryDto> => rpc("read_memory"),
  getPhase3RuntimeStatus: (): Promise<Phase3RuntimeStatusDto> => rpc("get_phase3_runtime_status"),
  startTorDaemon: (): Promise<Phase3RuntimeStatusDto> => rpc("start_tor_daemon"),
  stopTorDaemon: (): Promise<Phase3RuntimeStatusDto> => rpc("stop_tor_daemon"),
  startZkapiVm: (): Promise<Phase3RuntimeStatusDto> => rpc("start_zkapi_vm"),
  stopZkapiVm: (): Promise<Phase3RuntimeStatusDto> => rpc("stop_zkapi_vm"),
  onModelDownloadProgress: (h: (e: ModelDownloadProgressEvent) => void): Promise<UnlistenFn> => onEvent(EVENT_MODEL_DOWNLOAD_PROGRESS, h),
  onStateChanged: (h: (s: AppStateSnapshot) => void): Promise<UnlistenFn> => onEvent(EVENT_STATE_CHANGED, h),
  onChatOutgoing: (h: (s: SentRequest) => void): Promise<UnlistenFn> => onEvent(EVENT_CHAT_OUTGOING, h),
  onChatCompose: (h: (t: string) => void): Promise<UnlistenFn> => onEvent(EVENT_CHAT_COMPOSE, h),
  onChatNew: (h: (r: DoorRoute) => void): Promise<UnlistenFn> => onEvent(EVENT_CHAT_NEW, h),
  onOpenScreen: (h: (s: TrayScreen) => void): Promise<UnlistenFn> => onEvent(EVENT_OPEN_SCREEN, h),
  onTorChanged: (h: () => void): Promise<UnlistenFn> => onSignal(EVENT_TOR_CHANGED, h),
  getCoverLog: (): Promise<CoverEntry[]> => rpc("get_cover_log"),
  clearCoverLog: (which: "lastHour" | "all"): Promise<CoverEntry[]> => rpc("clear_cover_log", { which }),
  onCoverLogChanged: (h: () => void): Promise<UnlistenFn> => onSignal(EVENT_COVER_LOG_CHANGED, h),
  getOfflineData: (): Promise<OfflineDatasetDto[]> => rpc("get_offline_data"),
  setOfflineDataLevel: (datasetId: string, level: number): Promise<OfflineDatasetDto[]> => rpc("set_offline_data_level", { datasetId, level }),
  downloadOfflineData: (datasetId: string, level: number): Promise<OfflineDatasetDto[]> => rpc("download_offline_data", { datasetId, level }),
  cancelOfflineData: (datasetId: string): Promise<OfflineDatasetDto[]> => rpc("cancel_offline_data", { datasetId }),
  removeOfflineData: (datasetId: string): Promise<OfflineDatasetDto[]> => rpc("remove_offline_data", { datasetId }),
  openOfflineDataFolder: (datasetId: string): Promise<void> => rpc("open_offline_data_folder", { datasetId }),
  onOfflineDataChanged: (h: (d: OfflineDatasetDto[]) => void): Promise<UnlistenFn> => onEvent(EVENT_OFFLINE_DATA_CHANGED, h),
  readSessionLog: (): Promise<string[]> => rpc("read_session_log"),
  getLaunchAtLogin: (): Promise<boolean> => rpc("get_launch_at_login"),
  setLaunchAtLogin: (on: boolean): Promise<boolean> => rpc("set_launch_at_login", { on }),
  onQuickBarHidden: (h: () => void): Promise<UnlistenFn> => onSignal(EVENT_QUICKBAR_HIDDEN, h),
  getTrustProofsSnapshot: (): Promise<TrustProofsSnapshotDto> => rpc("get_trust_proofs_snapshot"),
  exportTrustReceiptBundle: (): Promise<ExportTrustBundleResultDto | null> => rpc("export_trust_receipt_bundle"),
  verifyTrustReceiptFile: (): Promise<VerifyReceiptBundleResultDto | null> => rpc("verify_trust_receipt_file"),
  sendExpiryTestAlert: (): Promise<ExpiryTestAlertResultDto> => rpc("send_expiry_test_alert"),
  onTripwirePrompt: (h: (p: TripwirePromptEvent) => void): Promise<UnlistenFn> => onEvent(EVENT_TRIPWIRE_PROMPT, h),
  transcribeVoiceWav: (wavBytes: Uint8Array): Promise<string> =>
    isTauriRuntime() ? invoke("transcribe_voice_wav", wavBytes) : rpc("transcribe_voice_wav"),
  listVoiceNotes: (): Promise<VoiceNoteDto[]> => rpc("list_voice_notes"),
  saveVoiceTranscript: (input: VoiceNoteInputDto): Promise<VoiceNoteDto> => rpc("save_voice_transcript", { ...input }),
  summarizeVoiceNote: (id: string): Promise<VoiceNoteDto> => rpc("summarize_voice_note", { id }),
  deleteVoiceNote: (id: string): Promise<void> => rpc("delete_voice_note", { id }),
  upsertProjectProfile: (input: ProjectProfileInputDto): Promise<AppStateSnapshot> => rpc("upsert_project_profile", { input }),
  deleteProjectProfile: (projectId: string): Promise<AppStateSnapshot> => rpc("delete_project_profile", { projectId }),
  setActiveProjectProfile: (projectId: string | null): Promise<AppStateSnapshot> => rpc("set_active_project_profile", { projectId }),
  listNearTraces: (): Promise<NearTracesSnapshotDto> => rpc("list_near_traces"),
  exportNearTrace: (chatId: string, model: string, createdMs: number, turns: NearTraceTurnInput[]): Promise<NearTracesSnapshotDto> =>
    rpc("export_near_trace", { chatId, model, createdMs, turns }),
  removeNearTrace: (chatId: string): Promise<NearTracesSnapshotDto> => rpc("remove_near_trace", { chatId }),
  setNearShareTraces: (enabled: boolean, deleteFiles: boolean): Promise<NearTracesSnapshotDto> =>
    rpc("set_near_share_traces", { enabled, deleteFiles }),
  openNearTracesFolder: (): Promise<void> => rpc("open_near_traces_folder"),
  scrubClipboardSecrets: (): Promise<ClipboardScrubResultDto> => rpc("scrub_clipboard_secrets"),
  clearClipboard: (): Promise<void> => rpc("clear_clipboard"),
  copyPrivateKey: (privateKeyHex: string): Promise<void> =>
    isTauriRuntime() ? invoke("copy_private_key", { privateKeyHex }) : navigator.clipboard.writeText(privateKeyHex),
  onClipboardSecretDetected: (h: (a: ClipboardSecretAlertDto) => void): Promise<UnlistenFn> => onEvent(EVENT_CLIPBOARD_SECRET, h),
  readLocalMemory: (): Promise<LocalMemorySnapshotDto> => rpc("read_local_memory"),
  saveLocalMemory: (userMd: string, memoryMd: string): Promise<LocalMemorySnapshotDto> => rpc("save_local_memory", { userMd, memoryMd }),
  importHermesMemory: (): Promise<LocalMemorySnapshotDto> => rpc("import_hermes_memory"),
  openLocalMemoryFolder: (): Promise<void> => rpc("open_local_memory_folder"),
  setLocalContextSettings: (opts: { useMemory?: boolean; useAiProfile?: boolean; syncHermes?: boolean; shareMachineInfo?: boolean }): Promise<AppStateSnapshot> =>
    rpc("set_local_context_settings", opts),
  checkLatestCrash: (): Promise<CrashNoticeDto | null> => rpc("check_latest_crash"),
  generateDiagnosticReport: (): Promise<DiagnosticReportDto> => rpc("generate_diagnostic_report"),
  readLicenseNotices: (): Promise<string> => rpc("read_license_notices"),
  acceptWalletTerms: (): Promise<AppStateSnapshot> => rpc("accept_wallet_terms"),
  revealWalletPrivateKey: (walletId: string): Promise<RevealedPrivateKeyDto | null> => rpc("reveal_wallet_private_key", { walletId }),
  getZkapiWalletStatus: (retry = false): Promise<ZkApiWalletStatusDto> => rpc("get_zkapi_wallet_status", { retry }),
  quoteZkapiDeposit: (microUsd: number): Promise<ZkApiQuote> => rpc("quote_zkapi_deposit", { microUsd }),
  estimateZkapiWithdrawalFee: (): Promise<ZkApiWithdrawalFee> => rpc("estimate_zkapi_withdrawal_fee"),
  quoteZkapiWithdrawal: (): Promise<ZkApiQuote> => rpc("quote_zkapi_withdrawal"),
  quoteZkapiSendEth: (destination: string, amountWei: string): Promise<ZkApiQuote> => rpc("quote_zkapi_send_eth", { destination, amountWei }),
  approveZkapiQuote: (route: ZkApiRoute, quoteId: string): Promise<ZkApiApproveOutcome> => rpc("approve_zkapi_quote", { route, quoteId }),
  setAutoWithdrawBeforeExpiry: (on: boolean): Promise<AppStateSnapshot> => rpc("set_auto_withdraw_before_expiry", { on }),
  getVeniceCreditBalance: (): Promise<VeniceCreditBalanceDto> => rpc("get_venice_credit_balance"),
  getVeniceOnchainHoldings: (address: string): Promise<VeniceOnChainHoldingsDto> => rpc("get_venice_onchain_holdings", { address }),
  getCloudSpendSummary: (timeframe: string, provider: string): Promise<CloudSpendSummaryDto> =>
    rpc("get_cloud_spend_summary", { timeframe, provider }),
  exportCloudSpendReport: (format: "csv" | "json", timeframe: string, provider: string): Promise<CloudSpendExportResultDto | null> =>
    rpc("export_cloud_spend_report", { format, timeframe, provider }),
  topUpVeniceCredit: (amountMicroUsd: number): Promise<VeniceTopUpOutcome> => rpc("top_up_venice_credit", { amountMicroUsd }),
  clearVeniceUncertainTopUp: (): Promise<AppStateSnapshot> => rpc("clear_venice_uncertain_top_up"),
  closeBoundlessChannel: (model: string): Promise<void> => rpc("close_boundless_channel", { model }),
  withdrawBoundlessChannel: (): Promise<BoundlessWithdrawReceipt> => rpc("withdraw_boundless_channel"),
  sendArcUsdc: (to: string, amountMicroUsd: number): Promise<ArcTransferReceipt> => rpc("send_arc_usdc", { to, amountMicroUsd }),
  circleGatewayDeposit: (amountMicroUsd: number): Promise<CircleGatewayDepositReceipt> => rpc("circle_gateway_deposit", { amountMicroUsd }),
  circleGatewayEstimate: (recipient: string, amountMicroUsd: number): Promise<GatewayBridgeQuote> =>
    rpc("circle_gateway_estimate", { recipient, amountMicroUsd }),
  circleGatewayTransfer: (recipient: string, amountMicroUsd: number, maxFeeMicroUsd: number): Promise<CircleGatewayTransferReceipt> =>
    rpc("circle_gateway_transfer", { recipient, amountMicroUsd, maxFeeMicroUsd }),
  circleGatewayStatus: (transferId: string): Promise<CircleGatewayStatus> => rpc("circle_gateway_status", { transferId }),
  listArcBridges: (): Promise<ArcBridges> => rpc("list_arc_bridges"),
  circleCctpBurn: (recipient: string, amountMicroUsd: number): Promise<CircleCctpBurnReceipt> =>
    rpc("circle_cctp_burn", { recipient, amountMicroUsd }),
  checkCctpBurn: (burnTxHash: string): Promise<CctpBurnCheck> => rpc("check_cctp_burn", { burnTxHash }),
  circleCctpMint: (burnTxHash: string, gasWallet?: CctpMintGasWallet): Promise<CircleCctpMintReceipt> =>
    rpc("circle_cctp_mint", { burnTxHash, gasWallet: gasWallet ?? null }),
  clearCctpBurn: (burnTxHash: string): Promise<void> => rpc("clear_cctp_burn", { burnTxHash }),
  getRegentsAccountState: (): Promise<RegentsAccountStatusDto> => rpc("get_regents_account_state"),
  startRegentsDeviceLink: (): Promise<PendingDeviceLinkDto> => rpc("start_regents_device_link"),
  pollRegentsDeviceLink: (): Promise<RegentsAccountPollResultDto> => rpc("poll_regents_device_link"),
  cancelRegentsDeviceLink: (): Promise<void> => rpc("cancel_regents_device_link"),
  openRegentsDeviceLinkBrowser: (): Promise<void> => rpc("open_regents_device_link_browser"),
  refreshRegentsAccount: (): Promise<RegentsAccountStatusDto> => rpc("refresh_regents_account"),
  disconnectRegentsAccount: (): Promise<RegentsAccountStatusDto> => rpc("disconnect_regents_account"),
  getPhoneCompanionStatus: (): Promise<PhoneCompanionStatusDto> => rpc("get_phone_companion_status"),
  createPhonePairingInvite: (tailscaleOrigin?: string | null): Promise<PhonePairingInviteDto> =>
    rpc("create_phone_pairing_invite", { tailscaleOrigin: tailscaleOrigin ?? null }),
  approvePhonePairing: (requestId: string): Promise<PhoneCompanionStatusDto> => rpc("approve_phone_pairing", { requestId }),
  revokePhonePairing: (): Promise<PhoneCompanionStatusDto> => rpc("revoke_phone_pairing"),
  stagePhoneGuardianVault: (passphrase: string): Promise<PhoneCompanionStatusDto> => rpc("stage_phone_guardian_vault", { passphrase }),
  clearPhoneGuardianVault: (): Promise<PhoneCompanionStatusDto> => rpc("clear_phone_guardian_vault"),
  cancelPhoneApproval: (approvalId: string): Promise<PhoneCompanionStatusDto> => rpc("cancel_phone_approval", { approvalId }),
  ackPhoneTransfer: (transferId: string): Promise<PhoneCompanionStatusDto> => rpc("ack_phone_transfer", { transferId }),
  onPhoneCompanionUpdated: (h: () => void): Promise<UnlistenFn> => onSignal("cloak://phone-companion-updated", h),
};
