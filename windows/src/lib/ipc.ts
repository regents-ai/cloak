import { Channel, invoke } from "@tauri-apps/api/core";
import type { UnlistenFn } from "@tauri-apps/api/event";
import { open, save } from "@tauri-apps/plugin-dialog";
import type * as T from "../types/cloak";
import type { ChatLink, ChatMessage, SavedChats } from "./chatHistory";
import type { CloudRoute } from "./models";
import { formatCount } from "./format";
import { isTauriRuntime, onEvent, onSignal, rpc } from "./rpc";

export { isTauriRuntime };
export { SURPLUS_DEFAULT_MODEL } from "./models";
export type TrayScreen = "chat" | "local" | "local-models" | "library" | "websites" | "voice" | "inbox" | "profile" | "projects" | "offline" | "cloud" | "zkapi" | "apps" | "activity" | "permissions" | "privateFunds" | "local-work" | "darkbloom" | "taskmarket" | "general" | "settings" | "status" | "advanced" | "feedback" | "trust-proofs" | "tour" | "updates";
export const plural = (count: number, one: string, many: string) => formatCount(count, one, many);
const RECORDING_EXT = ["m4a", "mp3", "wav", "flac", "aac", "ogg", "opus", "mp4", "mov", "m4v"];
export const isRecording = (path: string) => RECORDING_EXT.includes(path.split(".").pop()?.toLowerCase() ?? "");
const firstPicked = (v: string | string[] | null) => (typeof v === "string" ? v : Array.isArray(v) ? (v[0] ?? null) : null);
export const pickFolderDialog = async (): Promise<string | null> => isTauriRuntime() ? firstPicked(await open({ directory: true, multiple: false, title: "Select local folder or Obsidian vault" })) : null;
export const pickLocalFile = async (title: string, extensions?: string[]): Promise<string | null> => isTauriRuntime() ? firstPicked(await open({ title, multiple: false, directory: false, filters: extensions ? [{ name: title, extensions }] : undefined })) : null;
export const saveVaultDialog = async (): Promise<string | null> => { const s = isTauriRuntime() ? await save({ title: "Export Backup", defaultPath: "regents-cloak-backup.cloakvault", filters: [{ name: "Cloak Backup", extensions: ["cloakvault"] }] }) : null; return typeof s === "string" && s.length > 0 ? s : null; };
export const openVaultDialog = () => pickLocalFile("Import Backup", ["cloakvault"]);
export function triggerTextDownload(d: T.CloudActivityExportDto): void {
  const url = URL.createObjectURL(new Blob([d.content], { type: d.mimeType })), a = Object.assign(document.createElement("a"), { href: url, download: d.filename });
  document.body.appendChild(a); a.click(); document.body.removeChild(a); URL.revokeObjectURL(url);
}
export async function pickAttachmentFiles(): Promise<string[]> {
  if (!isTauriRuntime()) return [];
  const s = await open({ directory: false, multiple: true, title: "Attach files or photos", filters: [{ name: "Supported files & photos", extensions: ["txt", "md", "markdown", "json", "yaml", "yml", "toml", "csv", "log", "xml", "rs", "ts", "tsx", "js", "jsx", "py", "swift", "go", "java", "c", "cpp", "h", "pdf", "docx", "odt", "rtf", "png", "jpg", "jpeg", "webp", "gif", "bmp", ...RECORDING_EXT] }, { name: "All files", extensions: ["*"] }] });
  return typeof s === "string" ? [s] : (s ?? []);
}

const toSnake = (s: string) => s.replace(/[A-Z]/g, (c) => `_${c.toLowerCase()}`);
const r0 = <R>() => 0 as unknown as R;
const r1 = <A, R>(k: string) => k as unknown as [A, R];
const r2 = <A, B, R>(a: string, b: string) => [a, b] as unknown as [A, B, R];
const ev = <P>(name: string) => name as unknown as P;
const bind0 = <M extends Record<string, unknown>>(spec: M) => Object.fromEntries(Object.keys(spec).map((k) => [k, () => rpc(toSnake(k))])) as { [K in keyof M]: () => Promise<M[K]> };
const bind1 = <M extends Record<string, [unknown, unknown]>>(spec: M) => Object.fromEntries(Object.entries(spec).map(([k, a]) => [k, (v: unknown) => rpc(toSnake(k), { [a as unknown as string]: v })])) as { [K in keyof M]: (arg: M[K][0]) => Promise<M[K][1]> };
const bind1Null = <M extends Record<string, [unknown, unknown]>>(spec: M) => Object.fromEntries(Object.entries(spec).map(([k, a]) => [k, (v?: unknown) => rpc(toSnake(k), { [a as unknown as string]: v ?? null })])) as { [K in keyof M]: (arg?: M[K][0] | null) => Promise<M[K][1]> };
const bind2 = <M extends Record<string, [unknown, unknown, unknown]>>(spec: M) => Object.fromEntries(Object.entries(spec).map(([k, [a, b]]) => [k, (x: unknown, y: unknown) => rpc(toSnake(k), { [a as unknown as string]: x, [b as unknown as string]: y })])) as { [K in keyof M]: (a: M[K][0], b: M[K][1]) => Promise<M[K][2]> };
const bindEv = <M extends Record<string, unknown>>(spec: M) => Object.fromEntries(Object.entries(spec).map(([k, e]) => [k, (h: (p: unknown) => void) => onEvent(e as string, h)])) as { [K in keyof M]: (h: (p: M[K]) => void) => Promise<UnlistenFn> };
const bindSig = <K extends string>(spec: Record<K, string>) => Object.fromEntries(Object.entries(spec).map(([k, e]) => [k, (h: () => void) => onSignal(e as string, h)])) as Record<K, (h: () => void) => Promise<UnlistenFn>>;
const streamRpc = <TRes, TMsg>(cmd: string, request: unknown, key: string, onMsg: (m: TMsg) => void): Promise<TRes> => {
  if (!isTauriRuntime()) return rpc(cmd, { request });
  const ch = new Channel<TMsg>(); ch.onmessage = onMsg; return rpc(cmd, { request, [key]: ch });
};
type BridgeReq = { origin: T.BridgeAsset; destination: T.BridgeAsset; amountText: string; customRecipient?: string | null };

