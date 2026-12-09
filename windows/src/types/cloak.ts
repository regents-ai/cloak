// TypeScript DTOs mirroring `windows/src-tauri/src/contract.rs` (`camelCase` JSON).
export type SecurityProfile = "localOnly" | "anonCloud" | "privateCloud";
export type FirewallPreset = "standard" | "strict" | "paranoid";
export type FirewallLevel = "standard" | "strict" | "paranoid" | "custom";
export type FirewallRewriteMode = "review" | "automatic" | "off";
export type DoorRoute = "local" | "near" | "venice" | "tempo" | "surplus" | "zkapi" | "prime_inference" | "openrouter" | "engy" | "deepinfra" | "akashml" | "chutes";
export type TripwireDecision = "block" | "scrubAndSend" | "rerouteLocal";
export type ProjectRoutePreference = "keepCurrent" | DoorRoute;
export type OfflineVoiceState = "notDownloaded" | "downloading" | "paused" | "installed" | "failed";
export type ChatAttachmentKind = "text" | "pdf" | "document" | "image" | "audio" | "video";
export type ChatTurnFailure = "notSent" | "mayHaveSent";
export type ResponseEffort = "low" | "medium" | "high";
export type VenicePays = "wallet" | "key";
export type ProofFreshness = "everyMessage" | "tenMinutes" | "oneHour";
export type FreeMemory = "twoMinutes" | "fiveMinutes" | "fifteenMinutes" | "oneHour" | "never";
export type SmartPrivatePreset = "fast" | "coding" | "reasoning";
export type VaultWalletKind = "tempo" | "venice" | "surplus" | "arc" | "zkapi";
export type BridgeAsset = "arcUSDC" | "baseUSDC" | "tempoUSDCe" | "ethereumETH";
export type RewordingModelState = "installed" | "notInstalled" | "downloading";
export type RewordStopReason = "tooLong" | "timedOut" | "refused" | "cancelled" | "stopped";
export type ModelFix = "download" | "repair";
export type StopPart = "tor" | "vm";
export type VoiceNoteSource = "liveMic" | "importedAudio";
export type ZkApiRoute = "funding" | "withdrawal" | "return";
export type CctpMintGasWallet = "venice" | "surplus" | "arc";
export type SignatureStatus = "signed" | "unsigned" | "altered" | "untrusted" | "unverified";
export type ExpiryScheduleStatus = "scheduled" | "cleared" | "refused" | "failed" | "unverified";
export type SurplusPrivacyLevel = "none" | "seller_private" | "zero_retention" | "confidential";
export type SurplusRouteObjective = "price" | "latency" | "reliability" | "cache";
export type SurplusPaymentScheme = "exact" | "upto";
export type PrivateInboxSource = "note" | "clipboard" | "file" | "pdf" | "image_ocr" | "audio_transcript";
export type PrivateInboxStatus = "inbox" | "triaged" | "archived";
export type AiProfileCategory = "about_me" | "how_i_work" | "my_projects" | "what_ive_learned" | "my_instructions";
export type AiProfileEntryStatus = "approved" | "pending";
export type KnowledgeSnapshotKind = "memory" | "profile" | "inbox" | "projects" | "combined";
export type ContextPermissionScope = "read_library_files" | "read_ai_profile" | "read_memory" | "read_projects" | "write_drafts" | "read_financial_info" | "external_publication";
export type PermissionDuration = "once" | "one_hour" | "until_revoked";

export interface FirewallSettingsSnapshot {
  securityProfile: SecurityProfile; blockSecrets: boolean; tripwireHud: boolean; maskEntities: boolean;
  neuralPiiFailurePolicyIsBlock: boolean; spendGuardEnabled: boolean; rewriteMode: FirewallRewriteMode;
  tokenTor: boolean; nearTor: boolean; nearRequireSignature: boolean; cover: boolean;
  clipboardSecretGuard: boolean; boundlessAttribution: boolean;
}
export type FirewallRulePatch = Partial<Omit<FirewallSettingsSnapshot, "securityProfile">> & { neuralPii?: boolean; privateWords?: string };
export type NeuralPiiStatus = { state: "notDownloaded" | "installed" | "downloading" | "loading" | "ready" } | { state: "failed"; message: string };
export interface NeuralPiiStatusSnapshot { status: NeuralPiiStatus; totalBytes: number; formattedSize: string; modelVersion: string; isInstalledOnDisk: boolean; isLoaded: boolean; buildInfo: string | null; }
export interface OfflineVoiceStatusDto { state: OfflineVoiceState; downloadedBytes: number; totalBytes: number; currentFile: string | null; error: string | null; modelId: string; revision: string; voiceName: string; loaded: boolean; }
export interface SpendPolicyDto { enabled: boolean; dailyLimitMicroUsd: number; monthlyLimitMicroUsd: number | null; perCallLimitMicroUsd: number; allowedNetworks: string[]; }
export interface SpendPolicyPatch { enabled?: boolean; dailyLimitMicroUsd?: number; monthlyLimitMicroUsd?: number; clearMonthlyLimit?: boolean; perCallLimitMicroUsd?: number; allowedNetworks?: string[]; }
export interface SpendReceiptDto {
  id: string; timestamp: string; service: string; provider?: string; network: string; asset: string;
  fundingKind?: "walletPayment" | "accountCredit"; costSource?: "reported" | "estimated" | "unknown";
  leavesThisPc: string; authorizedMaxMicroUsd: number; actualChargeMicroUsd: number | null;
  diemCreditsMicroUsd?: number | null; usdCreditsMicroUsd?: number | null; railLabel?: string; usageDetailSummary?: string | null; status: string;
}
export interface CloudSpendProviderBreakdownDto {
  providerId: string; providerName: string; requestCount: number; reportedCount: number; estimatedCount: number; unresolvedCount: number;
  diemMicroUsd: number; accountCreditUsdMicroUsd: number; walletStablecoinMicroUsd: number; totalComputeMicroUsd: number; shareOfCompute: number;
}
export interface CloudSpendSummaryDto {
  timeframe: string; providerFilter: string; generatedAt: string; totalRequests: number; reportedCount: number; estimatedCount: number;
  unresolvedCount: number; diemCreditsMicroUsd: number; accountCreditsUsdMicroUsd: number; walletStablecoinMicroUsd: number;
  totalComputeMicroUsd: number; providerBreakdowns: CloudSpendProviderBreakdownDto[];
}
export interface CloudSpendExportResultDto { fileName: string; entryCount: number; format: "csv" | "json"; }
export interface SpendSnapshot {
  spentTodayMicroUsd: number; reservedMicroUsd: number; spentThisMonthMicroUsd: number; reservedThisMonthMicroUsd: number;
  corruptLedgerReason: string | null; quarantinedFile: string | null; recentReceipts: SpendReceiptDto[];
  corruption?: { quarantinedFile?: string | null; reason: string } | null;
}
export interface ProjectProfileInputDto { id?: string | null; name: string; approvedFolders: string[]; privateTerms: string; route: ProjectRoutePreference; doorModelOverride: string; localNotes: string; }
export interface ProjectProfileDto extends Omit<ProjectProfileInputDto, "id"> { id: string; createdAt: string; updatedAt: string; }
export type DoorRefusal = { kind: "portTaken"; port: number } | { kind: "address" };
export type DoorState = { state: "closed" } | { state: "open"; port: number } | { state: "refused"; refusal: DoorRefusal };
export interface AppStateSnapshot {
  securityProfile: SecurityProfile; firewallLevel: FirewallLevel; firewallSnapshot: FirewallSettingsSnapshot;
  firewallCustomHighlights: string[]; doorPort: number; door: DoorState; doorPaused: boolean;
  defaultRoute: DoorRoute; defaultModel: string; localServerUrl: string | null; doorModel: string;
  smartAutoFailover: boolean; chatModels: Partial<Record<Exclude<DoorRoute, "local">, string>>;
  privateWords: string; localVoiceAutoSpeak: boolean; localUseDownloadedVoice?: boolean; neuralPii?: boolean;
  responseEffort: ResponseEffort; welcomed: boolean; completedCodingAgentQuickstart: boolean;
  veniceAllTiers: boolean; venicePays: VenicePays; proofFreshness: ProofFreshness; freeMemory: FreeMemory;
  quickBarShortcut: string | null; quickBarRefusal: string | null;
  checkUpdatesAutomatically: boolean; updateAvailable: string | null; unfilteredLocal: boolean;
  projectProfiles: ProjectProfileDto[]; activeProjectId: string | null; nearShareTraces: boolean;
  localUseMemory: boolean; localSyncHermesMemory: boolean; localShareMachineInfo: boolean;
  walletTermsAccepted: boolean; walletTermsAcceptedAt: string | null;
  anonFundsTermsAccepted?: boolean; anonFundsTermsAcceptedAt?: string | null;
  spendSnapshot: SpendSnapshot; spendPolicy: SpendPolicyDto;
  platform: "windows" | "macos" | "linux"; autoWithdrawBeforeExpiry: boolean;
  surplusPrivacyLevel?: SurplusPrivacyLevel; surplusRequireZdr?: boolean; surplusTrustedOnly?: boolean;
  surplusRouteObjective?: SurplusRouteObjective; surplusMinDiscountPct?: number | null;
  surplusProviderPin?: string | null; surplusMaxTurnMicroUSD?: number; surplusPreferPermit2Upto?: boolean;
  surplusUncertainPayment?: SurplusPaymentGuard | null; veniceUncertainTopUp?: VeniceTopUpGuard | null;
  localUseAiProfile?: boolean; trayCreditGlance?: CloudCreditGlance | null;
  primeTor?: boolean; primeTeamId?: string | null; primeShowGatewayModels?: boolean;
  openrouterRequireZdr?: boolean; openrouterAllowedHosts?: string[]; openrouterAttribution?: boolean;
  engyRequireZdr?: boolean; engyAllowedRegions?: string[]; engyRequestToploc?: boolean;
  chutesE2eeEnabled?: boolean;
}
export interface DetectedCodingTool { id: string; name: string; path: string; wired: boolean; wsl: boolean; }
export interface WireOutcome { toolId: string; toolName: string; mode: string; configPath: string; summary: string; launchHint: string | null; }
export interface DoorConnectionCheck { ok: boolean; statusCode: number; latencyMs: number; summary: string; }
export interface ConnectedAppDto {
  id: string; name: string; keyPrefix: string; route: DoorRoute | null; effectiveRoute: DoorRoute;
  localOnly: boolean; modelOverride: string | null; allowedAlternatives: DoorRoute[];
  paused: boolean; pinned: boolean; spentTodayMicroUsd: number; reservedTodayMicroUsd: number;
  spentThisMonthMicroUsd: number; reservedThisMonthMicroUsd: number;
  dailyLimitMicroUsd: number | null; monthlyLimitMicroUsd: number | null; perRequestLimitMicroUsd: number | null;
  projectId?: string | null; createdAt: string;
}
export type PinnedAppCloud = { kind: "chooseProvider"; providers: DoorRoute[] } | { kind: "switch"; enabled: boolean; canSwitch: boolean; detail: string };
export interface PinnedAppDto { id: string; name: string; cloud: PinnedAppCloud; }
export interface AppRulesDto {
  localOnly: boolean | null; route: DoorRoute | null; modelOverride: string; allowedAlternatives: DoorRoute[];
  dailyLimitMicroUsd: number | null; monthlyLimitMicroUsd: number | null; perRequestLimitMicroUsd: number | null;
  projectId?: string | null; paused: boolean;
}
export interface CreatedAppResponse { app: ConnectedAppDto; oneTimeApiKey: string; }
export interface ActivityEntryDto {
  id: string; timestamp: string; appName: string; route: DoorRoute; model: string; status: "allowed" | "scrubbed" | "blocked" | string;
  secretsBlocked: number; entitiesMasked: number; secretKinds: string[]; costMicroUsd: number; summary: string;
  destinationHost: string; privacyMode: string; signatureStatus: string | null; redactedWirePreview: string;
}
export interface ScrubPreviewResult { scrubbed: string; secretCount: number; secretKinds: string[]; entityCount: number; }
export interface ChatAttachment { name: string; text: string; truncated: boolean; kind?: ChatAttachmentKind; detail?: string | null; imageDataBase64?: string | null; imageMimeType?: string | null; }
export interface ChatHistoryMessage { role: "user" | "assistant"; content: string; reworded: string | null; attachments: ChatAttachment[]; }
export type TurnWording = { kind: "asWritten" } | { kind: "original" } | { kind: "reworded"; text: string };
export interface ChatTurnRequest {
  turnId: string; chatId: string; route: DoorRoute; model: string; prompt: string; wording: TurnWording;
  history: ChatHistoryMessage[]; attachments: ChatAttachment[]; allowScrubAndSend?: boolean;
  useRag: boolean; continued?: boolean; reviewed?: string; pays?: VenicePays; allowDegradedNeural?: boolean;
}
export interface ReviewMessage { role: "user" | "assistant"; content: string; }
export type ChatTurnReview =
  | { state: "ready"; request: SentRequest; earlier: ReviewMessage[]; fingerprint: string; costEstimate?: CloudCostEstimate | null; degradedPrivacyReason?: string | null }
  | { state: "blocked"; reason: string; neuralPiiBlocked?: boolean };
