import { Channel, invoke } from "@tauri-apps/api/core";
import { emitTo, type UnlistenFn } from "@tauri-apps/api/event";
import { open, save } from "@tauri-apps/plugin-dialog";
import type * as T from "../types/cloak";
import type { AntscanMarketplaceDto, AntseedBuyerProbeDto, AntseedVerifierStatusDto } from "./antseed";
import type { ChatLink, ChatMessage, SavedChats } from "./chatHistory";
import type { CloudRoute } from "./models";
import type { RegentsSlug, ScreenRouteId } from "./navigation";
import type { ScienceLocalEnvDto } from "./science";
import { emitDevTauriEvent, isTauriRuntime, onEvent, onSignal, r0, r1, r2, bind0With, bind1With, rpc } from "./rpc";

export { isTauriRuntime };
export { formatCount as plural } from "./format";
export type TrayScreen = ScreenRouteId | `regents:${RegentsSlug}`;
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
export async function pickVisaFiles(): Promise<string[]> {
  if (!isTauriRuntime()) return [];
  const picked = await open({
    directory: false,
    multiple: true,
    title: "Select files for Visa draft",
  });
  return typeof picked === "string" ? [picked] : (picked ?? []);
}

const toSnake = (s: string) => s.replace(/[A-Z]/g, (c) => `_${c.toLowerCase()}`);
const ev = <P>(name: string) => name as unknown as P;
const bind0 = <M extends Record<string, unknown>>(spec: M) => bind0With(spec, (k) => rpc(toSnake(k)));
const bind1 = <M extends Record<string, [unknown, unknown]>>(spec: M) => bind1With(spec, (k, a, v) => rpc(toSnake(k), { [a!]: v }));
const bind1Null = <M extends Record<string, [unknown, unknown]>>(spec: M) => Object.fromEntries(Object.entries(spec).map(([k, a]) => [k, (v?: unknown) => rpc(toSnake(k), { [a as unknown as string]: v ?? null })])) as { [K in keyof M]: (arg?: M[K][0] | null) => Promise<M[K][1]> };
const bind2 = <M extends Record<string, [unknown, unknown, unknown]>>(spec: M) => Object.fromEntries(Object.entries(spec).map(([k, [a, b]]) => [k, (x: unknown, y: unknown) => rpc(toSnake(k), { [a as unknown as string]: x, [b as unknown as string]: y })])) as { [K in keyof M]: (a: M[K][0], b: M[K][1]) => Promise<M[K][2]> };
const bindEv = <M extends Record<string, unknown>>(spec: M) => Object.fromEntries(Object.entries(spec).map(([k, e]) => [k, (h: (p: unknown) => void) => onEvent(e as string, h)])) as { [K in keyof M]: (h: (p: M[K]) => void) => Promise<UnlistenFn> };
const bindSig = <K extends string>(spec: Record<K, string>) => Object.fromEntries(Object.entries(spec).map(([k, e]) => [k, (h: () => void) => onSignal(e as string, h)])) as Record<K, (h: () => void) => Promise<UnlistenFn>>;
const actionRpc = <TDef = unknown>(cmd: string) => <TRes = TDef>(action: string, params: Record<string, unknown> = {}): Promise<TRes> => rpc(cmd, { action, params });
const bindOpts = <TReq extends Record<string, unknown>, TRes>(cmd: string, defaults: Record<string, unknown> = {}) =>
  (opts: TReq = {} as TReq): Promise<TRes> => {
    const payload: Record<string, unknown> = { ...defaults };
    for (const [k, v] of Object.entries(opts)) payload[k] = v === undefined ? (k in defaults ? defaults[k] : null) : v;
    return rpc(cmd, payload);
  };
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
    getProviderCredentialsStatus: r0<T.ProviderCredentialsStatusDto>(), retryUnlockCredentials: r0<T.AppStateSnapshot>(), listProviderDefinitions: r0<T.ProviderDefinitionDto[]>(), getProviderPrivacyTaxonomy: r0<T.EvaluatedPrivacyTaxonomyDto>(), testVeniceConnection: r0<T.VeniceConnectionCheckDto>(), listVaultWallets: r0<T.VaultWalletDto[]>(),
    getWalletBalances: r0<T.ChainBalanceSummaryDto>(), listBridgeTransfers: r0<T.BridgeTransferRecordDto[]>(), listGgufCatalog: r0<T.GgufCatalogSnapshotDto>(),
    getLocalModelsEnhanced: r0<T.LocalModelsEnhancedDto>(), checkLocalModelUpdates: r0<T.ModelUpdateInfoDto[]>(), openUserModelOverrides: r0<T.UserModelOverridesReportDto>(),
    listPinnedModelArtifacts: r0<T.PinnedArtifactStoreDto>(), verifyPhala: r0<T.PhalaCheckResultDto>(), getModelShareStatus: r0<T.ModelShareStatusDto>(), listCrossSeedRoots: r0<T.DiscoveredModelRootDto[]>(),
    getHermesStatus: r0<T.HermesInstallationStatusDto>(), getHermesRemoteMcpStatus: r0<T.HermesRemoteMcpStatusDto>(),
    fetchAntscanMarketplace: r0<AntscanMarketplaceDto>(),
    probeAntseedBuyer: r0<AntseedBuyerProbeDto>(),
    inspectAntseedVerifier: r0<AntseedVerifierStatusDto>(),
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
    listRegentsTechtreeOrders: r0<T.RegentsTechtreeOrderDto[]>(),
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
    repairAntseedVerifier: r1<string, AntseedVerifierStatusDto>("expectedPin"),
    removeRagFolder: r1<string, boolean>("folderId"), reindexRagFolder: r1<string, T.RagFolderDto>("folderId"),
    setNearApiKey: r1<string | null, T.ProviderCredentialsStatusDto>("apiKey"), setVeniceApiKey: r1<string | null, T.ProviderCredentialsStatusDto>("apiKey"),
    setSurplusApiKey: r1<string | null, T.ProviderCredentialsStatusDto>("apiKey"), listProviderModels: r1<CloudRoute, unknown>("route"),
    quoteChainBridge: r1<BridgeReq, T.BridgeQuoteDto>("request"), executeChainBridge: r1<BridgeReq & { requestId: string }, T.BridgeTransferRecordDto>("request"),
    refreshBridgeTransferStatus: r1<string, T.BridgeTransferRecordDto>("requestId"), togglePinLocalModel: r1<string, string[]>("modelId"), refreshModelMatrix: r1<string[], T.ModelMatrixRefreshResultDto>("knownModelIds"),
    inspectLocalGguf: r1<string, T.ModelArtifactDto>("path"), pinModelArtifact: r1<T.ModelArtifactDto, T.PinnedArtifactStoreDto>("artifact"),
    removePinnedModelArtifact: r1<string, T.PinnedArtifactStoreDto>("artifactId"), setActivePinnedModelArtifact: r1<string | null, T.PinnedArtifactStoreDto>("artifactId"),
    exportModelRecipeBundle: r1<string, string>("artifactId"), importModelRecipeBundle: r1<string, T.PinnedArtifactStoreDto>("recipeJson"),
    startOpenRouterPkce: r1<number, T.OpenRouterPkceDto>("callbackPort"), regentsAgent: r1<{ op: "create" | "status"; input: string } | { op: "pair"; input: string; code: string }, T.RegentsReply>("request"),
    openRegentsUrl: r1<string, void>("url"), openYukonUrl: r1<string, void>("url"),
    showModelShareInstall: r1<string, void>("installId"), inspectLocalTorrent: r1<string, T.LocalTorrentInspectDto>("input"),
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
  ...bind1Null({
    createPhonePairingInvite: r1<string, T.PhonePairingInviteDto>("tailscaleOrigin"), probeSurplusRoute: r1<string, T.SurplusRouteProbeResult>("model"), listUnifiedActivity: r1<string, T.UnifiedActivityEntryDto[]>("sourceFilter"),
    verifyNearTee: r1<string, T.NearAttestationResultDto>("model"), stopModelShare: r1<string, { stopped: number }>("id"),
    unwireHermesPrivacy: r1<string, boolean>("profileName"), auditHermesCloudMigration: r1<string, T.HermesCloudAuditReportDto>("profileName"), revokeHermesRemoteMcpLease: r1<string, number>("leaseId"),
    wireHermesPrivacy: r1<T.HermesWireOptionsDto, T.HermesWireOutcomeDto>("options"),
  }),
  ...bind2({
    installHfModelArtifact: r2<T.ModelArtifactDto, T.ModelFileSpecDto[], T.PinnedArtifactStoreDto>("artifact", "files"),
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
    onPearlStream: ev<{ runId: string, kind: string, delta?: string, status?: string }>("cloak://pearl-stream"),
  }),
  ...bindSig({
    onAppsChanged: "cloak://apps-changed", onActivityChanged: "cloak://activity-changed", onTorChanged: "cloak://tor-changed", onCoverLogChanged: "cloak://cover-log-changed",
    onQuickBarHidden: "cloak://quickbar-hidden",
    onCommandWheelReleased: "cloak://commandwheel-released",
    onCommandWheelHidden: "cloak://commandwheel-hidden",
    onPhoneCompanionUpdated: "cloak://phone-companion-updated",
    onTaskmarketProposal: "taskmarket-proposal",
    onPearlStateUpdated: "cloak://pearl-state-updated",
    onScienceUpdated: "cloak://science-updated",
  }),
  probeConnectedApp: (appId?: string | null, toolId?: string | null): Promise<T.DoorConnectionCheck> => rpc("probe_connected_app", { appId: appId ?? null, toolId: toolId ?? null }),
  getMalibuPoolSnapshot: (): Promise<T.MalibuPoolSnapshotDto> => rpc("get_malibu_pool_snapshot"),
  getMalibuAgentRoutePlan: (model?: string | null, harness?: string | null): Promise<T.MalibuAgentRoutePlanDto> =>
    rpc("get_malibu_agent_route_plan", { model: model ?? null, harness: harness ?? null }),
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
  regentsWork: (op: string, input = "", requestId?: string): Promise<T.RegentsReply> => rpc("regents_work", { request: requestId ? { op, input, requestId } : { op, input } }),
  regentsCompanion: (): Promise<"unavailable" | "paired" | "unpaired" | "idle"> => rpc("regents_companion"),
  downloadRegentsTechtreePackage: (orderId: string, expectedSha256?: string | null, preferredFilename?: string | null): Promise<T.RegentsTechtreeDownloadResultDto> => rpc("download_regents_techtree_package", { orderId, expectedSha256: expectedSha256 ?? null, preferredFilename: preferredFilename ?? null }),
  yukonRead: <TRes = unknown>(request: Record<string, unknown>): Promise<TRes> => rpc("yukon_read", { request }),
  yukonPreflightScan: <TRes = unknown>(request: { files?: Array<{ path: string; content: string }>; notes?: string; privateTerms?: string[] }): Promise<TRes> => rpc("yukon_preflight_scan", { request }),
  yukonInspectCheckout: <TRes = unknown>(request: { rootDir: string; arm?: boolean; editablePaths?: string[] }): Promise<TRes> => rpc("yukon_inspect_checkout", { request }),
  yukonOps: <TRes = unknown>(action: string, payload: Record<string, unknown> = {}): Promise<TRes> => rpc("yukon_ops", { action, payload }),
  windowReady: (label: string): Promise<void> => rpc<void>("window_ready", { label }, () => undefined).catch(() => {}),
  getActiveTripwirePrompt: (): Promise<T.TripwirePromptEvent | null> => rpc<T.TripwirePromptEvent | null>("get_active_tripwire_prompt", undefined, () => null).catch(() => null),
  hideUtilityWindow: (label: string): Promise<void> => rpc<void>("hide_utility_window", { label }, () => undefined).catch(async () => {
    if (isTauriRuntime()) { const { getCurrentWindow } = await import("@tauri-apps/api/window"); await getCurrentWindow().hide().catch(() => {}); }
  }),
  inspectHfGgufRepo: (repoRef: string, preferredFile?: string | null): Promise<T.HfRepoInspectionDto> => rpc("inspect_hf_gguf_repo", { repoRef, preferredFile: preferredFile ?? null }),
  searchHfGgufRepos: (query: string, limit = 8): Promise<T.HfSearchResponseDto> => rpc("search_hf_gguf_repos", { query, limit }),
  browseOpenFaceCatalog: bindOpts<{ mirrorUrl?: string | null; query?: string; category?: string | null; health?: string | null; sortBy?: string | null; limit?: number | null; offset?: number | null; maxSizeBytes?: number | null; safeOnly?: boolean; officialOnly?: boolean; viaTor?: boolean; offlineSnapshotOnly?: boolean }, T.OpenFaceBrowseResponseDto>("browse_openface_catalog", { mirrorUrl: null, query: "", category: null, health: null, sortBy: "recommended", limit: 25, offset: 0, maxSizeBytes: null, safeOnly: false, officialOnly: false, viaTor: false, offlineSnapshotOnly: false }),
  syncOpenFaceSnapshot: bindOpts<{ mirrorUrl?: string | null; viaTor?: boolean; forceRefresh?: boolean; offlineOnly?: boolean }, T.OpenFaceSnapshotSyncDto>("sync_openface_snapshot", { mirrorUrl: null, viaTor: false, forceRefresh: false, offlineOnly: false }),
  findOpenFaceSha256: bindOpts<{ sha256: string; includePirateface?: boolean; piratefaceApiBase?: string | null; viaTor?: boolean }, T.Sha256ProvenanceResponseDto>("find_openface_sha256", { includePirateface: false, piratefaceApiBase: null, viaTor: false }),
  getPirateFaceHome: bindOpts<{ apiBase?: string | null; viaTor?: boolean }, T.PirateFaceHomeDto>("get_pirateface_home", { apiBase: null, viaTor: false }),
  lookupPirateFaceRepo: bindOpts<{ repoId: string; quant?: string | null; apiBase?: string | null; viaTor?: boolean }, T.PirateFaceLookupDto>("lookup_pirateface_repo", { quant: null, apiBase: null, viaTor: false }),
  startPirateFaceDownload: bindOpts<
    {
      repoId: string;
      quant?: string | null;
      includePatterns?: string[];
      licenseHint?: string | null;
      expectedRevision?: string | null;
      expectedInfohash?: string | null;
      expectedManifestFingerprint?: string | null;
      apiBase?: string | null;
      useP2p: boolean;
      transportMode?: T.DownloadTransportMode | null;
      allowDht?: boolean;
      viaTor?: boolean;
      explicitP2pConsent: boolean;
    },
    T.LiveModelShareTransferDto
  >("start_pirateface_download", {
    quant: null,
    includePatterns: [],
    licenseHint: null,
    expectedRevision: null,
    expectedInfohash: null,
    expectedManifestFingerprint: null,
    apiBase: null,
    transportMode: null,
    allowDht: false,
    viaTor: false,
  }),
  getCachedNostrFaceCatalog: (): Promise<T.NostrFaceCatalogResponseDto | null> =>
    rpc("get_cached_nostrface_catalog", undefined, () => null),
  syncNostrFaceCatalog: bindOpts<
    {
      apiBase?: string | null;
      forceRefresh?: boolean;
      offlineOnly?: boolean;
      viaTor?: boolean;
    },
    T.NostrFaceCatalogResponseDto
  >("sync_nostrface_catalog", {
    apiBase: null,
    forceRefresh: false,
    offlineOnly: false,
    viaTor: false,
  }),
  browseNostrFaceRelays: bindOpts<
    {
      relays?: string[] | null;
      limit?: number | null;
      viaTor?: boolean;
    },
    T.NostrFaceCatalogResponseDto
  >("browse_nostrface_relays", {
    relays: null,
    limit: 100,
    viaTor: false,
  }),
  startNostrFaceDownload: bindOpts<
    {
      repoId: string;
      includePatterns?: string[];
      expectedRevision?: string | null;
      expectedInfohashV2?: string | null;
      apiBase?: string | null;
      rawEventJson?: string | null;
      useP2p: boolean;
      transportMode?: T.DownloadTransportMode | null;
      allowDht?: boolean;
      viaTor?: boolean;
      explicitP2pConsent: boolean;
    },
    T.LiveModelShareTransferDto
  >("start_nostrface_download", {
    includePatterns: [],
    expectedRevision: null,
    expectedInfohashV2: null,
    apiBase: null,
    rawEventJson: null,
    transportMode: null,
    allowDht: false,
    viaTor: false,
  }),
  findNostrFaceSha256: (sha256: string): Promise<T.NostrFaceCatalogEntryDto[]> =>
    rpc("find_nostrface_sha256", { sha256 }, () => []),
  startOpenFaceDownload: bindOpts<
    {
      selection: T.OpenFaceSelectionDto;
      includePatterns?: string[];
      useP2p: boolean;
      transportMode?: T.DownloadTransportMode | null;
      allowDht?: boolean;
      viaTor?: boolean;
      explicitP2pConsent: boolean;
    },
    T.LiveModelShareTransferDto
  >("start_openface_download", {
    includePatterns: [],
    transportMode: null,
    allowDht: false,
    viaTor: false,
  }),
  startModelShareSeed: bindOpts<
    {
      installId: string;
      uploadCapBps?: number | null;
      allowDht?: boolean;
      explicitSeedConsent: boolean;
    },
    T.LiveModelShareTransferDto
  >("start_model_share_seed", {
    uploadCapBps: null,
    allowDht: false,
  }),
  exportModelShareHfCache: bindOpts<{ installId: string; hubDir?: string | null; preserveExistingRef?: boolean }, T.HfCacheExportResultDto>("export_model_share_hf_cache", { hubDir: null, preserveExistingRef: false }),
  scanCrossSeedDirs: bindOpts<{ dirs: string[]; minAnchorBytes?: number | null }, T.CrossSeedScanResultDto>("scan_cross_seed_dirs", { minAnchorBytes: null }),
  ingestCrossSeedMatch: bindOpts<{ infohashV2: string; matchedFiles: T.CrossSeedMatchedFileDto[] }, T.CrossSeedIngestResultDto>("ingest_cross_seed_match"),
  previewOpenFaceFile: bindOpts<{ mirrorUrl?: string | null; repoType?: string | null; repoId: string; revision: string; subset?: string | null; path: string; expectedSha256: string; viaTor?: boolean }, T.OpenFaceFilePreviewDto>("preview_openface_file", { mirrorUrl: null, repoType: "model", subset: null, viaTor: false }),
  getOpenFaceEndangeredSlim: bindOpts<{ mirrorUrl?: string | null; limit?: number | null; viaTor?: boolean }, T.OpenFaceEndangeredResponseDto>("get_openface_endangered_slim", { mirrorUrl: null, limit: 40, viaTor: false }),
  verifyOpenFaceServerless: bindOpts<{ payloadJson: string; expectedRepoType?: string | null; expectedRepoId?: string | null; expectedSubset?: string | null }, T.ServerlessVerifyDto>("verify_openface_serverless", { expectedRepoType: null, expectedRepoId: null, expectedSubset: null }),
  adoptModelShareForChat: bindOpts<{ installId: string; setActive?: boolean }, T.AdoptInstallForChatDto>("adopt_model_share_for_chat", { setActive: true }),
  setModelShareSeedingPolicy: (policy: T.SeedingPolicyDto): Promise<T.SeedingPolicyDto> => rpc("set_model_share_seeding_policy", { policy }),
  dedupeLocalModelWeights: bindOpts<{ dirs?: string[] | null; applyCow?: boolean }, T.WeightDedupeReportDto>("dedupe_local_model_weights", { dirs: null, applyCow: false }),
  exportModelShareOllama: bindOpts<{ installId: string; modelName?: string | null; invokeCli?: boolean }, T.OllamaExportResultDto>("export_model_share_ollama", { modelName: null, invokeCli: true }),
  packLocalDirForSharing: bindOpts<{ sourceDir: string; repoId: string; revisionSha: string; licenseSpdx: string }, T.CommittedShareInstallDto>("pack_local_dir_for_sharing"),
  resolveSwarmProposal: (proposalId: string, status: "approved" | "dismissed"): Promise<{ updated: boolean }> => rpc("resolve_swarm_proposal", { proposalId, status }),
  runLocalModelSmokeCheck: (baseUrl: string, modelId: string, artifactId: string, runJsonFixture = true): Promise<T.EvaluationRunDto> => rpc("run_local_model_smoke_check", { baseUrl, modelId, artifactId, runJsonFixture }),
  runLocalModelExtendedEval: (baseUrl: string, modelId: string, artifactId: string): Promise<T.ExtendedEvalSummaryDto> => rpc("run_local_model_extended_eval", { baseUrl, modelId, artifactId }),
  compareLocalModelProfiles: (prompt: string, baselineArtifactId: string, baselineBaseUrl: string, baselineModelId: string, candidateArtifactId: string, candidateBaseUrl: string, candidateModelId: string): Promise<T.ProfileComparisonReportDto> => rpc("compare_local_model_profiles", { prompt, baselineArtifactId, baselineBaseUrl, baselineModelId, candidateArtifactId, candidateBaseUrl, candidateModelId }),
  checkLocalOfflineReadiness: (workflowName: string, requiresRagFolders = false, requiresOfflineDataset = false): Promise<T.OfflineReadinessReportDto> => rpc("check_local_offline_readiness", { workflowName, requiresRagFolders, requiresOfflineDataset }),
  exportHermesCloudBundle: (profileName?: string | null, maskPii = true): Promise<T.HermesCloudBundleExportDto> => rpc("export_hermes_cloud_bundle", { profileName: profileName ?? null, maskPii }),
  createHermesRemoteMcpLease: bindOpts<{ label?: string; ttlMinutes?: number; allowContextRead?: boolean; allowMemory?: boolean; allowWriteDraft?: boolean; allowTaskmarketRead?: boolean; allowTaskmarketPropose?: boolean }, T.HermesRemoteMcpCreateOutcomeDto>("create_hermes_remote_mcp_lease"),
  taskmarketAction: actionRpc("taskmarket_action"),
  arkhaiAction: actionRpc("arkhai_action"),
  agentHomeAction: actionRpc("agent_home_action"),
  projectAgentAction: actionRpc<unknown>("project_agent_action"),
  orbioAction: actionRpc("orbio_action"),
  moneriumAction: actionRpc("monerium_action"),
  opengradientAction: actionRpc("opengradient_action"),
  pearlAction: actionRpc("pearl_action"),
  scienceAction: actionRpc("science_action"),
  installMarimoRuntime: (): Promise<ScienceLocalEnvDto> => rpc("install_marimo_runtime"),
  cancelMarimoRuntimeInstall: (): Promise<boolean> => rpc("cancel_marimo_runtime_install"),
  openBio: async () => {
    if (isTauriRuntime()) await emitTo("main", "cloak://open-screen", "bio");
    else emitDevTauriEvent("cloak://open-screen", "bio");
  },
  notebooksAction: actionRpc("notebooks_action"),
  tacitAction: actionRpc("tacit_action"),
  visaAction: actionRpc("visa_action"),
  visaStop: (): Promise<void> => rpc("visa_stop"),
  openVisaUrl: (url: string, agentConnected: boolean): Promise<void> =>
    rpc("open_visa_url", { url, agentConnected }),
  blackthornAction: actionRpc("blackthorn_action"),
  gnosisVpnAction: actionRpc("gnosis_vpn_action"),
  grayAction: actionRpc("gray_action"),
  secretsBrokerAction: actionRpc<T.SecretsBrokerSnapshotDto>("secrets_broker_action"),
  paranoidAction: actionRpc<Record<string, unknown>>("paranoid_action"),
  setParanoidMode: (enabled: boolean): Promise<T.AppStateSnapshot> => rpc("set_paranoid_mode", { enabled }),
  getParanoidCoverStatus: (): Promise<Record<string, unknown>> => rpc("get_paranoid_cover_status"),
  setParanoidCoverCap: (maxMb: number, stopSession = false): Promise<Record<string, unknown>> => rpc("set_paranoid_cover_cap", { maxMb, stopSession }),
};