export const cloakIpc = {
  ...bind0({
    getAppState: r0<T.AppStateSnapshot>(), getNeuralPiiStatus: r0<T.NeuralPiiStatusSnapshot>(), downloadNeuralPiiModel: r0<T.NeuralPiiStatusSnapshot>(), removeNeuralPiiModel: r0<T.NeuralPiiStatusSnapshot>(),
    getOfflineVoiceStatus: r0<T.OfflineVoiceStatusDto>(), downloadOfflineVoice: r0<T.OfflineVoiceStatusDto>(), pauseOfflineVoiceDownload: r0<T.OfflineVoiceStatusDto>(), cancelOfflineVoiceDownload: r0<T.OfflineVoiceStatusDto>(), removeOfflineVoice: r0<T.OfflineVoiceStatusDto>(),
    openDoorAgain: r0<void>(), quitApp: r0<void>(), clearSpendReceipts: r0<T.AppStateSnapshot>(), revealLedgerBackup: r0<void>(), resetSpendLedger: r0<T.AppStateSnapshot>(), restoreDefaults: r0<T.AppStateSnapshot>(), acknowledgeCorruptConfig: r0<T.AppStateSnapshot>(),
    smartPrivateSuggestions: r0<T.SmartPrivateSuggestionDto[]>(), detectCodingTools: r0<T.DetectedCodingTool[]>(), testDoorConnection: r0<T.DoorConnectionCheck>(),
    listConnectedApps: r0<T.ConnectedAppDto[]>(), getPinnedApps: r0<T.PinnedAppDto[]>(), listRecentActivity: r0<T.ActivityEntryDto[]>(),
    ranAgentChats: r0<string[]>(), readChats: r0<SavedChats>(), prepareForUpdate: r0<void>(), toggleQuickBar: r0<void>(), toggleCommandWheel: r0<void>(), previewTripwireHud: r0<void>(),
    discoverLocalServers: r0<T.DiscoveredLocalServerDto[]>(), listRagFolders: r0<T.RagFolderDto[]>(), getRagIndexSize: r0<T.RagIndexSize>(), clearRagIndex: r0<T.RagIndexSize>(),
    getProviderCredentialsStatus: r0<T.ProviderCredentialsStatusDto>(), listProviderDefinitions: r0<T.ProviderDefinitionDto[]>(), getProviderPrivacyTaxonomy: r0<T.EvaluatedPrivacyTaxonomyDto>(), testVeniceConnection: r0<T.VeniceConnectionCheckDto>(), listVaultWallets: r0<T.VaultWalletDto[]>(),
    getWalletBalances: r0<T.ChainBalanceSummaryDto>(), listBridgeTransfers: r0<T.BridgeTransferRecordDto[]>(), listGgufCatalog: r0<T.GgufCatalogSnapshotDto>(),
    getLocalModelsEnhanced: r0<T.LocalModelsEnhancedDto>(), checkLocalModelUpdates: r0<T.ModelUpdateInfoDto[]>(), resolveModelMatrix: r0<T.MachineMatrixResolutionDto>(), openUserModelOverrides: r0<T.UserModelOverridesReportDto>(),
    listPinnedModelArtifacts: r0<T.PinnedArtifactStoreDto>(),
    getPlatformIsolationPosture: r0<T.PlatformIsolationPostureDto>(),
    getKvCacheStatus: r0<T.EncryptedKvCacheStatusDto>(), shredKvCache: r0<{ shreddedCount: number; status: T.EncryptedKvCacheStatusDto }>(), getRewordingModel: r0<T.RewordingModelDto>(), downloadRewordingModel: r0<T.RewordingModelDto>(),
    getManagedLlamaStatus: r0<T.ManagedLlamaStatusDto>(), stopManagedLlama: r0<T.ManagedLlamaStatusDto>(), startedCommands: r0<string[][]>(), readMemory: r0<T.MemoryDto>(),
    getPhase3RuntimeStatus: r0<T.Phase3RuntimeStatusDto>(), startTorDaemon: r0<T.Phase3RuntimeStatusDto>(), stopTorDaemon: r0<T.Phase3RuntimeStatusDto>(), startZkapiVm: r0<T.Phase3RuntimeStatusDto>(), stopZkapiVm: r0<T.Phase3RuntimeStatusDto>(),
    getCoverLog: r0<T.CoverEntry[]>(), getOfflineData: r0<T.OfflineDatasetDto[]>(), readSessionLog: r0<string[]>(), getLaunchAtLogin: r0<boolean>(),
    getTrustProofsSnapshot: r0<T.TrustProofsSnapshotDto>(), exportTrustReceiptBundle: r0<{ fileName: string; bundleSha256: string; entryCount: number } | null>(), verifyTrustReceiptFile: r0<T.VerifyReceiptBundleResultDto | null>(), sendExpiryTestAlert: r0<{ ok: boolean; message: string }>(),
    listVoiceNotes: r0<T.VoiceNoteDto[]>(), listNearTraces: r0<T.NearTracesSnapshotDto>(), openNearTracesFolder: r0<void>(), scrubClipboardSecrets: r0<{ scrubbedCount: number }>(), clearClipboard: r0<void>(),
    readLocalMemory: r0<T.LocalMemorySnapshotDto>(), importHermesMemory: r0<T.LocalMemorySnapshotDto>(), openLocalMemoryFolder: r0<void>(), checkLatestCrash: r0<T.CrashNoticeDto | null>(),
    generateDiagnosticReport: r0<T.DiagnosticReportDto>(), readLicenseNotices: r0<string>(), estimateZkapiWithdrawalFee: r0<T.ZkApiWithdrawalFee>(), quoteZkapiWithdrawal: r0<T.ZkApiQuote>(),
    getVeniceCreditBalance: r0<T.VeniceCreditBalanceDto>(), withdrawBoundlessChannel: r0<{ step: "requested" | "withdrawn"; transaction: string }>(), listArcBridges: r0<T.ArcBridges>(),
    getRegentsAccountState: r0<T.RegentsAccountStatusDto>(), startRegentsDeviceLink: r0<T.PendingDeviceLinkDto>(),
    pollRegentsDeviceLink: r0<{ poll: { state: "pending"; expiresAtUnix: number } | { state: "approved"; deviceId: string; account: NonNullable<T.RegentsAccountStatusDto["account"]> } | { state: "denied" } | { state: "expired" } | { state: "consumed" }; status: T.RegentsAccountStatusDto }>(),
    cancelRegentsDeviceLink: r0<void>(), openRegentsDeviceLinkBrowser: r0<void>(), refreshRegentsAccount: r0<T.RegentsAccountStatusDto>(), disconnectRegentsAccount: r0<T.RegentsAccountStatusDto>(),
    revokePhonePairing: r0<T.PhoneCompanionStatusDto>(), clearPhoneGuardianVault: r0<T.PhoneCompanionStatusDto>(), listMeshPeers: r0<T.MeshPeerConfigDto[]>(),
    listSurplusProviders: r0<T.SurplusProviderCatalog>(), surplusPermit2Status: r0<T.SurplusPermit2Status>(), listPrivateInbox: r0<T.PrivateInboxItem[]>(), getAiProfile: r0<T.AiProfileData>(),
    listKnowledgeSnapshots: r0<T.KnowledgeSnapshotMeta[]>(), runSecretFirewallDemo: r0<T.SecretFirewallDemoResult>(), listPermissionGrants: r0<T.PermissionGrant[]>(),
    listPermissionAudit: r0<T.PermissionAuditEntry[]>(), getActivePermissionPrompt: r0<T.ContextPermissionPrompt | null>(), previewPermissionHud: r0<T.ContextPermissionPrompt>(), getNetworkTelemetry: r0<T.NetworkTelemetrySnapshotDto>(),
  }),
  ...bind1({
    updateSettings: r1<T.AppSettingsPatch, T.AppStateSnapshot>("patch"), setSecurityProfile: r1<T.SecurityProfile, T.AppStateSnapshot>("profile"),
    applyFirewallPreset: r1<T.FirewallPreset, T.AppStateSnapshot>("preset"), updateFirewallRule: r1<T.FirewallRulePatch, T.AppStateSnapshot>("patch"),
    updateSpendPolicy: r1<T.SpendPolicyPatch, T.AppStateSnapshot>("patch"), setDoorPort: r1<number, T.AppStateSnapshot>("port"), synthesizeSpeech: r1<string, ArrayBuffer>("text"),
    wireCodingTool: r1<string, T.WireOutcome>("toolId"), unwireCodingTool: r1<string, boolean>("toolId"), wireToolContextMcp: r1<string, T.ContextMcpWireOutcome>("toolId"), unwireToolContextMcp: r1<string, boolean>("toolId"), createConnectedApp: r1<string, T.CreatedAppResponse>("name"),
    removeConnectedApp: r1<string, boolean>("appId"), reviewChatTurn: r1<T.ChatTurnRequest, T.ChatTurnReview>("request"), readChatAttachment: r1<string, T.ChatAttachment>("path"),
    stopChatTurn: r1<string, void>("turnId"), stopAgentTask: r1<string, void>("chatId"), openChatWithDraft: r1<string, void>("text"),
    openMainWindow: r1<TrayScreen, void>("screen"), openNewChat: r1<T.DoorRoute, void>("route"), addRagFolder: r1<string, T.RagFolderDto>("path"),
    removeRagFolder: r1<string, boolean>("folderId"), reindexRagFolder: r1<string, T.RagFolderDto>("folderId"),
    setNearApiKey: r1<string | null, T.ProviderCredentialsStatusDto>("apiKey"), setVeniceApiKey: r1<string | null, T.ProviderCredentialsStatusDto>("apiKey"),
    setSurplusApiKey: r1<string | null, T.ProviderCredentialsStatusDto>("apiKey"), listProviderModels: r1<CloudRoute, unknown>("route"),
    quoteChainBridge: r1<BridgeReq, T.BridgeQuoteDto>("request"), executeChainBridge: r1<BridgeReq & { requestId: string }, T.BridgeTransferRecordDto>("request"),
    refreshBridgeTransferStatus: r1<string, T.BridgeTransferRecordDto>("requestId"), togglePinLocalModel: r1<string, string[]>("modelId"), refreshModelMatrix: r1<string[], T.ModelMatrixRefreshResultDto>("knownModelIds"),
    inspectLocalGguf: r1<string, T.ModelArtifactDto>("path"), pinModelArtifact: r1<T.ModelArtifactDto, T.PinnedArtifactStoreDto>("artifact"),
    removePinnedModelArtifact: r1<string, T.PinnedArtifactStoreDto>("artifactId"), setActivePinnedModelArtifact: r1<string | null, T.PinnedArtifactStoreDto>("artifactId"),
    exportModelRecipeBundle: r1<string, string>("artifactId"), importModelRecipeBundle: r1<string, T.PinnedArtifactStoreDto>("recipeJson"),
    buildOwnedDeviceScope: r1<string[], T.OwnedDeviceScopeDto>("selectedDeviceIds"),
    setKvCachePersistent: r1<boolean, T.EncryptedKvCacheStatusDto>("persistent"), downloadGgufModel: r1<string, T.GgufModelStatusDto>("modelId"),
    downloadUnfilteredAdapter: r1<string, T.UnfilteredAdapterDto>("modelId"), pauseGgufDownload: r1<string, boolean>("modelId"), cancelGgufDownload: r1<string, boolean>("modelId"),
    deleteGgufModel: r1<string, boolean>("modelId"), showGgufModel: r1<string, void>("modelId"), cancelReword: r1<string, void>("rewordId"),
    startManagedLlama: r1<string, T.ManagedLlamaStatusDto>("modelId"), clearCoverLog: r1<"lastHour" | "all", T.CoverEntry[]>("which"),
    cancelOfflineData: r1<string, T.OfflineDatasetDto[]>("datasetId"), removeOfflineData: r1<string, T.OfflineDatasetDto[]>("datasetId"),
    openOfflineDataFolder: r1<string, void>("datasetId"), setLaunchAtLogin: r1<boolean, boolean>("on"),
    summarizeVoiceNote: r1<string, T.VoiceNoteDto>("id"), deleteVoiceNote: r1<string, void>("id"),
    upsertProjectProfile: r1<Omit<T.ProjectProfileDto, "id" | "createdAt" | "updatedAt"> & { id?: string | null }, T.AppStateSnapshot>("input"),
    deleteProjectProfile: r1<string, T.AppStateSnapshot>("projectId"), setActiveProjectProfile: r1<string | null, T.AppStateSnapshot>("projectId"),
    removeNearTrace: r1<string, T.NearTracesSnapshotDto>("chatId"), scrubFeedbackSecrets: r1<string, { scrubbed: string; count: number }>("text"),
    revealWalletPrivateKey: r1<string, { walletId: string; address: string; privateKeyHex: string } | null>("walletId"), quoteZkapiDeposit: r1<number, T.ZkApiQuote>("microUsd"),
    getVeniceOnchainHoldings: r1<string, T.VeniceOnChainHoldingsDto>("address"),
    closeBoundlessChannel: r1<string, void>("model"), circleGatewayDeposit: r1<number, { depositTxHash: string; amount: string }>("amountMicroUsd"),
    circleGatewayStatus: r1<string, { transferId: string; status: string; mintTxHash: string | null }>("transferId"), checkCctpBurn: r1<string, { status: string; ready: boolean; alreadyMinted?: boolean }>("burnTxHash"), clearCctpBurn: r1<string, void>("burnTxHash"),
    approvePhonePairing: r1<string, T.PhoneCompanionStatusDto>("requestId"), stagePhoneGuardianVault: r1<string, T.PhoneCompanionStatusDto>("passphrase"),
    cancelPhoneApproval: r1<string, T.PhoneCompanionStatusDto>("approvalId"), ackPhoneTransfer: r1<string, T.PhoneCompanionStatusDto>("transferId"),
    pairMeshPeer: r1<T.MeshPeerConfigDto, T.MeshPeerConfigDto>("peer"), unpairMeshPeer: r1<string, boolean>("peerId"),
    surplusPermit2Approve: r1<number, string>("amountMicroUsd"), addPrivateInboxFile: r1<string, T.PrivateInboxItem>("path"), deletePrivateInboxItem: r1<string, void>("id"),
    approveAiProfileEntry: r1<string, T.AiProfileEntry>("id"), deleteAiProfileEntry: r1<string, void>("id"), importAiProfileFile: r1<string, T.AiProfileEntry[]>("path"),
    exportAiProfile: r1<"markdown" | "json", T.CloudActivityExportDto>("format"), rollbackKnowledgeSnapshot: r1<string, T.KnowledgeSnapshotMeta>("snapshotId"),
    revokeContextPermission: r1<string, boolean>("grantId"),
    submitCloakFeedback: r1<{ kind: "feedback" | "bug_report" | "screenshot"; message: string; appVersion: string; activeView?: string | null; images: { name: string; base64Data: string; isCurrentScreen?: boolean }[] }, { ok: boolean; id: string; riskLevel: string; attachmentCount: number; secretsRedacted: boolean; message: string }>("input"),
  }),
  ...bind1Null({ createPhonePairingInvite: r1<string, T.PhonePairingInviteDto>("tailscaleOrigin"), probeSurplusRoute: r1<string, T.SurplusRouteProbeResult>("model"), listUnifiedActivity: r1<string, T.UnifiedActivityEntryDto[]>("sourceFilter") }),
  ...bind2({
    setProviderApiKey: r2<string, string | null, T.ProviderCredentialsStatusDto>("providerId", "apiKey"),
    setChatModel: r2<CloudRoute, string, T.AppStateSnapshot>("route", "model"), setAppPinned: r2<string, boolean, void>("appId", "pinned"),
    setAppPaused: r2<string, boolean, void>("appId", "paused"), setAppRules: r2<string, T.AppRulesDto, void>("appId", "rules"),
    scrubPreview: r2<string, boolean, T.ScrubPreviewResult>("text", "maskEntities"), saveChatMessage: r2<string, ChatMessage, void>("chat", "message"),
    resolveTripwireDecision: r2<string, T.TripwireDecision, void>("promptId", "decision"), createLocalWallet: r2<T.VaultWalletKind, string, T.VaultWalletDto>("kind", "label"),
    exportCloakvault: r2<string, string, T.VaultExportResultDto>("passphrase", "destinationPath"), inspectCloakvault: r2<string, string, T.VaultInspectResultDto>("sourcePath", "passphrase"),
    importCloakvault: r2<string, string, T.VaultImportResultDto>("sourcePath", "passphrase"), rewordTexts: r2<string, string[], T.RewordOutcomeDto>("rewordId", "texts"),
    setOfflineDataLevel: r2<string, number, T.OfflineDatasetDto[]>("datasetId", "level"), downloadOfflineData: r2<string, number, T.OfflineDatasetDto[]>("datasetId", "level"),
    setNearShareTraces: r2<boolean, boolean, T.NearTracesSnapshotDto>("enabled", "deleteFiles"), saveLocalMemory: r2<string, string, T.LocalMemorySnapshotDto>("userMd", "memoryMd"),
    quoteZkapiSendEth: r2<string, string, T.ZkApiQuote>("destination", "amountWei"),
    approveZkapiQuote: r2<T.ZkApiRoute, string, { outcome: "sent"; transaction: string | null } | { outcome: "stopped"; message: string; stale: boolean }>("route", "quoteId"),
    getCloudSpendSummary: r2<string, string, T.CloudSpendSummaryDto>("timeframe", "provider"), sendArcUsdc: r2<string, number, { txHash: string; blockNumber: number | null; from: string; to: string; amount: string }>("to", "amountMicroUsd"),
    circleGatewayEstimate: r2<string, number, { baseFeeUSDC: string; forwardingFeeUSDC: string | null; totalFeeUSDC: string; maxFeeMicros: number }>("recipient", "amountMicroUsd"),
    circleCctpBurn: r2<string, number, { burnTxHash: string; recipient: string; amount: string; confirmed?: boolean | null }>("recipient", "amountMicroUsd"),
    setPrivateInboxStatus: r2<string, T.PrivateInboxStatus, T.PrivateInboxItem>("id", "status"), addAiProfileEntry: r2<T.AiProfileCategory, string, T.AiProfileEntry>("category", "text"),
    toggleAiProfileCategory: r2<T.AiProfileCategory, boolean, T.AiProfileData>("category", "enabled"), respondPermissionPrompt: r2<string, T.ContextPermissionDecision, void>("promptId", "decision"),
  }),
  ...bindEv({
    onVoiceDownloadProgress: ev<T.OfflineVoiceStatusDto>("cloak://voice-download-progress"), onModelDownloadProgress: ev<T.ModelDownloadProgressEvent>("cloak://model-download-progress"),
    onStateChanged: ev<T.AppStateSnapshot>("cloak://state-changed"), onChatOutgoing: ev<T.SentRequest>("cloak://chat-outgoing"), onChatCompose: ev<string>("cloak://chat-compose"),
    onChatNew: ev<T.DoorRoute>("cloak://chat-new"), onOpenScreen: ev<TrayScreen>("cloak://open-screen"), onOfflineDataChanged: ev<T.OfflineDatasetDto[]>("cloak://offline-data-changed"),
    onCommandWheelOpened: ev<{ holdMode: boolean }>("cloak://commandwheel-opened"), onTripwirePrompt: ev<T.TripwirePromptEvent>("cloak://tripwire-prompt"),
    onClipboardSecretDetected: ev<T.ClipboardSecretAlertDto>("cloak://clipboard-secret-detected"), onPermissionPrompt: ev<T.ContextPermissionPrompt>("cloak://permission-prompt"),
    onNetworkTelemetry: ev<T.NetworkTelemetrySnapshotDto>("cloak://network-telemetry"),
  }),
  ...bindSig({
    onAppsChanged: "cloak://apps-changed", onActivityChanged: "cloak://activity-changed", onTorChanged: "cloak://tor-changed", onCoverLogChanged: "cloak://cover-log-changed",
    onQuickBarHidden: "cloak://quickbar-hidden", onCommandWheelReleased: "cloak://commandwheel-released", onCommandWheelHidden: "cloak://commandwheel-hidden", onPhoneCompanionUpdated: "cloak://phone-companion-updated",
  }),
  startOpenRouterPkce: (callbackPort: number): Promise<T.OpenRouterPkceDto> => rpc("start_openrouter_pkce", { callbackPort }),
  probeConnectedApp: (appId?: string | null, toolId?: string | null): Promise<T.DoorConnectionCheck> => rpc("probe_connected_app", { appId: appId ?? null, toolId: toolId ?? null }),
  setDefaultRoute: (route: T.DoorRoute, smartAutoFailover?: boolean): Promise<T.AppStateSnapshot> => rpc("set_default_route", { route, smartAutoFailover }),
  setPinnedAppCloud: (appId: string, cloud: boolean, provider: T.DoorRoute | null): Promise<void> => rpc("set_pinned_app_cloud", { appId, cloud, provider }),
  readClipboardText: (): Promise<string | null> => (isTauriRuntime() ? invoke<string>("plugin:clipboard-manager|read_text") : navigator.clipboard.readText()).catch(() => null),
  sendChatTurn: (req: T.ChatTurnRequest, onReply: (p: string) => void): Promise<T.ChatTurnResponse> => streamRpc("send_chat_turn", req, "onReply", onReply),
  startAgentTask: (req: { chatId: string; route: "zkapi" | "tempo" | "venice"; model: string; task: string }, onUpdate: (u: { kind: "step"; step: T.AgentStep } | { kind: "reworded"; text: string }) => void): Promise<T.AgentTaskEnd> => streamRpc("start_agent_task", req, "onUpdate", onUpdate),
  exportChatReceipt: (request: T.SentRequest, signature: T.NearSignature | null, restoredCount?: number | null): Promise<string | null> => rpc("export_chat_receipt", { request, signature, restoredCount: restoredCount ?? null }),
  createChat: (id: string, created: number, continuedFrom: ChatLink | null): Promise<boolean> => rpc("create_chat", { id, created, continuedFrom }),
  deleteChat: (id: string, turnIds?: string[]): Promise<void> => rpc("delete_chat", { id, turnIds: turnIds ?? null }),
  setChatSaving: (saving: boolean, turnIds?: string[]): Promise<void> => rpc("set_chat_saving", { saving, turnIds: turnIds ?? null }),
  setLocalServer: (baseUrl: string | null, model?: string): Promise<T.AppStateSnapshot> => rpc("set_local_server", { baseUrl, model }),
  searchRag: (query: string, limit?: number): Promise<T.RagHitDto[]> => rpc("search_rag", { query, limit }),
  verifyNearTee: (model?: string): Promise<T.NearAttestationResultDto> => rpc("verify_near_tee", { model }),
  verifyPhala: (): Promise<T.PhalaCheckResultDto> => rpc("verify_phala"),
  transcribeVoiceWav: (wavBytes: Uint8Array): Promise<string> => (isTauriRuntime() ? invoke("transcribe_voice_wav", wavBytes) : rpc("transcribe_voice_wav")),
  saveVoiceTranscript: (input: Omit<T.VoiceNoteDto, "created" | "localSummary" | "actionItems" | "modelUsed">): Promise<T.VoiceNoteDto> => rpc("save_voice_transcript", { ...input }),
  exportNearTrace: (chatId: string, model: string, createdMs: number, turns: T.NearTraceTurnInput[]): Promise<T.NearTracesSnapshotDto> => rpc("export_near_trace", { chatId, model, createdMs, turns }),
  copyPrivateKey: (privateKeyHex: string): Promise<void> => (isTauriRuntime() ? invoke("copy_private_key", { privateKeyHex }) : navigator.clipboard.writeText(privateKeyHex)),
  getZkapiWalletStatus: (retry = false): Promise<T.ZkApiWalletStatusDto> => rpc("get_zkapi_wallet_status", { retry }),
  topUpVeniceCredit: (amountMicroUsd: number, beforeUsdcMicroUsd?: number | null, beforeCreditMicroUsd?: number | null): Promise<{ outcome: "added"; credited: number; balance: number } | { outcome: "stopped"; message: string; uncertain: boolean }> => rpc("top_up_venice_credit", { amountMicroUsd, beforeUsdcMicroUsd: beforeUsdcMicroUsd ?? null, beforeCreditMicroUsd: beforeCreditMicroUsd ?? null }),
  exportCloudSpendReport: (format: "csv" | "json", timeframe: string, provider: string): Promise<{ fileName: string; entryCount: number; format: "csv" | "json" } | null> => rpc("export_cloud_spend_report", { format, timeframe, provider }),
  circleGatewayTransfer: (recipient: string, amountMicroUsd: number, maxFeeMicroUsd: number): Promise<{ transferId: string | null; attestation: string | null; totalFeeUSDC: string | null; mintTxHash: string | null; amount: string }> => rpc("circle_gateway_transfer", { recipient, amountMicroUsd, maxFeeMicroUsd }),
  circleCctpMint: (burnTxHash: string, gasWallet?: "venice" | "surplus" | "arc"): Promise<{ mintTxHash: string; alreadyMinted?: boolean | null }> => rpc("circle_cctp_mint", { burnTxHash, gasWallet: gasWallet ?? null }),
  getPhoneCompanionStatus: (syncWallets = false): Promise<T.PhoneCompanionStatusDto> => rpc("get_phone_companion_status", { syncWallets }),
  addPrivateInboxItem: (title: string | null, content: string, source: T.PrivateInboxItem["source"], sourceLabel: string | null = null): Promise<T.PrivateInboxItem> => rpc("add_private_inbox_item", { title, content, source, sourceLabel }),
  promoteInboxItem: (id: string, target: "ai_profile" | "memory" | "library", category?: T.AiProfileCategory, folderId?: string | null): Promise<T.PrivateInboxItem> => rpc("promote_inbox_item", { id, target, category: category ?? null, folderId: folderId ?? null }),
  captureKnowledgeSnapshot: (kind: T.KnowledgeSnapshotKind, label?: string | null): Promise<T.KnowledgeSnapshotMeta> => rpc("capture_knowledge_snapshot", { kind, label: label ?? null }),
  grantContextPermission: (appId: string, scope: T.ContextPermissionScope, duration: T.PermissionDuration, allowedProfileCategories: T.AiProfileCategory[] = [], _appName = "Connected App", allowedOutputFolder: string | null = null, inferenceBudgetMicroUsd: number | null = null): Promise<T.PermissionGrant> => rpc("grant_context_permission", { appId, scope, duration, allowedProfileCategories, allowedOutputFolder, inferenceBudgetMicroUsd }),
  taskmarketAction: <TRes = unknown>(action: string, params: Record<string, unknown> = {}): Promise<TRes> => rpc("taskmarket_action", { action, params }),
  windowReady: (label: string): Promise<void> => rpc<void>("window_ready", { label }, () => undefined).catch(() => {}),
  getActiveTripwirePrompt: (): Promise<T.TripwirePromptEvent | null> => rpc<T.TripwirePromptEvent | null>("get_active_tripwire_prompt", undefined, () => null).catch(() => null),
  hideUtilityWindow: (label: string): Promise<void> => rpc<void>("hide_utility_window", { label }, () => undefined).catch(async () => {
    if (isTauriRuntime()) { const { getCurrentWindow } = await import("@tauri-apps/api/window"); await getCurrentWindow().hide().catch(() => {}); }
  }),
  inspectHfGgufRepo: (repoRef: string, preferredFile?: string | null): Promise<T.HfRepoInspectionDto> => rpc("inspect_hf_gguf_repo", { repoRef, preferredFile: preferredFile ?? null }),
  searchHfGgufRepos: (query: string, limit = 8): Promise<T.HfSearchResponseDto> => rpc("search_hf_gguf_repos", { query, limit }),
  installHfModelArtifact: (artifact: T.ModelArtifactDto, files: T.ModelFileSpecDto[]): Promise<T.PinnedArtifactStoreDto> => rpc("install_hf_model_artifact", { artifact, files }),
  getModelShareStatus: (): Promise<T.ModelShareStatusDto> => rpc("get_model_share_status"),
  showModelShareInstall: (installId: string): Promise<void> => rpc("show_model_share_install", { installId }),
  inspectLocalTorrent: (input: string): Promise<T.LocalTorrentInspectDto> => rpc("inspect_local_torrent", { input }),
  browseOpenFaceCatalog: (opts: { mirrorUrl?: string | null; query?: string; health?: string | null; maxSizeBytes?: number | null; safeOnly?: boolean } = {}): Promise<T.OpenFaceBrowseResponseDto> =>
    rpc("browse_openface_catalog", { mirrorUrl: opts.mirrorUrl ?? null, query: opts.query ?? "", health: opts.health ?? null, maxSizeBytes: opts.maxSizeBytes ?? null, safeOnly: Boolean(opts.safeOnly) }),
  startOpenFaceDownload: (opts: { mirrorUrl?: string | null; repoType?: string; repoId: string; useP2p: boolean; allowDht?: boolean; explicitP2pConsent: boolean }): Promise<T.LiveModelShareTransferDto> =>
    rpc("start_openface_download", { mirrorUrl: opts.mirrorUrl ?? null, repoType: opts.repoType ?? "model", repoId: opts.repoId, useP2p: opts.useP2p, allowDht: opts.allowDht ?? true, explicitP2pConsent: opts.explicitP2pConsent }),
  startModelShareSeed: (opts: { installId: string; uploadCapBps?: number | null; allowDht?: boolean; explicitSeedConsent: boolean }): Promise<T.LiveModelShareTransferDto> =>
    rpc("start_model_share_seed", { installId: opts.installId, uploadCapBps: opts.uploadCapBps ?? null, allowDht: opts.allowDht ?? true, explicitSeedConsent: opts.explicitSeedConsent }),
  stopModelShare: (id?: string | null): Promise<{ stopped: number }> => rpc("stop_model_share", { id: id ?? null }),
  runLocalModelSmokeCheck: (baseUrl: string, modelId: string, artifactId: string, runJsonFixture = true): Promise<T.EvaluationRunDto> => rpc("run_local_model_smoke_check", { baseUrl, modelId, artifactId, runJsonFixture }),
  runLocalModelExtendedEval: (baseUrl: string, modelId: string, artifactId: string): Promise<T.ExtendedEvalSummaryDto> => rpc("run_local_model_extended_eval", { baseUrl, modelId, artifactId }),
  compareLocalModelProfiles: (prompt: string, baselineArtifactId: string, baselineBaseUrl: string, baselineModelId: string, candidateArtifactId: string, candidateBaseUrl: string, candidateModelId: string): Promise<T.ProfileComparisonReportDto> => rpc("compare_local_model_profiles", { prompt, baselineArtifactId, baselineBaseUrl, baselineModelId, candidateArtifactId, candidateBaseUrl, candidateModelId }),
  checkLocalOfflineReadiness: (workflowName: string, requiresRagFolders = false, requiresOfflineDataset = false): Promise<T.OfflineReadinessReportDto> => rpc("check_local_offline_readiness", { workflowName, requiresRagFolders, requiresOfflineDataset }),
  getHermesStatus: (): Promise<T.HermesInstallationStatusDto> => rpc("get_hermes_status"),
  wireHermesPrivacy: (options?: T.HermesWireOptionsDto): Promise<T.HermesWireOutcomeDto> => rpc("wire_hermes_privacy", { options: options ?? null }),
  unwireHermesPrivacy: (profileName?: string | null): Promise<boolean> => rpc("unwire_hermes_privacy", { profileName: profileName ?? null }),
  auditHermesCloudMigration: (profileName?: string | null): Promise<T.HermesCloudAuditReportDto> => rpc("audit_hermes_cloud_migration", { profileName: profileName ?? null }),
  exportHermesCloudBundle: (profileName?: string | null, maskPii = true): Promise<T.HermesCloudBundleExportDto> => rpc("export_hermes_cloud_bundle", { profileName: profileName ?? null, maskPii }),
  getHermesRemoteMcpStatus: (): Promise<T.HermesRemoteMcpStatusDto> => rpc("get_hermes_remote_mcp_status"),
  createHermesRemoteMcpLease: (opts: { label?: string; ttlMinutes?: number; allowContextRead?: boolean; allowMemory?: boolean; allowWriteDraft?: boolean; allowTaskmarketRead?: boolean; allowTaskmarketPropose?: boolean }): Promise<T.HermesRemoteMcpCreateOutcomeDto> => rpc("create_hermes_remote_mcp_lease", opts),
  revokeHermesRemoteMcpLease: (leaseId?: string | null): Promise<number> => rpc("revoke_hermes_remote_mcp_lease", { leaseId: leaseId ?? null }),
  orbioAction: <TRes = unknown>(action: string, params: Record<string, unknown> = {}): Promise<TRes> => rpc("orbio_action", { action, params }),
  opengradientAction: <TRes = unknown>(action: string, params: Record<string, unknown> = {}): Promise<TRes> => rpc("opengradient_action", { action, params }),
  secretsBrokerAction: <TRes = T.SecretsBrokerSnapshotDto>(action: string, params: Record<string, unknown> = {}): Promise<TRes> => rpc("secrets_broker_action", { action, params }),
};