export interface RagCitationDto { relativePath: string; citation: string; snippet: string; }
export interface TokenCounts { input: number; output: number; }
export interface ChatTurnResponse {
  id: string; route: DoorRoute; model: string; reply: string; blocked: boolean; blockReason: string | null;
  failure: ChatTurnFailure | null; stopped: boolean; secretsDetected: number; secretKinds: string[];
  entitiesMasked: number; costMicroUsd: number; tokens: TokenCounts | null; restoredCount: number;
  nearSignature: NearSignature | null; sentRequest: SentRequest | null; guarantees: string[];
  timestamp: string; citations?: RagCitationDto[]; attestationSummary?: string | null;
  surplusReceipt?: SurplusTurnReceipt | null; usageReceipt?: CloudUsageReceipt | null;
  neuralPiiBlocked?: boolean; degradedPrivacyReason?: string | null;
}
export interface AgentStep { tool: string; detail: string | null; }
export type AgentTaskUpdate = { kind: "step"; step: AgentStep } | { kind: "reworded"; text: string };
export interface AgentTaskRequest { chatId: string; route: "zkapi" | "tempo" | "venice"; model: string; task: string; }
export type AgentTaskEnd = { kind: "answered"; answer: string } | { kind: "stopped" | "cloakStopped" | "unreachable" } | { kind: "failed"; sentence: string | null };
export interface NearSigned { completion: string; algorithm: string; signerKey: string; requestHash: string; responseHash: string; }
export type NearSignature = ({ state: "modelVerified" | "gatewayVerified" } & NearSigned) | { state: "unavailable"; completion: string | null } | { state: "invalidBlocked" | "unavailableBlocked" };
export interface SentRequest {
  turnId: string; sentAt: string; route: DoorRoute; model: string; destination: string; viaTor: boolean;
  message: string; rewrittenLocally: boolean; maskedCount: number; maskedKinds: string[];
  secretsScrubbed: number; secretKinds: string[]; earlierMessages: number; noteFiles: string[];
  spendingMethod: string; spendingDetail: string;
}
export interface DiscoveredLocalServerDto {
  kind: string; baseUrl: string; models: string[]; effortModels: string[]; active: boolean;
  executionLocality?: "verifiedOnDevice" | "externalLoopbackUnverified"; localityNote?: string;
}
export const RESPONSE_EFFORT_META: Record<ResponseEffort, { title: string; detail: string }> = {
  low: { title: "Quick", detail: "Brief reasoning for quick everyday replies" },
  medium: { title: "Standard", detail: "Standard reasoning for everyday coding and writing" },
  high: { title: "Thorough", detail: "Thorough reasoning for hard math, debugging, and architecture" },
};
export interface RagFolderDto { id: string; path: string; name: string; fileCount: number; chunkCount: number; tagCount: number; wikilinkCount: number; lastIndexedAt: string | null; watching: boolean; }
export interface RagIndexSize { fileCount: number; chunkCount: number; bytes: number; }
export interface RagHitDto { folderId: string; relativePath: string; citation: string; snippet: string; score: number; title: string | null; tags: string[]; wikilinks: string[]; }
export interface ProviderKeyMetadataDto { label?: string | null; creditLimitMicroUsd?: number | null; usageMicroUsd?: number | null; expiresAt?: string | null; isFreeTier?: boolean | null; checkedAt?: string | null; }
export interface ProviderDefinitionDto {
  id: string; displayName: string; doorRoute: DoorRoute; baseUrl: string; torSupport: string; cancellationSemantics: string;
  supportedPlatforms: { macos: boolean; linux: boolean; windows: boolean };
  privacyMatrix: {
    executionLocation: string; accountLinkage: string; plaintextAccess: string; verificationStatus: string;
    retentionPolicy: { kind: string | { transientWithErrorLogException: { days: number } }; policySource: string; checkedAt: string };
  };
}
export interface OpenRouterPkceDto { authUrl: string; callbackUrl: string; state: string; challenge: string; expiresAt: string; }
export interface ProviderCredentialsStatusDto {
  hasNearKey: boolean; hasVeniceKey: boolean; hasSurplusKey?: boolean;
  configuredProviders?: string[]; providerKeyMeta?: Record<string, ProviderKeyMetadataDto>;
  nearSidecarAvailable: boolean; nearSidecarPath: string | null;
  senderSidecarAvailable: boolean; torSocksAvailable: boolean; torSocksAddr: string | null; activeLocalServerUrl: string | null;
}
export interface SmartPrivateSuggestionDto { preset: SmartPrivatePreset; route: Exclude<DoorRoute, "local">; ready: boolean; }
export interface NearAttestationResultDto {
  ok: boolean; model: string; modelServers: number; gpus: number; modelKeyFingerprint: string | null;
  gatewayTlsSha256: string | null; tlsProtocol: string | null; tlsKeyExchange: string | null; hybridPqc: boolean; summary: string;
}
export interface VeniceConnectionCheckDto { ok: boolean; modelCount: number; sampleModels: string[]; viaTor: boolean; latencyMs: number; summary: string; }
export interface VaultWalletDto { id: string; kind: VaultWalletKind; address: string; label: string; createdAt: string; }
export interface VaultExportResultDto { path: string; entryCount: number; sha256Prefix: string; summary: string; }
export interface VaultInspectResultDto { version: number; exportedAt: string; entries: VaultWalletDto[]; }
export interface VaultImportResultDto { importedCount: number; skippedDuplicates: number; wallets: VaultWalletDto[]; }
export const VAULT_WALLET_KIND_META: Record<VaultWalletKind, { label: string; asset: string }> = {
  tempo: { label: "Tempo", asset: "USDC.e on Tempo" }, venice: { label: "Venice", asset: "USDC on Base" },
  surplus: { label: "Surplus", asset: "USDC on Base (isolated)" }, arc: { label: "Arc", asset: "USDC on Arc Mainnet" },
  zkapi: { label: "zkAPI", asset: "ETH on Ethereum Mainnet" },
};
export const BRIDGE_ASSET_META: Record<BridgeAsset, { displayName: string; shortLabel: string; symbol: string; isUsdStablecoin: boolean; gasSummary: string; presets: string[] }> = {
  arcUSDC: { displayName: "Arc · USDC", shortLabel: "Arc", symbol: "USDC", isUsdStablecoin: true, gasSummary: "Paid in Arc USDC, no ETH needed", presets: ["5", "10", "25"] },
  baseUSDC: { displayName: "Base · USDC (Venice)", shortLabel: "Base", symbol: "USDC", isUsdStablecoin: true, gasSummary: "Gasless EIP-3009 permit ($0.00 Base ETH needed)", presets: ["5", "10", "25"] },
  tempoUSDCe: { displayName: "Tempo · USDC.e (Boundless)", shortLabel: "Tempo", symbol: "USDC.e", isUsdStablecoin: true, gasSummary: "Paid in Tempo USDC.e, no ETH needed", presets: ["5", "10", "25"] },
  ethereumETH: { displayName: "Ethereum · ETH (zkAPI)", shortLabel: "Ethereum", symbol: "ETH", isUsdStablecoin: false, gasSummary: "Paid in Ethereum ETH via zkAPI Tor wallet", presets: ["0.005", "0.01", "0.025"] },
};
export interface ChainBalanceRowDto { id: string; name: string; assetLabel: string; amountText: string; detailText: string | null; hasBalance: boolean; address: string | null; }
export interface ChainBalanceSummaryDto { totalFormattedUsd: string; totalEthText: string | null; isEthOnly: boolean; isLowBalance: boolean; exceedsBetaGuidance: boolean; chains: ChainBalanceRowDto[]; }
export interface BridgeQuoteRequestDto { origin: BridgeAsset; destination: BridgeAsset; amountText: string; customRecipient?: string | null; }
export interface BridgeExecuteRequestDto extends BridgeQuoteRequestDto { requestId: string; }
export interface BridgeQuoteDto {
  requestId: string; origin: BridgeAsset; destination: BridgeAsset; amountInFormatted: string; amountInSymbol: string;
  amountOutFormatted: string; amountOutSymbol: string; feeUsd: string; etaSeconds: number; gaslessPermit: boolean;
  depositAddress: string; privacyNotice: string; circleNote: string | null;
}
export interface BridgeTransferRecordDto {
  requestId: string; origin: BridgeAsset; destination: BridgeAsset; amountInFormatted: string; amountInSymbol: string;
  amountOutFormatted: string; amountOutSymbol: string; feeUsd: string; status: string; txHash: string | null; summary: string; createdAt: string; updatedAt: string;
}
export interface UnfilteredAdapterDto { id: string; repo: string; totalBytes: number; downloadedBytes: number; installed: boolean; }
export interface GgufModelStatusDto {
  id: string; name: string; role: string; quant: string; repo: string; filename: string;
  downloadGb: number; workingMemoryGb: number; needsMemoryGb: number; testedContext: string;
  capabilities: string[]; hasVisionMmproj: boolean; recommended: boolean; installed: boolean;
  downloadedBytes: number; totalBytes: number; localPath: string | null; sha256Prefix: string | null; unfiltered: UnfilteredAdapterDto | null;
  ggufCapabilities?: string[]; pinned?: boolean; hardwareRecommended?: boolean; isUserOverride?: boolean;
}
export interface ModelUpdateInfoDto { modelId: string; repo: string; filePath: string; installedSha256: string; upstreamSha256: string; updateAvailable: boolean; deltaBytes: number; }
export interface UserModelOverrideDto { id: string; displayName?: string | null; ggufPath?: string | null; ctxSize?: number | null; temp?: number | null; cacheTypeK?: string | null; cacheTypeV?: string | null; specDraftModel?: string | null; moeResidentRatio?: number | null; pinned: boolean; }
export interface UserOverrideDiagnosticDto { line: number; key: string; severity: string; message: string; }
export interface UserModelOverridesReportDto { path?: string | null; overrides: UserModelOverrideDto[]; diagnostics: UserOverrideDiagnosticDto[]; }
export interface EncryptedKvCacheStatusDto { directory: string; mode: "ephemeral" | "sealed" | string; entryCount: number; usedBytes: number; maxBytes: number; }
export interface ShredKvCacheOutcomeDto { shreddedCount: number; status: EncryptedKvCacheStatusDto; }
export interface LoadedHeavySlotInfoDto { kind: string; modelId: string; estimatedBytes: number; inFlight: number; }
export interface MemoryGovernorSnapshotDto { activeHeavy: string | null; activeHeavyModelId: string | null; activeHeavyBytes: number; residentHeavySlots?: LoadedHeavySlotInfoDto[]; memoryBudgetBytes?: number | null; activeAuxiliaries: string[]; activeAuxiliaryBytes: number; totalEstimatedBytes: number; heavyIdleTimeoutSecs: number; pressureEvictions: number; }
export interface LocalModelsEnhancedDto { catalog: GgufCatalogSnapshotDto; recommendedModelIds: string[]; pinnedModelIds: string[]; userOverrides: UserModelOverridesReportDto; kvCache: EncryptedKvCacheStatusDto; memoryGovernor: MemoryGovernorSnapshotDto; }
export interface MeshPeerConfigDto { id: string; name: string; baseUrl: string; spkiSha256Pin: string; ed25519PubkeyHex: string; hmacSecretHex?: string | null; tailscaleHost?: string | null; enabled: boolean; }
export interface RewordingModelDto { id: string; name: string; state: RewordingModelState; totalBytes: number; downloadedBytes: number; needsMemoryGb: number; fits: boolean; blocked: string | null; canReword: boolean; }
export type RewordOutcomeDto = { outcome: "reworded"; texts: string[] } | { outcome: "stopped"; reason: RewordStopReason; title: string; detail: string };
export interface GgufCatalogSnapshotDto { gpuBackend: string; modelsDir: string; llamaServerAvailable: boolean; llamaServerPath: string | null; memoryGb: number | null; models: GgufModelStatusDto[]; activeDownloads?: string[]; }
export interface ModelDownloadProgressEvent { modelId: string; fileName: string; downloadedBytes: number; totalBytes: number; percent: number; phase: string; message: string; }
export interface ModelStop { modelId: string; title: string; remedy: string; fix: ModelFix; }
export interface ManagedLlamaStatusDto { running: boolean; modelId: string | null; modelName: string | null; baseUrl: string | null; gpuBackend: string; hasVisionMmproj: boolean; summary: string; stop: ModelStop | null; }
export const modelFixTitle = (fix: ModelFix, downloading: boolean) => downloading ? "Downloading Model…" : fix === "repair" ? "Repair Model" : "Download Model";
export interface MemoryPart { name: string; bytes: number | null; }
export interface MemoryDto { parts: MemoryPart[]; total: number | null; }
export interface HyperVPreflightCheckItemDto { id: string; label: string; ok: boolean; detail: string; }
export interface HyperVPreflightDto {
  ready: boolean; osSupported: boolean; osVersion: string; vmComputeAvailable: boolean; computeCoreDllFound: boolean;
  guestKernelFound: boolean; guestInitrdFound: boolean; paymentDiskFound: boolean; torBinaryFound: boolean;
  niclessGuaranteed: boolean; remediationPowershell: string | null; summary: string; checks: HyperVPreflightCheckItemDto[];
}
export interface Stop { title: string; remedy: string; startAgain: boolean; }
export interface StartupCheck { passed: boolean; at: string; }
export interface Phase3RuntimeStatusDto {
  torState: string; torBootstrapPercent: number; torSummary: string; torSocksAddr: string | null; torBinaryPath: string | null;
  coverTrafficLockedOn: boolean; coverTargetCount: number; hypervPreflight: HyperVPreflightDto; vmState: string; vmSummary: string;
  zkapiReady: boolean; torStop: Stop | null; vmStop: Stop | null; vmLastCheck: StartupCheck | null;
}
export const firstStop = (s: Phase3RuntimeStatusDto): { part: StopPart; stop: Stop } | null =>
  s.torStop ? { part: "tor", stop: s.torStop } : s.vmStop ? { part: "vm", stop: s.vmStop } : null;
export interface TripwirePromptEvent { id: string; appName: string; destination: string; secretKinds: string[]; canRerouteLocal: boolean; timeoutSeconds: number; }
export interface VoiceNoteInputDto { id: string; title: string; durationSeconds: number; source: VoiceNoteSource; transcript: string; }
export interface VoiceNoteDto extends VoiceNoteInputDto { created: string; localSummary: string | null; actionItems: string[]; modelUsed: string | null; }
export interface NearTraceTurnInput { sent: string; answer: string; }
export interface NearTraceFileDto { chatId: string; turnCount: number; bytes: number; exportedAt: string; }
export interface NearTracesSnapshotDto { shareTraces: boolean; tracesDir: string; exported: NearTraceFileDto[]; }
export interface CoverEntry { id: string; timestamp: string; url: string; status?: number; bytes: number; durationMs: number; error?: string; }
export interface OfflineTierDto { level: number; label: string; summary: string; totalBytes: number; missingBytes: number; }
export interface OfflineProgressDto { fileName: string; completedBytes: number; totalBytes: number; completedFiles: number; totalFiles: number; }
export interface OfflineDatasetDto {
  id: string; name: string; subtitle: string; websiteUrl: string; sourceLabel: string; searchable: boolean; folder: string;
  tiers: OfflineTierDto[]; selectedLevel: number; downloadedLevel: number; hasFiles: boolean; progress: OfflineProgressDto | null; error: string | null;
}
export interface ClipboardSecretAlertDto { kinds: string[]; }
export interface ClipboardScrubResultDto { scrubbedCount: number; }
export interface LocalMemorySnapshotDto {
  userMd: string; memoryMd: string; userLimit: number; memoryLimit: number; hasHermesMemories: boolean;
  memoriesDir: string; useMemory: boolean; syncHermes: boolean; shareMachineInfo: boolean;
}
export interface CrashNoticeDto { filename: string; modifiedAt: string; sizeBytes: number; }
export interface DiagnosticReportDto { generatedAt: string; hasCrash: boolean; text: string; }
export interface RevealedPrivateKeyDto { walletId: string; address: string; privateKeyHex: string; }
export interface ZkApiDepositView {
  wallet: { hasNote: boolean; pendingRequest: boolean; note: { noteId: number; expiryTs: number } | null };
  chain: { block: number; time: number; paused: boolean; balanceWei: string; note: { status: string; expiryTs: number } | null } | null;
}
export interface ZkApiWallet {
  view: ZkApiDepositView;
  funding: { address: string; chainId: number; ethBalance: string; amount: number | null; phase: string; depositStage: string | null; transactionHash: string | null };
  withdrawal: { ethBalance: string; privateBalance: number; destination: string | null; noteId: number | null; phase: string; transactionHash: string | null };
  returning: { ethBalance: string; phase: string; destination: string | null; transactionHash: string | null };
}
export type ZkApiState = { kind: "none" | "ready" | "settling" | "taken" } | { kind: "depositing"; stage: string } | { kind: "withdrawing" | "failed"; phase: string };
export interface ZkApiWalletStatusDto { wallet: ZkApiWallet; state: ZkApiState; stop: string | null; }
export interface ZkApiWithdrawalFee { balanceWei: string; gasLimit: number; expectedFeeWei: string; requiredFeeWei: string; feeReserveWei: string; shortfallWei: string; }
export interface ZkApiQuote {
  inputMicroUsd: number | null; id: string; kind: string; amount: number; destination: string | null; noteId: number | null;
  principalWei: string; requiredFeeWei: string; requiredTotalWei: string; shortfallWei: string; expiresAt: number;
}
export type ZkApiApproveOutcome = { outcome: "sent"; transaction: string | null } | { outcome: "stopped"; message: string; stale: boolean };
export interface VeniceModelRateLimitDto { model: string; requestsPerMinute: number | null; requestsPerDay: number | null; tokensPerMinute: number | null; tokensPerDay: number | null; }
export interface VeniceCreditBalanceDto {
  apiKeyUsd: number | null; apiKeyDiem: number | null; apiKeyBundledCredits?: number | null; apiKeyCanSpend: boolean | null;
  apiKeyNextEpochBegins?: string | null; apiKeyExpiration?: string | null; apiKeyRateLimits?: VeniceModelRateLimitDto[];
  apiKeyCheckedAt?: string | null; apiKeyStop?: string | null; walletCreditUsd: number | null; walletCanConsume: boolean | null;
  walletCreditStop: string | null; walletBaseUsdcMicro: number | null; topUpLeastMicroUsd: number | null; viaTor: boolean;
}
export interface VeniceOnChainHoldingsDto { address: string; vvvWei: string; svvvWei: string; diemWei: string; vvvFormatted: string; svvvFormatted: string; diemFormatted: string; checkedAt: string; viaTor: boolean; }
export type VeniceTopUpOutcome = { outcome: "added"; credited: number; balance: number } | { outcome: "stopped"; message: string; uncertain: boolean };
export interface BoundlessWithdrawReceipt { step: "requested" | "withdrawn"; transaction: string; }
export interface ArcTransferReceipt { txHash: string; blockNumber: number | null; from: string; to: string; amount: string; }
export interface CircleGatewayDepositReceipt { depositTxHash: string; sourceDomain: number; amount: string; }
export interface GatewayBridgeQuote { baseFeeUSDC: string; forwardingFeeUSDC: string | null; totalFeeUSDC: string; totalFeeMicros: number; maxBlockHeight: string; maxFeeMicros: number; }
export interface CircleGatewayTransferReceipt { transferId: string | null; attestation: string | null; operatorSignature: string | null; totalFeeUSDC: string | null; mintTxHash: string | null; sourceDomain: number; destinationDomain: number; amount: string; }
export interface CircleGatewayStatus { transferId: string; status: string; mintTxHash: string | null; hasAttestation: boolean; }
export interface CircleCctpBurnReceipt { burnTxHash: string; sourceDomain: number; destinationDomain: number; recipient: string; amount: string; confirmed?: boolean | null; }
export interface CircleCctpMintReceipt { mintTxHash: string; destinationDomain: number; alreadyMinted?: boolean | null; }
export interface CctpBurnCheck { status: string; ready: boolean; alreadyMinted?: boolean; }
export interface KeptCctpBurn { burnTxHash: string; recipient: string; amountMicroUnits: number; createdAt: string; ready: boolean; }
export interface KeptGatewayTransfer { transferId: string; recipient: string; amountMicroUnits: number; feeUsdc: string | null; status: string; mintTxHash: string | null; createdAt: string; }
export interface ArcBridges { cctpBurns: KeptCctpBurn[]; gatewayTransfers: KeptGatewayTransfer[]; }

export const SECURITY_PROFILE_META: Record<SecurityProfile, { title: string; summary: string; allowed: string[]; blocked: string[] }> = {
  localOnly: {
    title: "Local PC only", summary: "Blocks all cloud AI and cloud wallets. Only models on this PC, Connected Apps that use them, and downloads you start are allowed.",
    allowed: ["Chat with built-in models and local servers on this PC", "Connected Apps sent to this PC for free, with Privacy Shield", "Local folders, Obsidian notes, and model downloads you start"],
    blocked: ["NEAR, Venice, Boundless, and zkAPI", "Cloud wallet balances and paid Connected Apps", "Cloud integrations, and telling providers you use Cloak"],
  },
  anonCloud: {
    title: "zkAPI only", summary: "Allows models on this PC plus zkAPI only. Tor, Cover Traffic, and prompt rewriting on this PC stay on. Providers tied to an account or a single wallet are blocked.",
    allowed: ["Everything in Local PC only", "zkAPI, paying with a fresh one-time key over Tor", "Connected Apps sent to this PC for free, or to zkAPI"],
    blocked: ["NEAR, which needs an account, and Venice and Boundless, which pay from one wallet", "Cloud traffic without Tor, and turning off Cover Traffic or prompt rewriting", "Telling providers you use Cloak, and integrations that can identify you"],
  },
  privateCloud: {
    title: "Cloud allowed", summary: "Allows models on this PC plus NEAR, Venice, Boundless, and zkAPI, and Connected Apps on any route. Each provider has its own privacy protections and way to pay.",
    allowed: ["This PC plus NEAR, Venice, Boundless, and zkAPI, each with its own protections", "Connected Apps on every route, local or cloud, with Cloak Firewall", "Tor for any provider, and checks that NEAR replies are signed"],
    blocked: ["Nothing is blocked. Each provider still keeps its own privacy, proof, and spending rules."],
  },
};
export const FIREWALL_PRESET_META: Record<FirewallPreset, { title: string; summary: string; bullets: string[] }> = {
  standard: { title: "Standard", summary: "Blocks secrets, replaces personal details, and caps daily spend. Local AI and NEAR stay fast.", bullets: ["Secrets blocked, with an alert banner", "Personal details and private words replaced, daily spend cap on", "Local AI and NEAR go direct, Boundless and Venice over Tor"] },
  strict: { title: "Strict", summary: "Sends every cloud request over Tor and blocks NEAR replies that aren't signed.", bullets: ["Everything in Standard", "NEAR, Boundless and Venice over Tor", "NEAR replies without a valid signature blocked"] },
  paranoid: { title: "Paranoid", summary: "Limits cloud access to zkAPI only, with Tor, Cover traffic and Clipboard Secret Guard on.", bullets: ["Everything in Strict", "Cloud access limited to zkAPI only", "Cover traffic and Clipboard Secret Guard on"] },
};
export const DOOR_ROUTE_META: Record<DoorRoute, { label: string; shortLabel: string }> = {
  local: { label: "Local AI", shortLabel: "On this PC" }, near: { label: "NEAR TEE", shortLabel: "NEAR" },
  venice: { label: "Direct Venice", shortLabel: "Venice" }, tempo: { label: "Boundless Tempo", shortLabel: "Boundless" },
  surplus: { label: "Surplus", shortLabel: "Surplus" }, zkapi: { label: "zkAPI", shortLabel: "zkAPI" },
  prime_inference: { label: "Prime Inference", shortLabel: "Prime" }, openrouter: { label: "OpenRouter", shortLabel: "OpenRouter" },
  engy: { label: "Engy (SN53)", shortLabel: "Engy" }, deepinfra: { label: "DeepInfra", shortLabel: "DeepInfra" },
  akashml: { label: "AkashML", shortLabel: "AkashML" }, chutes: { label: "Chutes (SN64)", shortLabel: "Chutes" },
};
export const routeAllowedInProfile = (route: DoorRoute, profile: SecurityProfile) => route === "local" || (route === "zkapi" ? profile !== "localOnly" : profile === "privateCloud");
export const routeRewords = (route: DoorRoute) => route === "zkapi" || route === "venice" || route === "tempo" || route === "surplus";
export const enforcesPromptRewriting = (profile: SecurityProfile) => profile === "anonCloud";

export function formatMicroUsd(microUsd: number): string {
  if (!Number.isFinite(microUsd)) return "$0.00";
  const sign = microUsd < 0 ? "-" : "", dollars = Math.abs(microUsd) / 1_000_000;
  return dollars === 0 ? "$0.00" : dollars < 0.0001 ? `${sign}<$0.0001` : `${sign}$${dollars.toFixed(dollars < 0.01 ? 4 : 2)}`;
}
function microsFromDigits(whole: string, fraction: string): number | null {
  if (!/^\d+$/.test(whole) || !/^\d{0,6}$/.test(fraction)) return null;
  const micros = BigInt(whole) * 1_000_000n + BigInt(fraction.padEnd(6, "0"));
  return micros <= BigInt(Number.MAX_SAFE_INTEGER) ? Number(micros) : null;
}
export function parseUsdToMicro(raw: string): number | null {
  const m = /^(\d+)(?:\.(\d{1,6}))?$/.exec(raw.trim().replace(/^\$/, ""));
  return m ? microsFromDigits(m[1], m[2] ?? "") : null;
}
export function parseArcUsd(raw: string): number | null {
  const text = raw.trim().replace(/^\$/, "").replaceAll(",", ""), parts = text.split(".");
  return !text || parts.length > 2 ? null : microsFromDigits(parts[0] || "0", parts[1] ?? "");
}
export function parseTopUpUsd(raw: string): number | null {
  const parts = raw.trim().replace(/^\$/, "").split(".");
  if (parts.length > 2) return null;
  const micros = microsFromDigits(parts[0], parts[1] ?? "");
  return micros !== null && micros > 0 ? micros : null;
}
export function exactUsd(micros: number): string {
  if (!Number.isFinite(micros)) return "$0.00";
  const safe = Math.max(0, Math.trunc(micros));
  return `$${Math.floor(safe / 1_000_000)}.${String(safe % 1_000_000).padStart(6, "0").replace(/0{1,4}$/, "")}`;
}
export function dollarsToCents(dollars: number): string {
  if (!Number.isFinite(dollars)) return "$0.00";
  if (dollars > 0 && dollars < 0.01) return "<$0.01";
  if (dollars < 0 && dollars > -0.01) return "-<$0.01";
  return dollars.toLocaleString("en-US", { style: "currency", currency: "USD" });
}
const WEI_PER_ETH = 10n ** 18n;
export function ethText(wei: string, up = false): string | null {
  if (!/^\d+$/.test(wei)) return null;
  const unit = 10n ** 12n, value = BigInt(wei), rest = value % unit;
  let micro = value / unit;
  if (up ? rest > 0n : rest * 2n > unit || (rest * 2n === unit && micro % 2n === 1n)) micro += 1n;
  if (value > 0n && micro === 0n) return "<0.000001 ETH";
  const frac = (micro % 1_000_000n).toString().padStart(6, "0").replace(/0+$/, "");
  return `${(micro / 1_000_000n).toLocaleString("en-US")}${frac ? `.${frac}` : ""} ETH`;
}
export const ethTextGwei = (gwei: number) =>
  !Number.isFinite(gwei) || gwei < 0 ? "0 ETH" : (ethText((BigInt(Math.trunc(gwei)) * 1_000_000_000n).toString()) as string);
export function ethExact(wei: string): string | null {
  if (!/^\d+$/.test(wei)) return null;
  const value = BigInt(wei), frac = (value % WEI_PER_ETH).toString().padStart(18, "0").replace(/0+$/, "");
  return `${value / WEI_PER_ETH}${frac ? `.${frac}` : ""}`;
}
export function weiFromEth(typed: string): string | null {
  const m = /^(\d*)(?:\.(\d{0,18}))?$/.exec(typed.trim());
  return m ? `${m[1]}${(m[2] ?? "").padEnd(18, "0")}`.replace(/^0+/, "") || null : null;
}
export function parseDepositDollars(text: string): { micros: number | null; over50: boolean } {
  const m = /^(\d+)(?:\.(\d{0,6}))?$/.exec(text.trim().replaceAll("$", ""));
  const micros = m ? microsFromDigits(m[1], m[2] ?? "") : null;
  return { micros: micros !== null && micros > 0 && micros <= 1_000_000_000_000 ? micros : null, over50: m !== null && (micros === null || micros > 50_000_000) };
}
export const zkapiBand = (expiryTs: number, nowMs: number): "far" | "near" | "due" => {
  const left = expiryTs * 1000 - nowMs;
  return left <= 0 ? "due" : left <= 10 * 86_400_000 ? "near" : "far";
};
export function zkapiConfirmBlock(status: ZkApiWalletStatusDto, route: ZkApiRoute, quote: ZkApiQuote): string | null {
  const chain = status.wallet.view.chain;
  if (!chain || !/^\d+$/.test(chain.balanceWei)) return null;
  const balance = BigInt(chain.balanceWei);
  if (route !== "return" && chain.paused) return "Paused by operator";
  if (route === "withdrawal") return /^\d+$/.test(quote.requiredFeeWei) && balance < BigInt(quote.requiredFeeWei) ? "Not enough ETH for the fee" : null;
  if (!/^\d+$/.test(quote.requiredTotalWei)) return null;
  const total = BigInt(quote.requiredTotalWei);
  return balance < total ? `Not enough ETH: ${ethText((total - balance).toString(), true)} more needed` : null;
}
export function zkapiQuoteDollars(quote: ZkApiQuote, wei: string): number | null {
  if (quote.inputMicroUsd === null || !/^\d+$/.test(quote.principalWei) || !/^\d+$/.test(wei)) return null;
  const principal = BigInt(quote.principalWei);
  return principal === 0n ? null : Number((BigInt(quote.inputMicroUsd) * BigInt(wei) * 1_000n) / principal) / 1e9;
}
export const formatMicroUsdInput = (microUsd: number) => (microUsd / 1_000_000).toFixed(2);
export function formatRelativeTime(iso: string): string {
  const parsed = Date.parse(iso);
  if (!Number.isFinite(parsed)) return "Unknown";
  const s = Math.floor((Date.now() - parsed) / 1000);
  return s < 60 ? "just now" : s < 3600 ? `${Math.floor(s / 60)}m ago` : s < 86400 ? `${Math.floor(s / 3600)}h ago` : `${Math.floor(s / 86400)}d ago`;
}

// Trust & Proofs
export interface ReceiptSignature { kind: "provider_tee" | "gateway" | "unverified"; verified: boolean; signingAlgo?: string; signingAddress?: string; requestHash?: string; responseHash?: string; chatId?: string; }
export interface CloudUsageReceipt {
  fundingKind: "wallet_payment" | "account_credit" | (string & {}); costSource: "reported" | "estimated" | "unknown" | (string & {});
  status: "settled" | "estimated" | "unresolved" | (string & {}); promptTokens?: number | null; completionTokens?: number | null;
  totalTokens?: number | null; computeValueMicroUSD?: number | null; diemCreditsMicroUSD?: number | null;
  usdCreditsMicroUSD?: number | null; ethSpentGwei?: number | null; railLabel?: string | null; note?: string | null;
}
export interface CloudReceipt {
  receiptID: string; sentAt: string; providerName: string; modelName: string; destination: string; transport: string;
  rewrittenLocally: boolean; replacementCount: number; replacedKinds: string[]; restoredPlaceholderCount: number;
  outgoingTextSHA256: string; priorTurnCount: number; spendingMethod: string; spendingDetail: string;
  degradedNotice?: string; nearSignature?: ReceiptSignature; usage?: CloudUsageReceipt;
}
export interface HardwareCheck { checkedAt: string; modelServers: number; gpus: number; tlsProtocol: string | null; tlsCipherSuite: string | null; tlsKeyExchange: string | null; postQuantum: boolean; viaTor: boolean; }
export interface CryptoSession { recordedAt: string; viaTor: boolean; tlsProtocol: string; tlsKeyExchange: string; }
export interface HardwareTrust { allowsNear: boolean; model: string; nearTor: boolean; torRunning: boolean; helperInstalled: boolean; requireSignature: boolean; freshness: ProofFreshness; check: HardwareCheck | null; checkStop: string | null; sessions: CryptoSession[]; }
export interface CodeSignature { status: SignatureStatus; detail: string; signer: string | null; thumbprint: string | null; }
export interface VerificationCommand { label: string; command: string; }
export interface ReleaseTrust { version: string; binarySha256: string | null; signature: CodeSignature; updateKeyId: string | null; commands: VerificationCommand[]; }
export type ExpiryTrust = { state: "off" | "notRunning" | "noDeposit" } | { state: "deposit"; expiresAt: string } | { state: "unreadable"; reason: string };
export interface ExpiryReminderDto { tag: "10d" | "7d" | "5d" | "2d" | "1d"; fireAt: string; title: string; }
export interface VeniceKeyExpiryCareDto { expiresAt: string; status: ExpiryScheduleStatus; detail: string; reminders: ExpiryReminderDto[]; }
export interface ExpiryCareDto { status: ExpiryScheduleStatus; scheduledCount: number; expectedCount: number; detail: string; autoWithdrawBeforeExpiry: boolean; reminders: ExpiryReminderDto[]; veniceKeyExpiry?: VeniceKeyExpiryCareDto; }
export interface TrustProofsSnapshotDto { profile: SecurityProfile; hardware: HardwareTrust; release: ReleaseTrust; expiry: ExpiryTrust; expiryCare: ExpiryCareDto; receipts: CloudReceipt[]; }
export interface ExportTrustBundleResultDto { fileName: string; bundleSha256: string; entryCount: number; }
export type VerifyReceiptBundleResultDto = { fileName: string; usageSummary?: string } & ({ outcome: "intact"; entryCount: number; release: string; bundleSha256: string } | { outcome: "altered" | "unsupported" | "unreadable" | "tooLarge" });
export interface ExpiryTestAlertResultDto { ok: boolean; message: string; }

// Parity DTOs (Surplus, Cost Estimates, Inbox, AI Profile, Permissions, Account, Companion)
export interface VeniceTopUpGuard { amountMicroUsd: number; beforeUsdcMicroUsd: number | null; beforeCreditMicroUsd: number | null; startedAtUnix: number; }
export interface SurplusPaymentGuard { address: string | null; beforeUsdcMicroUsd: number | null; amountMicroUsd: number; expiresAtUnix: number; checkedUnchanged: boolean; scheme?: string | null; nonce?: string | null; }
export interface SurplusTurnReceipt {
  requestedModel: string | null; actualModel: string | null; provider: string | null; providerFamily: string | null;
  requestId: string | null; marketplaceAttempts: number | null; routingDecisionMs: number | null;
  buyerCostMicroUsd: number | null; listCostMicroUsd: number | null; costUsd: string | null;
  discountPct: number | null; paymentScheme: SurplusPaymentScheme | null; adaptedParams: string | null; modelMismatch: boolean;
}
export interface SurplusUpstreamProvider { id: string; name: string; trusted: boolean; zdr: boolean; privacyLevel: string | null; }
export interface SurplusProviderCatalog { zdrRoutingAvailable: boolean; minPrivacyAvailable: boolean; providers: SurplusUpstreamProvider[]; }
export interface SurplusPermit2Status { address: string; usdcBalanceMicroUsd: number; ethBalanceWei: string; allowanceMicroUsd: number; approved: boolean; }
export interface SurplusRouteProbeResult { ok: boolean; model: string; latencyMs: number; receipt: SurplusTurnReceipt | null; summary: string; }
export interface AppSettingsPatch {
  doorPaused?: boolean; localVoiceAutoSpeak?: boolean; localUseDownloadedVoice?: boolean;
  responseEffort?: ResponseEffort; freeMemory?: FreeMemory; unfilteredLocal?: boolean;
  doorModel?: string; veniceAllTiers?: boolean; venicePays?: VenicePays; proofFreshness?: ProofFreshness;
  welcomed?: boolean; completedCodingAgentQuickstart?: boolean; quickBarShortcut?: string | null;
  checkUpdatesAutomatically?: boolean; smartPrivatePreset?: SmartPrivatePreset;
  autoWithdrawBeforeExpiry?: boolean; localUseMemory?: boolean; localSyncHermesMemory?: boolean;
  localShareMachineInfo?: boolean; localUseAiProfile?: boolean; acceptWalletTerms?: boolean; acceptAnonFundsTerms?: boolean;
  clearVeniceUncertainTopUp?: boolean; clearSurplusUncertainPayment?: boolean;
  surplusPrivacyLevel?: SurplusPrivacyLevel; surplusRequireZdr?: boolean; surplusTrustedOnly?: boolean;
  surplusRouteObjective?: SurplusRouteObjective; surplusMinDiscountPct?: number | null;
  surplusProviderPin?: string | null; surplusMaxTurnMicroUSD?: number; surplusPreferPermit2Upto?: boolean;
  primeTor?: boolean; primeTeamId?: string | null; primeShowGatewayModels?: boolean;
  openrouterRequireZdr?: boolean; openrouterAllowedHosts?: string[]; openrouterAttribution?: boolean;
  engyRequireZdr?: boolean; engyAllowedRegions?: string[]; engyRequestToploc?: boolean;
  chutesE2eeEnabled?: boolean;
}
export interface CloudCostEstimate {
  route: DoorRoute; model: string; approxInputTokens: number; typicalReplyMinTokens: number; typicalReplyMaxTokens: number;
  lowMicroUSD: number | null; highMicroUSD: number | null; fundingSourceLabel: string; availableCapacityNote: string | null; isCapacityWarning: boolean; displayRange: string;
}
export interface CloudCreditGlance { kind: "zkapiExpiry" | "veniceDiem" | "veniceKey" | "ready" | string; tone: "green" | "amber" | "red" | "neutral"; headline: string; detail: string; actionLabel: string | null; }
export interface CloudActivityExportDto { filename: string; mimeType: string; content: string; }
export interface PrivateInboxItem { id: string; title: string; content: string; source: PrivateInboxSource; sourceLabel: string | null; status: PrivateInboxStatus; promotedTo: string[]; createdAt: string; updatedAt: string; }
export const AI_PROFILE_CATEGORIES: Array<{ id: AiProfileCategory; title: string; hint: string }> = [
  { id: "about_me", title: "About Me", hint: "Role, background, and domain expertise." },
  { id: "how_i_work", title: "How I Work", hint: "Communication style, tools, and formatting preferences." },
  { id: "my_projects", title: "My Projects", hint: "Active workstreams, repos, and long-term goals." },
  { id: "what_ive_learned", title: "What I've Learned", hint: "Notes, principles, and reusable references." },
  { id: "my_instructions", title: "My Instructions", hint: "Standing rules for Local AI responses." },
];
export interface AiProfileEntry { id: string; category: AiProfileCategory; text: string; status: AiProfileEntryStatus; source: string; createdAt: string; updatedAt: string; }
export interface AiProfileData { enabledCategories: AiProfileCategory[]; entries: AiProfileEntry[]; }
export interface KnowledgeSnapshotMeta { id: string; kind: KnowledgeSnapshotKind; label: string; sha256: string; byteLen: number; createdAt: string; }
export interface SecretFirewallDemoResult {
  secretBlocked: boolean; bytesSent: number; detectedSecretKinds: string[]; samplePiiInput: string; maskedPiiOutput: string;
  restoredPiiOutput: string; piiRoundtripExact: boolean; shieldedEntityCount: number; summary: string;
}
export interface UnifiedActivityEntryDto { id: string; timestamp: string; source: "door" | "permission" | "spend" | string; actor: string; status: string; title: string; detail: string; costText?: string | null; }
export interface PermissionGrant {
  id: string; appId: string; appName: string; scope: ContextPermissionScope; duration: PermissionDuration; grantedAt: string;
  expiresAt: string | null; remainingUses: number | null; allowedProfileCategories: AiProfileCategory[];
  allowedOutputFolder?: string | null; inferenceBudgetMicroUsd?: number | null; inferenceSpentMicroUsd?: number;
}
export interface PermissionAuditEntry { id: string; timestamp: string; appId: string; appName: string; scope: ContextPermissionScope; decision: "allowed" | "denied" | "hard_blocked" | "timed_out" | "revoked" | string; detail: string; }
export interface ContextPermissionPrompt { promptId: string; appId: string; appName: string; scope: ContextPermissionScope; scopeTitle: string; detail: string; timeoutSeconds: number; }
export interface ContextPermissionDecision { allowed: boolean; duration: PermissionDuration | null; allowedProfileCategories: AiProfileCategory[]; }
export interface LinkedPrivyWallet { chainType: string; address: string; walletClientType: string; readOnly: boolean; }
export interface LinkedRegentsDevice { deviceId: string; platform: string; label: string; boxPubKeyB64Url: string; lastSeenAtUnix: number; }
export interface RegentsAccountSummary { privyUserId: string; handle: string | null; displayName: string | null; linkedWallets: LinkedPrivyWallet[]; linkedDevices: LinkedRegentsDevice[]; }
export interface RegentsAccountStatusDto { connected: boolean; suspendedByProfile: boolean; allowedInCurrentProfile: boolean; profileNotice: string | null; deviceId: string | null; account: RegentsAccountSummary | null; sessionExpiresAtUnix: number | null; }
export interface PendingDeviceLinkDto { linkId: string; shortCode: string; qrUrl: string; pollIntervalSeconds: number; expiresAtUnix: number; requestedScopes: string[]; }
export type DeviceLinkPollOutcomeDto = { state: "pending"; expiresAtUnix: number } | { state: "approved"; deviceId: string; account: RegentsAccountSummary } | { state: "denied" | "expired" | "consumed" };
export interface RegentsAccountPollResultDto { poll: DeviceLinkPollOutcomeDto; status: RegentsAccountStatusDto; }
export interface PhoneRemoteApprovalDto {
  id: string; kind: string; title: string; summary: string; amountMicroUsd: number; formattedAmount: string;
  sourceRail: string; destinationRail: string; reason: string; status: "pending" | "approved" | "rejected" | "expired" | "cancelled" | string; createdAt: string; expiresAt: string;
}
export interface PhoneTransferDto { id: string; threadId: string; title: string; messageCount: number; preview: string; }
export interface PhonePairedDeviceDto { name: string; id: string; deviceKind: string; capabilities: string[]; hasPublicKey?: boolean; }
export interface PhoneCompanionStatusDto {
  available: boolean; deviceName: string; detectedLanOrigin: string | null; savedTailscaleOrigin: string | null; fingerprint: string;
  pairedDeviceName: string | null; pendingDeviceName: string | null; requestId: string | null; inviting: boolean;
  hasGuardianBundle: boolean; outboxCount: number; inbox: PhoneTransferDto[]; approvals: PhoneRemoteApprovalDto[]; devices?: PhonePairedDeviceDto[]; problem: string | null;
}
export interface PhonePairingInviteDto { url: string; invite: string; lanOrigin: string | null; tailscaleOrigin: string | null; fingerprint: string; expiresAt: string; }
export type NetworkTorState = "on" | "starting" | "off";
export type NetworkPolicyVerdict = "quiet" | "torActive" | "directActive" | "torOnlyDirectLeak" | "localOnlyLeak";
export interface NetworkExternalSocketDto { pid: number; processName: string; remoteAddress: string; remotePort: number; isTor: boolean; }
export interface NetworkProcessSampleDto { pid: number; name: string; isTor: boolean; uploadBps: number; downloadBps: number; totalUpload: number; totalDownload: number; externalSocketCount: number; }
export interface NetworkTelemetrySnapshotDto {
  uploadBps: number; downloadBps: number; torUploadBps: number; torDownloadBps: number; directUploadBps: number; directDownloadBps: number;
  totalUploadBytes: number; totalDownloadBytes: number; torTotalUploadBytes: number; torTotalDownloadBytes: number;
  directTotalUploadBytes: number; directTotalDownloadBytes: number; txHistory: number[]; rxHistory: number[];
  torState: NetworkTorState; cloudTorRunning: boolean; walletTorRunning: boolean; policyProfile: SecurityProfile | string; verdict: NetworkPolicyVerdict;
  anomalyMessage: string | null; processes: NetworkProcessSampleDto[]; externalSockets: NetworkExternalSocketDto[];
  watcherActive: boolean; backend: string;
}

// Taskmarket (Local Work)
export type TaskmarketActionPolicy = "allowed" | "ask" | "ownerOnly" | "unsupported";
export type TaskmarketOutcomeTrack = "notStarted" | "pending" | "confirmed" | "uncertain" | "failed" | "notApplicable";
export type TaskmarketOpKind =
  | "createTask" | "claimTask" | "submitWork" | "acceptSubmission" | "acceptSubmissions"
  | "releaseTask" | "rejectDelivery" | "rejectSubmission" | "requestRevision"
  | "settleTask" | "refundExpired" | "requesterTimeout" | "forfeitClaim"
  | "cancelTask" | "rateTask" | "declineHire" | "startReview"
  | "setWithdrawalAddress" | "withdraw";
export type TaskmarketOpPhase = "prepared" | "approved" | "challengeRequested" | "paymentSigned" | "dispatched" | "reconciling" | "completed" | "failed" | "cancelled";
export interface TaskmarketPlatformIsolation { platform: string; available: string[]; untrustedCommandChecksEnabled: boolean; note: string; }
export interface TaskmarketWithdrawalPin { chainId: number; pinnedAddress: string; pinnedAt: string; }
export interface TaskmarketGrantDto { allowedCategories: string[]; rollingFeeAllowanceMicroUsd: number; feeSpentMicroUsd: number; expiresAt: string | null; maxActiveCommitments: number; allowBrowse: boolean; allowPrepare: boolean; askClaim: boolean; askSubmit: boolean; askFund: boolean; askAccept: boolean; askReject: boolean; askRelease: boolean; allowStake: boolean; allowPaidBids: boolean; }
export interface TaskmarketConfigDto { enabled: boolean; paused: boolean; adapter: "directApi" | "bundledCli"; baseUrl: string; chainId: number; securityProfile: SecurityProfile; requireTor: boolean; torSocksPort: number | null; torSocksUnixPath?: string | null; requireBiometricOnFinancialOps: boolean; computePolicy: "localOnly" | "privateCloudAllowed"; wallet: { walletAddress: string | null; singleAuthoritativeComputer: boolean; dedicatedTaskmarketWallet: boolean }; grant: TaskmarketGrantDto; escrowAuthority: { requirePerTaskApproval: boolean; maxSingleEscrowMicroUsd: number }; withdrawalPins: Record<string, TaskmarketWithdrawalPin>; bundledCliPath: string | null; bundledCliWalletDir: string | null; }
export interface TaskmarketOperationDto { opId: string; kind: TaskmarketOpKind; phase: TaskmarketOpPhase; chainId: number; taskId: string | null; workerAddress: string | null; submissionId: string | null; artifactId: string | null; artifactIds?: string[]; approvedArtifactSha256: string | null; idempotencyKey: string; requestPath: string; approvalSummary: string; exactEffect: string; approvedByHuman: boolean; biometricVerified?: boolean; approvedAt: string | null; approvedMaxMicroUsd: number; escrowMicroUsd: number; feeCeilingMicroUsd: number; paymentTxHash: string | null; remoteIntentId?: string | null; remoteIntentStatus?: string | null; refundTxHash?: string | null; paymentOutcome: TaskmarketOutcomeTrack; taskActionOutcome: TaskmarketOutcomeTrack; indexingOutcome: TaskmarketOutcomeTrack; refundOutcome: TaskmarketOutcomeTrack; userMessage: string | null; lastError: string | null; responseJson?: unknown; createdAt: string; updatedAt: string; }
export interface TaskmarketArtifactLeakScanDto { passed: boolean; secretCount: number; piiCount: number; binaryUnscanned?: boolean; findings: string[]; }
export interface TaskmarketStagedArtifactDto { artifactId: string; taskId: string; fileName: string; mimeType: string; role: string; stagedPath: string; sizeBytes: number; frozenSha256: string; frozenKeccak256?: string; checkReport: { passed: boolean; hasUnsupported: boolean; results: Array<{ check: string; status: "passed" | "failed" | "unsupported"; detail: string }>; checkedAt: string }; leakScan?: TaskmarketArtifactLeakScanDto; verificationLevel: "localBytesChecked" | "apiManifestMatched" | "chainCommitmentVerified"; uploadedKey: string | null; uploadedAt?: string | null; createdAt: string; }
export interface TaskmarketBriefSafetyDto { flagged: boolean; riskLevel: string; reasons: string[]; }
export interface TaskmarketEligibilityDto { eligible: boolean; reasons: string[]; }
export interface TaskmarketSettlementTermsDto { requester: string | null; requesterDisplayName: string | null; requesterActorType: string | null; reviewWindowSecs: number | null; decisionWindowSecs: number | null; maxRevisions: number | null; rejectOutcome: string | null; rejectFeeBps: number | null; releaseAllowed: boolean | null; releaseGraceBps: number | null; escrowTxHash: string | null; webUrl: string; evaluator?: string | null; reviewDeadline?: string | null; decisionDeadline?: string | null; }
export interface TaskmarketRichTaskSummaryDto { id: string; referenceCode: string | null; title: string; descriptionPreview: string; chainId: number | null; category: string | null; tags: string[]; rewardMicroUsd: number; netRewardMicroUsd: number; netRewardUnknown?: boolean; platformFeeBps: number; evaluatorFeeBps: number; estimatedWorkerUsdBonus: number; estimatedWorkerDreamsBonus: number; hasSponsoredRewards: boolean; mode: string | null; status: string | null; phase: string | null; submissionCount: number; pitchCount: number; auctionBidCount: number; currentAuctionPrice: number | null; awardCount: number; submissionWindowOpen: boolean; claimedBy: string | null; expiryRemainingSecs: number | null; eligibility: TaskmarketEligibilityDto; settlement: TaskmarketSettlementTermsDto; briefSafety: TaskmarketBriefSafetyDto; }
export interface TaskmarketRichTaskDetailDto extends TaskmarketRichTaskSummaryDto { description: string; feedback: string | null; checks: Array<Record<string, unknown>>; metricDescription: string | null; metricTarget: string | null; pendingActions: string[]; raw: unknown; }
export interface TaskmarketWalletBalanceDto { chainId: number; walletAddress: string; nativeSymbol: string; nativeWei: string; stableSymbol: string; stableMicroUsd: number; rpcError: string | null; }
export interface TaskmarketIsolatedWorkspaceDto { taskId: string; workspacePath: string; briefPath: string; checksPath: string; promptSeed: string; }
export interface TaskmarketModelRecommendationDto { category: string; modelId: string; adapterId: string | null; rationale: string; estimatedComputeCostUsd: number; estimatedLatencySecs: number; fitsHardware: boolean; installed: boolean; missingCapability: string | null; }
export interface TaskmarketPlaybookEntryDto { id: string; taskId: string; category: string; tags: string[]; modelId: string; adapterId: string | null; accepted: boolean; rating: number; netRewardMicroUsd: number; bonusMicroUsd: number; cloudSpendMicroUsd: number; feesMicroUsd: number; trueNetProfitMicroUsd: number; computeSecs: number; winningNotes: string; recordedAt: string; }
export interface TaskmarketModelTrackRecordDto { modelId: string; adapterId: string | null; category: string; attempts: number; accepted: number; acceptRatePct: number; avgRating: number; totalNetProfitMicroUsd: number; netUsdPerHour: number; }
export interface TaskmarketEventDto { id: string; kind: string; taskId: string | null; address: string | null; chainId: number | null; createdAt: string | null; payload: unknown; }
export interface TaskmarketWalletStatusDto { configured: boolean; walletAddress: string | null; keyStoredInVault: boolean; dedicatedTaskmarketWallet: boolean; secretBacking: string; }
export interface TaskmarketSubmissionSummaryDto { submissionId: string | null; workerAddress: string | null; status: string | null; rejectedAt?: string | null; isRejected?: boolean; submittedAt: string | null; artifactCount: number; artifacts: Array<Record<string, unknown>>; }
export interface TaskmarketSubmissionListDto { taskId: string; count: number; submissions: TaskmarketSubmissionSummaryDto[]; raw?: unknown; }
export interface TaskmarketSubmissionArtifactDto { key: string | null; fileName: string | null; mimeType: string | null; sizeBytes: number | null; role: string | null; kind?: string | null; sha256: string | null; keccak256?: string | null; hasSha256: boolean; }
export interface TaskmarketSubmissionManifestDto { taskId: string; submissionId: string; artifacts: TaskmarketSubmissionArtifactDto[]; allArtifactsHaveSha256: boolean; deliverableHash?: string | null; computedManifestHash?: string | null; hashFunction?: string | null; submitTxHash?: string | null; commitmentVerified?: boolean; verificationLevel?: "localBytesChecked" | "apiManifestMatched" | "chainCommitmentVerified"; raw?: unknown; }
export interface TaskmarketLegalPolicyLinkDto { key: string; url: string; version?: string | null; sha256?: string | null; }
export interface TaskmarketLegalStatusDto { accepted: boolean; hasLocalReceipt: boolean; walletAddress: string | null; currentBundleVersion: string | null; currentBundleDigest: string | null; localBundleDigest: string | null; policies: TaskmarketLegalPolicyLinkDto[]; }
export interface TaskmarketActionQueueItemDto { taskId?: string; command?: string; action?: string; priority?: string; reason?: string; }
export interface TaskmarketActionQueueDto { address?: string; items?: TaskmarketActionQueueItemDto[]; }
export interface TaskmarketSnapshotDto { config: TaskmarketConfigDto; networkGate: { allowed: boolean; securityProfile: SecurityProfile; requireTor: boolean; torSocksPort: number | null; torSocksUnixPath?: string | null; computePolicy: "localOnly" | "privateCloudAllowed"; reason: string | null }; capabilities: { browse: TaskmarketActionPolicy; prepare: TaskmarketActionPolicy; claim: TaskmarketActionPolicy; submit: TaskmarketActionPolicy; fund: TaskmarketActionPolicy; accept: TaskmarketActionPolicy; reject: TaskmarketActionPolicy; release: TaskmarketActionPolicy; stake: TaskmarketActionPolicy; paidBid: TaskmarketActionPolicy; withdraw: TaskmarketActionPolicy; xmtpEnabled: boolean }; walletStatus?: TaskmarketWalletStatusDto; operations: TaskmarketOperationDto[]; artifacts: TaskmarketStagedArtifactDto[]; events: TaskmarketEventDto[]; queuedNotificationIds: string[]; spendSnapshot: SpendSnapshot; lastSpendPersistenceError: string | null; modelLeaderboard: TaskmarketModelTrackRecordDto[]; playbookCount: number; hasLegalReceipt?: boolean; platformIsolation?: TaskmarketPlatformIsolation; }
