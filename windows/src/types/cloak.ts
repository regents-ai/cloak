// TypeScript DTOs mirroring `windows/src-tauri/src/contract.rs` (`camelCase` JSON).
export type SecurityProfile = "localOnly" | "anonCloud" | "privateCloud";
export type FirewallPreset = "standard" | "strict" | "paranoid";
export type FirewallRewriteMode = "review" | "automatic" | "off";
export type DoorRoute = "local" | "near" | "venice" | "tempo" | "surplus" | "zkapi" | "prime_inference" | "openrouter" | "engy" | "deepinfra" | "akashml" | "chutes" | "phala" | "orbio_incognito" | "orbio_gateway" | "opengradient_private" | "opengradient_verified";
export type TripwireDecision = "block" | "scrubAndSend" | "rerouteLocal";
export type ProjectRoutePreference = "keepCurrent" | DoorRoute;
export type ChatAttachmentKind = "text" | "pdf" | "document" | "image" | "audio" | "video";
export type ChatTurnFailure = "notSent" | "mayHaveSent";
export type ResponseEffort = "low" | "medium" | "high";
export type VenicePays = "wallet" | "key";
export type ProofFreshness = "everyMessage" | "tenMinutes" | "oneHour";
export type FreeMemory = "twoMinutes" | "fiveMinutes" | "fifteenMinutes" | "oneHour" | "never";
export type SmartPrivatePreset = "fast" | "coding" | "reasoning";
export type VaultWalletKind = "tempo" | "venice" | "surplus" | "arc" | "opengradient" | "zkapi";
export type BridgeAsset = "arcUSDC" | "baseUSDC" | "tempoUSDCe" | "ethereumETH";
export type StopPart = "tor" | "vm";
export type VoiceNoteSource = "liveMic" | "importedAudio";
export type ZkApiRoute = "funding" | "withdrawal" | "return";
export type SignatureStatus = "signed" | "unsigned" | "altered" | "untrusted" | "unverified";
export type ExpiryScheduleStatus = "scheduled" | "cleared" | "refused" | "failed" | "unverified";
export type SurplusPrivacyLevel = "none" | "seller_private" | "zero_retention" | "confidential";
export type SurplusRouteObjective = "price" | "latency" | "reliability" | "cache";
export type PrivateInboxStatus = "inbox" | "triaged" | "archived";
export type AiProfileCategory = "about_me" | "how_i_work" | "my_projects" | "what_ive_learned" | "my_instructions";
export type KnowledgeSnapshotKind = "memory" | "profile" | "inbox" | "projects" | "combined";
export type ContextPermissionScope = "read_library_files" | "read_ai_profile" | "read_memory" | "read_projects" | "write_drafts" | "read_financial_info" | "external_publication";
export type PermissionDuration = "once" | "one_hour" | "until_revoked";
export type NetworkPolicyVerdict = "quiet" | "torActive" | "directActive" | "authorizedProvisioning" | "authorizedP2pTransfer" | "authorizedModelSharing" | "torOnlyDirectLeak" | "localOnlyLeak" | "offlineSessionLeak";
export type TaskmarketActionPolicy = "allowed" | "ask" | "ownerOnly" | "unsupported";
export type TaskmarketOutcomeTrack = "notStarted" | "pending" | "confirmed" | "uncertain" | "failed" | "notApplicable";
export type TaskmarketOpKind =
  | "createTask" | "claimTask" | "submitWork" | "acceptSubmission" | "acceptSubmissions"
  | "releaseTask" | "rejectDelivery" | "rejectSubmission" | "requestRevision"
  | "settleTask" | "refundExpired" | "requesterTimeout" | "forfeitClaim"
  | "cancelTask" | "rateTask" | "declineHire" | "startReview"
  | "setWithdrawalAddress" | "withdraw";
export type TaskmarketOpPhase = "prepared" | "approved" | "challengeRequested" | "paymentSigned" | "dispatched" | "reconciling" | "completed" | "failed" | "cancelled";

type Timestamped = { id: string; createdAt: string; updatedAt: string };
type SpendCounts = { reportedCount: number; estimatedCount: number; unresolvedCount: number };
export interface SpendSnapshot { spentTodayMicroUsd: number; reservedMicroUsd: number; spentThisMonthMicroUsd: number; reservedThisMonthMicroUsd: number; corruptLedgerReason: string | null; quarantinedFile: string | null; recentReceipts: SpendReceiptDto[]; corruption?: { quarantinedFile?: string | null; reason: string } | null; }
type BridgeAmounts = { requestId: string; origin: BridgeAsset; destination: BridgeAsset; amountInFormatted: string; amountInSymbol: string; amountOutFormatted: string; amountOutSymbol: string; feeUsd: string };
type ExpiryReminder = { tag: "10d" | "7d" | "5d" | "2d" | "1d"; fireAt: string; title: string };
type RegentsAccountSummary = { privyUserId: string; handle: string | null; displayName: string | null; linkedWallets: Array<{ chainType: string; address: string; readOnly: boolean }>; linkedDevices: Array<{ deviceId: string; platform: string; label: string }> };

export interface SecretBackingDto { backingLabel: string; degradedFallback: boolean; warning?: string | null; }
export type FirewallSettingsSnapshot = Record<"blockSecrets" | "tripwireHud" | "maskEntities" | "neuralPiiFailurePolicyIsBlock" | "tokenTor" | "nearTor" | "nearRequireSignature" | "cover" | "clipboardSecretGuard" | "boundlessAttribution", boolean> & { securityProfile: SecurityProfile; rewriteMode: FirewallRewriteMode };
export type FirewallRulePatch = Partial<Omit<FirewallSettingsSnapshot, "securityProfile">> & { neuralPii?: boolean; privateWords?: string };
export interface NeuralPiiStatusSnapshot { status: { state: "notDownloaded" | "installed" | "downloading" | "loading" | "ready" } | { state: "failed"; message: string }; totalBytes: number; formattedSize: string; modelVersion: string; isInstalledOnDisk: boolean; buildInfo: string | null; }
export interface OfflineVoiceStatusDto { state: "notDownloaded" | "downloading" | "paused" | "installed" | "failed"; downloadedBytes: number; totalBytes: number; currentFile: string | null; error: string | null; modelId: string; revision: string; loaded: boolean; }
export interface SpendPolicyDto { enabled: boolean; dailyLimitMicroUsd: number; monthlyLimitMicroUsd: number | null; perCallLimitMicroUsd: number; allowedNetworks: string[]; }
export interface SpendPolicyPatch { enabled?: boolean; dailyLimitMicroUsd?: number; monthlyLimitMicroUsd?: number; clearMonthlyLimit?: boolean; perCallLimitMicroUsd?: number; allowedNetworks?: string[]; }
export interface SpendReceiptDto { id: string; timestamp: string; service: string; provider?: string; network: string; asset: string; fundingKind?: "walletPayment" | "accountCredit"; costSource?: "reported" | "estimated" | "unknown"; leavesThisPc: string; authorizedMaxMicroUsd: number; actualChargeMicroUsd: number | null; diemCreditsMicroUsd?: number | null; railLabel?: string; usageDetailSummary?: string | null; status: string; }
export interface CloudSpendSummaryDto extends SpendCounts { timeframe: string; diemCreditsMicroUsd: number; accountCreditsUsdMicroUsd: number; walletStablecoinMicroUsd: number; totalComputeMicroUsd: number; providerBreakdowns: Array<SpendCounts & { providerId: string; providerName: string; requestCount: number; diemMicroUsd: number; walletStablecoinMicroUsd: number; totalComputeMicroUsd: number; shareOfCompute: number }>; }
export interface ProjectProfileDto extends Timestamped { name: string; approvedFolders: string[]; privateTerms: string; route: ProjectRoutePreference; doorModelOverride: string; localNotes: string; }
export type DoorRefusal = { kind: "portTaken"; port: number } | { kind: "address" };
export type DoorState = { state: "closed" } | { state: "open"; port: number } | { state: "refused"; refusal: DoorRefusal };
export interface AppStateSnapshot {
  securityProfile: SecurityProfile; firewallLevel: FirewallPreset | "custom"; firewallSnapshot: FirewallSettingsSnapshot; firewallCustomHighlights: string[];
  doorPort: number; door: DoorState; doorPaused: boolean; defaultRoute: DoorRoute; defaultModel: string; localServerUrl: string | null; doorModel: string;
  smartAutoFailover: boolean; chatModels: Partial<Record<Exclude<DoorRoute, "local">, string>>; privateWords: string;
  localVoiceAutoSpeak: boolean; localUseDownloadedVoice?: boolean; neuralPii?: boolean; responseEffort: ResponseEffort; welcomed: boolean;
  completedCodingAgentQuickstart: boolean; veniceAllTiers: boolean; venicePays: VenicePays; proofFreshness: ProofFreshness; freeMemory: FreeMemory;
  quickBarShortcut: string | null; quickBarRefusal: string | null; checkUpdatesAutomatically: boolean; updateAvailable: string | null; unfilteredLocal: boolean;
  projectProfiles: ProjectProfileDto[]; activeProjectId: string | null; nearShareTraces: boolean; localUseMemory: boolean; localSyncHermesMemory: boolean; localShareMachineInfo: boolean;
  walletTermsAccepted: boolean; walletTermsAcceptedAt: string | null; anonFundsTermsAccepted?: boolean; anonFundsTermsAcceptedAt?: string | null;
  spendSnapshot: SpendSnapshot; spendPolicy: SpendPolicyDto; platform: "windows" | "macos" | "linux"; autoWithdrawBeforeExpiry: boolean;
  surplusPrivacyLevel?: SurplusPrivacyLevel; surplusRequireZdr?: boolean; surplusTrustedOnly?: boolean; surplusRouteObjective?: SurplusRouteObjective;
  surplusMinDiscountPct?: number | null; surplusProviderPin?: string | null; surplusMaxTurnMicroUSD?: number; surplusPreferPermit2Upto?: boolean;
  surplusUncertainPayment?: { address: string | null; beforeUsdcMicroUsd: number | null; amountMicroUsd: number; expiresAtUnix: number; scheme?: string | null; nonce?: string | null } | null;
  veniceUncertainTopUp?: VeniceTopUpGuard | null; localUseAiProfile?: boolean;
  trayCreditGlance?: { kind: "zkapiExpiry" | "veniceDiem" | "veniceKey" | "ready" | string; tone: "green" | "amber" | "red" | "neutral"; headline: string; detail: string; actionLabel: string | null } | null;
  primeTor?: boolean; primeTeamId?: string | null; primeShowGatewayModels?: boolean;
  openrouterRequireZdr?: boolean; openrouterAllowedHosts?: string[]; openrouterAttribution?: boolean;
  engyRequireZdr?: boolean; engyAllowedRegions?: string[]; engyRequestToploc?: boolean;
  chutesE2eeEnabled?: boolean;
  offlineSessionEnforced?: boolean;
  orbioTor?: boolean;
  configLoadError?: string | null; quarantinedConfigPath?: string | null; secretBacking?: SecretBackingDto | null;
}
export interface DetectedCodingTool { id: string; name: string; path: string; wired: boolean; wsl: boolean; linkedAppId?: string | null; contextMcpWired?: boolean; supportsContextMcp?: boolean; }
export interface WireOutcome { toolId: string; toolName: string; mode: string; configPath: string; summary: string; launchHint: string | null; }
export interface ContextMcpWireOutcome { toolId: string; toolName: string; configPath: string; summary: string; }
export interface DoorConnectionCheck { ok: boolean; statusCode?: number; latencyMs: number; modelCount?: number; summary: string; }
export interface ConnectedAppDto {
  id: string; name: string; keyPrefix: string; route: DoorRoute | null; effectiveRoute: DoorRoute; routeBlocked?: boolean; localOnly: boolean; modelOverride: string | null;
  allowedAlternatives: DoorRoute[]; paused: boolean; pinned: boolean; spentTodayMicroUsd: number; reservedTodayMicroUsd: number; spentThisMonthMicroUsd: number; reservedThisMonthMicroUsd: number;
  dailyLimitMicroUsd: number | null; monthlyLimitMicroUsd: number | null; perRequestLimitMicroUsd: number | null; projectId?: string | null; createdAt: string;
  requests?: number; lastUsed?: string | null;
}
export interface PinnedAppDto { id: string; name: string; cloud: { kind: "chooseProvider"; providers: DoorRoute[] } | { kind: "switch"; enabled: boolean; canSwitch: boolean; detail: string }; }
export interface AppRulesDto { localOnly: boolean | null; route: DoorRoute | null; modelOverride: string; allowedAlternatives: DoorRoute[]; dailyLimitMicroUsd: number | null; monthlyLimitMicroUsd: number | null; perRequestLimitMicroUsd: number | null; projectId?: string | null; paused: boolean; }
export interface CreatedAppResponse { app: ConnectedAppDto; oneTimeApiKey: string; }
export interface ActivityEntryDto { id: string; timestamp: string; appName: string; route: DoorRoute; model: string; status: "allowed" | "scrubbed" | "blocked" | string; secretsBlocked: number; entitiesMasked: number; secretKinds: string[]; costMicroUsd: number; costKnown?: boolean; summary: string; destinationHost: string; privacyMode: string; signatureStatus: string | null; redactedWirePreview: string; promptTokens?: number; completionTokens?: number; cachedPromptTokens?: number; cacheWriteTokens?: number; }
export interface ScrubPreviewResult { scrubbed: string; secretCount: number; secretKinds: string[]; entityCount: number; }
export interface ChatAttachment { name: string; text: string; truncated: boolean; kind?: ChatAttachmentKind; detail?: string | null; imageDataBase64?: string | null; imageMimeType?: string | null; }
export interface ChatHistoryMessage { role: "user" | "assistant"; content: string; reworded: string | null; attachments: ChatAttachment[]; }
export type TurnWording = { kind: "asWritten" } | { kind: "original" } | { kind: "reworded"; text: string };
export interface ChatTurnRequest { turnId: string; chatId: string; route: DoorRoute; model: string; prompt: string; wording: TurnWording; history: ChatHistoryMessage[]; attachments: ChatAttachment[]; allowScrubAndSend?: boolean; useRag: boolean; continued?: boolean; reviewed?: string; pays?: VenicePays; allowDegradedNeural?: boolean; }
export interface ReviewMessage { role: "user" | "assistant"; content: string; }
export type ChatTurnReview = { state: "ready"; request: SentRequest; earlier: ReviewMessage[]; fingerprint: string; costEstimate?: CloudCostEstimate | null; degradedPrivacyReason?: string | null } | { state: "blocked"; reason: string; neuralPiiBlocked?: boolean };
export interface RagCitationDto { relativePath: string; citation: string; snippet: string; }
export interface TokenCounts { input: number; output: number; }
export interface ChatTurnResponse {
  id: string; route: DoorRoute; model: string; reply: string; blocked: boolean; blockReason: string | null; failure: ChatTurnFailure | null; stopped: boolean;
  secretKinds: string[]; entitiesMasked: number; costMicroUsd: number; tokens: TokenCounts | null; restoredCount: number; nearSignature: NearSignature | null;
  sentRequest: SentRequest | null; guarantees: string[]; timestamp: string; citations?: RagCitationDto[]; attestationSummary?: string | null;
  surplusReceipt?: SurplusTurnReceipt | null; usageReceipt?: CloudUsageReceipt | null; neuralPiiBlocked?: boolean; degradedPrivacyReason?: string | null;
  phalaReceipt?: PhalaReceipt | null; phalaProof?: PhalaProof | null;
}
export interface PhalaReceipt { id: string; servedAt: number; keyId: string; requestSha256: string; responseSha256: string; upstream: Array<{ sessionId: string; modelId: string; host: string; teeSource: string }>; }
export interface PhalaProof { passedAt: number; keysetDigest: string; notAfter: number; tlsKeySha256: string; appId: string; composeSha256: string; repoUrl: string; repoCommit: string; tlsProtocol: string | null; tlsCipherSuite: string | null; tlsKeyExchange: string | null; hybridPqc: boolean; }
export interface AgentStep { tool: string; detail: string | null; }
export type AgentTaskEnd = { kind: "answered"; answer: string } | { kind: "stopped" } | { kind: "cloakStopped" } | { kind: "unreachable" } | { kind: "failed"; sentence: string | null };
export type NearSignature = ({ state: "modelVerified" | "gatewayVerified"; completion: string; algorithm: string; signerKey: string; requestHash: string; responseHash: string }) | { state: "unavailable"; completion: string | null } | { state: "invalidBlocked" } | { state: "unavailableBlocked" };
export interface SentRequest { turnId: string; sentAt: string; route: DoorRoute; model: string; destination: string; viaTor: boolean; message: string; rewrittenLocally: boolean; maskedCount: number; secretsScrubbed: number; secretKinds: string[]; earlierMessages: number; noteFiles: string[]; spendingMethod: string; spendingDetail: string; }
export interface DiscoveredLocalServerDto { kind: string; baseUrl: string; models: string[]; effortModels: string[]; active: boolean; executionLocality?: "verifiedOnDevice" | "externalLoopbackUnverified"; localityNote?: string; }
export interface RagFolderDto { id: string; path: string; name: string; fileCount: number; chunkCount: number; tagCount: number; wikilinkCount: number; lastIndexedAt: string | null; watching: boolean; }
export interface RagIndexSize { fileCount: number; chunkCount: number; bytes: number; }
export interface RagHitDto { folderId: string; relativePath: string; citation: string; snippet: string; score: number; title: string | null; tags: string[]; wikilinks: string[]; }
export interface ProviderKeyMetadataDto { label?: string | null; creditLimitMicroUsd?: number | null; usageMicroUsd?: number | null; expiresAt?: string | null; isFreeTier?: boolean | null; checkedAt?: string | null; }
export type CloudPrivacyTag = "unlinkable" | "anonNet" | "e2ee" | "attested" | "zdr" | "standard";
export interface PrivacyTagMetaDto { id: CloudPrivacyTag; label: string; tooltip: string; lightHex: string; darkHex: string; }
export interface EvaluatedProviderModeDto { id: string; label: string; runnable: boolean; enforcedTags: CloudPrivacyTag[]; upstreamTags: CloudPrivacyTag[]; nonPrivacyBadge?: string | null; caveat?: string | null; }
export interface EvaluatedProviderTaxonomyDto { providerId: string; modes: EvaluatedProviderModeDto[]; }
export interface EvaluatedPrivacyTaxonomyDto { tags: PrivacyTagMetaDto[]; providers: EvaluatedProviderTaxonomyDto[]; }
export interface ProviderDefinitionDto {
  id: string; displayName: string; doorRoute: DoorRoute; baseUrl: string; torSupport: string; cancellationSemantics: string;
  supportedPlatforms: { macos: boolean; linux: boolean; windows: boolean };
  privacyMatrix: {
    executionLocation: string; accountLinkage: string; plaintextAccess: string; verificationStatus: string;
    retentionPolicy: { kind: string | { transientWithErrorLogException: { days: number } }; policySource: string; checkedAt: string };
  };
}
export interface OpenRouterPkceDto { authUrl: string; callbackUrl: string; state: string; challenge: string; expiresAt: string; }
export interface ProviderCredentialsStatusDto { hasNearKey: boolean; hasVeniceKey: boolean; hasSurplusKey?: boolean; configuredProviders?: string[]; providerKeyMeta?: Record<string, ProviderKeyMetadataDto>; nearSidecarAvailable: boolean; nearSidecarPath: string | null; senderSidecarAvailable: boolean; torSocksAvailable: boolean; torSocksAddr?: string | null; activeLocalServerUrl: string | null; secretBacking?: SecretBackingDto | null; }
export interface SmartPrivateSuggestionDto { preset: SmartPrivatePreset; route: Exclude<DoorRoute, "local">; ready: boolean; }
export interface NearAttestationResultDto { ok: boolean; model: string; modelServers: number; gpus: number; modelKeyFingerprint: string | null; tlsProtocol: string | null; tlsKeyExchange: string | null; hybridPqc: boolean; summary: string; }
export interface PhalaCheckResultDto { ok: boolean; summary: string; proof: PhalaProof | null; }
export interface VeniceConnectionCheckDto { ok: boolean; modelCount: number; sampleModels: string[]; viaTor: boolean; latencyMs: number; summary: string; }
export interface VaultWalletDto { id: string; kind: VaultWalletKind; address: string; label: string; createdAt: string; }
export interface VaultExportResultDto { path: string; entryCount: number; sha256Prefix: string; summary: string; }
export interface VaultInspectResultDto { version: number; exportedAt: string; entries: VaultWalletDto[]; }
export interface VaultImportResultDto { importedCount: number; skippedDuplicates: number; wallets: VaultWalletDto[]; }
export interface ChainBalanceSummaryDto { totalFormattedUsd: string; totalEthText: string | null; isEthOnly: boolean; isLowBalance: boolean; exceedsBetaGuidance: boolean; hasUnavailableChains?: boolean; chains: Array<{ id: string; name: string; assetLabel: string; amountText: string; detailText: string | null; hasBalance: boolean; address: string | null; unavailable?: boolean; error?: string | null }>; }
export interface BridgeQuoteDto extends BridgeAmounts { etaSeconds: number; gaslessPermit: boolean; depositAddress: string; privacyNotice: string; circleNote: string | null; }
export interface BridgeTransferRecordDto extends BridgeAmounts { status: string; txHash: string | null; summary: string; createdAt: string; updatedAt: string; }
export interface UnfilteredAdapterDto { id: string; repo: string; totalBytes: number; downloadedBytes: number; installed: boolean; }
export interface GgufModelStatusDto {
  id: string; name: string; role: string; quant: string; repo: string; filename: string; downloadGb: number; workingMemoryGb: number; needsMemoryGb: number;
  testedContext: string; capabilities: string[]; hasVisionMmproj: boolean; recommended: boolean; installed: boolean; downloadedBytes: number; totalBytes: number; hasPartials?: boolean;
  sha256Prefix: string | null; unfiltered: UnfilteredAdapterDto | null; ggufCapabilities?: string[]; pinned?: boolean; hardwareRecommended?: boolean; isUserOverride?: boolean;
}
export interface ModelUpdateInfoDto { modelId: string; repo: string; upstreamSha256: string; updateAvailable: boolean; deltaBytes: number; }
export interface MatrixModelEntryDto { id: string; builtInModelName?: string | null; displayName: string; family: string; role: string; status: string; platforms: string[]; backends: string[]; runtime: string; format: string; repo: string; revision: string; primaryFile: string; sha256?: string | null; license: string; downloadGB: number; workingMemoryGB: number; minRamGiB: number; minVramGiB: number; minFreeDiskGiB: number; minChipTier: number; contextTokens: number; capabilities: { images: boolean; tools: boolean; streaming: boolean; reasoningEffort: boolean }; summary: string; }
export interface EvaluatedMatrixModelDto { model: MatrixModelEntryDto; recommended: boolean; recommendedRoles: string[]; fitsRam: boolean; fitsVram: boolean; fitsDisk: boolean; fitNote: string; }
export interface MachineMatrixResolutionDto { matrixRevision: string; matchedTierId: string; matchedTierLabel: string; platform: string; guidance: string; defaultModelId?: string | null; recommendedByRole: Record<string, string>; recommendedModels: EvaluatedMatrixModelDto[]; allowedModels: EvaluatedMatrixModelDto[]; diskConstrainedIds: string[]; }
export interface ModelMatrixRefreshResultDto { status: "updated" | "upToDate" | "offline" | "unavailable"; matrixRevision: string; addedModelIds: string[]; resolution: MachineMatrixResolutionDto; }
export interface UserModelOverridesReportDto { path?: string | null; overrides: Array<{ id: string; displayName?: string | null; pinned: boolean }>; diagnostics: Array<{ line: number; key: string; severity: string; message: string }>; }
export interface EncryptedKvCacheStatusDto { directory: string; mode: "ephemeral" | "sealed" | string; entryCount: number; usedBytes: number; maxBytes: number; }
export interface LocalModelsEnhancedDto { catalog: GgufCatalogSnapshotDto; recommendedModelIds: string[]; pinnedModelIds: string[]; userOverrides: UserModelOverridesReportDto; kvCache: EncryptedKvCacheStatusDto; }
export type CompatibilityVerdictDto = { status: "supported" } | { status: "experimental" | "unsupported" | "metadataIncomplete"; reason: string };
export interface ArtifactFileEntryDto { path: string; sizeBytes: number | null; sha256: string | null; role: string; }
export type ArtifactProvenanceDto = { kind: "localFile"; path: string } | { kind: "huggingFace"; repoId: string; revision: string; gated: boolean; browserUrl: string };
export interface EstimatedMemoryRangeDto {
  downloadBytesKnown: number | null; hasMissingFileSizes: boolean; minRamBytes: number; maxRamBytes: number;
  assumedContextTokens: number; assumedKvQuant: string; assumedBackend: string; assumedConcurrency: number;
  hostRamBytes: number; hostFreeDiskBytes: number | null; fitsRamConservatively: boolean; fitsDisk: boolean | null;
  fitSummary: string; performanceStatus: string;
}
export interface ModelArtifactDto {
  artifactId: string; displayName: string; format: "gguf" | "mlxSnapshot"; provenance: ArtifactProvenanceDto;
  files: ArtifactFileEntryDto[]; splitShardCount: number; hasMmprojSibling: boolean;
  compatibility: CompatibilityVerdictDto; resourceEstimate: EstimatedMemoryRangeDto;
  localDir: string | null; filesVerified: boolean; installedAt: string | null; badgeText: string;
}
export interface ExecutionProfileDto {
  profileId: string; artifactId: string; engineName: string; engineBuild: string; backend: string;
  contextLength: number; kvCacheTypeK: string; kvCacheTypeV: string; fingerprint: string;
}
export interface EvaluationCheckResultDto { id: string; title: string; outcome: "passed" | "failed" | "skipped" | "inconclusive"; durationMs: number; detail: string; capabilityTag: string | null; }
export interface EvaluationRunDto {
  runId: string; artifactId: string; profileId: string; profileFingerprint: string; suiteVersion: string;
  hardwareSummary: string; coldLoad: boolean; recordedAt: string; loadMs: number | null; ttftMs: number | null; tokPerSec: number | null;
  checks: EvaluationCheckResultDto[];
}
export interface PinnedArtifactStoreDto { artifacts: ModelArtifactDto[]; profiles: ExecutionProfileDto[]; evaluations: EvaluationRunDto[]; activeArtifactId: string | null; }
export interface ModelFileSpecDto { path: string; remotePath: string; sourceRepo: string; sourceRevision: string; size: number; sha256: string; }
export interface HfGgufCandidateDto { id: string; filename: string; quantLabel: string; files: ArtifactFileEntryDto[]; totalBytesKnown: number | null; hasMissingSizes: boolean; splitShardCount: number; hasMmprojSibling: boolean; downloadSpecs: ModelFileSpecDto[]; }
export interface HfRepoInspectionDto {
  repoId: string; commitSha: string; browserUrl: string; gated: boolean; gatedNotice: string | null; license: string | null;
  candidates: HfGgufCandidateDto[]; selectedCandidateId: string | null; selectedArtifact: ModelArtifactDto | null;
  inspectStats: { requestsUsed: number; bytesFetched: number; totalFileSize: number | null } | null;
  compatibility: CompatibilityVerdictDto; privacyNotice: string;
}
export interface HfSearchHitDto { repoId: string; author: string; downloads: number; likes: number; gated: boolean; lastModified: string | null; tags: string[]; browserUrl: string; }
export interface HfSearchResponseDto { query: string; hits: HfSearchHitDto[]; privacyNotice: string; }
export interface ExtendedEvalSummaryDto { run: EvaluationRunDto; warmupRuns: number; samplesCollected: number; warmTtftMedianMs: number | null; decodeTokPerSecMedian: number | null; p50Ms: number | null; p95Ms: number | null; }
export interface CompareSideResultDto { label: string; artifactId: string; profileFingerprint: string; outcome: string; reply: string; latencyMs: number; outputTokens: number | null; tokPerSec: number | null; error: string | null; }
export interface ProfileComparisonReportDto { comparisonId: string; comparedAt: string; prompt: string; baseline: CompareSideResultDto; candidate: CompareSideResultDto; localApiFeesUsd: number; costNote: string; referenceRateNote: string | null; baselinePreservedNote: string; }
export interface OfflineReadinessReportDto { workflowName: string; readyOffline: boolean; items: Array<{ id: string; label: string; ready: boolean; detail: string }>; summary: string; }
export interface PlatformIsolationPostureDto { platform: string; level: string; mechanism: string; note: string; }
export interface OwnedDeviceScopeDto { scopeId: string; createdAt: string; executionClassification: string; nonTransitive: boolean; approvedDevices: Array<{ deviceId: string; label: string; platform: string; boxPubKeyB64Url: string }>; }
export interface MeshPeerConfigDto { id: string; name: string; baseUrl: string; spkiSha256Pin: string; ed25519PubkeyHex: string; hmacSecretHex?: string | null; tailscaleHost?: string | null; enabled: boolean; }
export interface RewordingModelDto { id: string; name: string; state: "installed" | "notInstalled" | "downloading"; totalBytes: number; downloadedBytes: number; needsMemoryGb: number; fits: boolean; blocked: string | null; canReword: boolean; }
export type RewordOutcomeDto = { outcome: "reworded"; texts: string[] } | { outcome: "stopped"; reason: "tooLong" | "timedOut" | "refused" | "cancelled" | "stopped"; title: string; detail: string };
export interface GgufCatalogSnapshotDto { gpuBackend: string; modelsDir: string; llamaServerAvailable: boolean; memoryGb: number | null; freeDiskBytes?: number | null; models: GgufModelStatusDto[]; activeDownloads?: string[]; }
export interface ModelDownloadProgressEvent { modelId: string; fileName: string; downloadedBytes: number; totalBytes: number; percent: number; phase: string; message: string; }
export interface ModelStop { modelId: string; title: string; remedy: string; fix: "download" | "repair"; }
export interface ManagedLlamaStatusDto { running: boolean; modelId: string | null; modelName: string | null; baseUrl: string | null; gpuBackend: string; hasVisionMmproj: boolean; summary: string; stop: ModelStop | null; }
export interface MemoryDto { parts: Array<{ name: string; bytes: number | null }>; total: number | null; }
export interface Stop { title: string; remedy: string; startAgain: boolean; }
export interface StartupCheck { passed: boolean; at: string; }
export interface Phase3RuntimeStatusDto { torState: string; torBootstrapPercent: number; torSummary: string; torBinaryPath: string | null; coverTargetCount: number; hypervPreflight: { ready: boolean; remediationPowershell: string | null; summary: string; checks: Array<{ id: string; label: string; ok: boolean; detail: string }> }; vmState: string; vmSummary: string; zkapiReady: boolean; zkapiSupported?: boolean; torStop: Stop | null; vmStop: Stop | null; vmLastCheck: StartupCheck | null; }
export interface TripwirePromptEvent { id: string; appName: string; destination: string; secretKinds: string[]; canRerouteLocal: boolean; timeoutSeconds: number; }
export interface VoiceNoteDto { id: string; title: string; durationSeconds: number; source: VoiceNoteSource; transcript: string; created: string; localSummary: string | null; actionItems: string[]; modelUsed: string | null; }
export interface NearTraceTurnInput { sent: string; answer: string; }
export interface NearTracesSnapshotDto { shareTraces: boolean; tracesDir: string; exported: Array<{ chatId: string; bytes: number; exportedAt: string }>; }
export interface CoverEntry { id: string; timestamp: string; url: string; status?: number; bytes: number; durationMs: number; error?: string; }
export interface OfflineDatasetDto { id: string; name: string; subtitle: string; websiteUrl: string; sourceLabel: string; searchable: boolean; folder: string; tiers: Array<{ level: number; label: string; summary: string; totalBytes: number; missingBytes: number }>; selectedLevel: number; downloadedLevel: number; hasFiles: boolean; progress: { fileName: string; completedBytes: number; totalBytes: number; completedFiles: number; totalFiles: number } | null; error: string | null; }
export interface ClipboardSecretAlertDto { kinds: string[]; }
export interface LocalMemorySnapshotDto { userMd: string; memoryMd: string; userLimit: number; memoryLimit: number; hasHermesMemories: boolean; }
export interface CrashNoticeDto { filename: string; sizeBytes: number; }
export interface DiagnosticReportDto { text: string; }
export interface ZkApiWalletStatusDto {
  wallet: {
    view: { wallet: { hasNote: boolean; pendingRequest: boolean; note: { noteId: number; expiryTs: number } | null }; chain: { block: number; time: number; paused: boolean; balanceWei: string; note: { status: string; expiryTs: number } | null } | null };
    funding: { address: string; chainId: number; ethBalance: string; amount: number | null; phase: string; depositStage: string | null; transactionHash: string | null };
    withdrawal: { ethBalance: string; privateBalance: number; destination: string | null; noteId: number | null; phase: string; transactionHash: string | null };
    returning: { ethBalance: string; phase: string; destination: string | null; transactionHash: string | null };
  };
  state: { kind: "none" } | { kind: "ready" } | { kind: "settling" } | { kind: "taken" } | { kind: "depositing"; stage: string } | { kind: "withdrawing"; phase: string } | { kind: "failed"; phase: string };
  stop: string | null;
}
export interface ZkApiWithdrawalFee { balanceWei: string; requiredFeeWei: string; feeReserveWei: string; shortfallWei: string; }
export interface ZkApiQuote { inputMicroUsd: number | null; id: string; kind: string; amount: number; destination: string | null; principalWei: string; requiredFeeWei: string; requiredTotalWei: string; shortfallWei: string; expiresAt: number; }
export interface VeniceCreditBalanceDto { apiKeyUsd: number | null; apiKeyDiem: number | null; apiKeyBundledCredits?: number | null; apiKeyCanSpend: boolean | null; apiKeyNextEpochBegins?: string | null; apiKeyExpiration?: string | null; apiKeyRateLimits?: Array<{ model: string; requestsPerMinute: number | null; requestsPerDay: number | null; tokensPerMinute: number | null }>; apiKeyCheckedAt?: string | null; apiKeyStop?: string | null; walletCreditUsd: number | null; walletCreditStop: string | null; walletBaseUsdcMicro: number | null; topUpLeastMicroUsd: number | null; viaTor: boolean; }
export interface VeniceOnChainHoldingsDto { address: string; vvvFormatted: string; svvvFormatted: string; diemFormatted: string; checkedAt: string; viaTor: boolean; }
export interface ArcBridges { cctpBurns: Array<{ burnTxHash: string; recipient: string; amountMicroUnits: number; createdAt: string; ready: boolean }>; gatewayTransfers: Array<{ transferId: string; recipient: string; amountMicroUnits: number; status: string; mintTxHash: string | null; createdAt: string }>; }

// Trust & Proofs
export interface CloudUsageReceipt { fundingKind: "wallet_payment" | "account_credit" | (string & {}); costSource: "reported" | "estimated" | "unknown" | (string & {}); status: "settled" | "estimated" | "unresolved" | (string & {}); promptTokens?: number | null; totalTokens?: number | null; computeValueMicroUSD?: number | null; diemCreditsMicroUSD?: number | null; usdCreditsMicroUSD?: number | null; railLabel?: string | null; note?: string | null; }
export interface CloudReceipt { receiptID: string; sentAt: string; providerName: string; modelName: string; destination: string; transport: string; rewrittenLocally: boolean; replacementCount: number; spendingMethod: string; spendingDetail: string; nearSignature?: { kind: "provider_tee" | "gateway" | "unverified"; verified: boolean; requestHash?: string; responseHash?: string; chatId?: string }; usage?: CloudUsageReceipt; }
export interface HardwareTrust { allowsNear: boolean; model: string; nearTor: boolean; torRunning: boolean; helperInstalled: boolean; requireSignature: boolean; freshness: ProofFreshness; check: { checkedAt: string; modelServers: number; gpus: number; tlsProtocol: string | null; tlsCipherSuite: string | null; tlsKeyExchange: string | null; postQuantum: boolean; viaTor: boolean } | null; checkStop: string | null; sessions: Array<{ recordedAt: string; viaTor: boolean; tlsProtocol: string; tlsKeyExchange: string }>; }
export interface ReleaseTrust { version: string; binarySha256: string | null; signature: { status: SignatureStatus; detail: string; signer: string | null; thumbprint: string | null }; updateKeyId: string | null; commands: Array<{ label: string; command: string }>; }
export type ExpiryTrust = { state: "off" } | { state: "notRunning" } | { state: "noDeposit" } | { state: "deposit"; expiresAt: string } | { state: "unreadable"; reason: string };
export interface ExpiryCareDto { status: ExpiryScheduleStatus; detail: string; autoWithdrawBeforeExpiry: boolean; reminders: ExpiryReminder[]; veniceKeyExpiry?: { expiresAt: string; status: ExpiryScheduleStatus; detail: string; reminders: ExpiryReminder[] }; }
export interface TrustProofsSnapshotDto { profile: SecurityProfile; hardware: HardwareTrust; release: ReleaseTrust; expiry: ExpiryTrust; expiryCare: ExpiryCareDto; receipts: CloudReceipt[]; }
export type VerifyReceiptBundleResultDto = { fileName: string; usageSummary?: string; isCryptographicallySigned?: boolean; honestySummary?: string | null } & ({ outcome: "intact"; entryCount: number; release: string; bundleSha256: string } | { outcome: "altered" } | { outcome: "unsupported" } | { outcome: "unreadable" } | { outcome: "tooLarge" });

// Parity DTOs (Surplus, Cost Estimates, Inbox, AI Profile, Permissions, Account, Companion, Telemetry, Taskmarket)
export interface VeniceTopUpGuard { amountMicroUsd: number; beforeUsdcMicroUsd: number | null; beforeCreditMicroUsd: number | null; }
export interface SurplusTurnReceipt { requestedModel: string | null; actualModel: string | null; provider: string | null; providerFamily: string | null; requestId: string | null; routingDecisionMs: number | null; costUsd: string | null; discountPct: number | null; paymentScheme: "exact" | "upto" | null; modelMismatch: boolean; }
export interface SurplusProviderCatalog { providers: Array<{ id: string; name: string; trusted: boolean; zdr: boolean; privacyLevel: string | null }>; }
export interface SurplusPermit2Status { address: string; usdcBalanceMicroUsd: number; allowanceMicroUsd: number; approved: boolean; }
export interface SurplusRouteProbeResult { ok: boolean; model: string; latencyMs: number; receipt: SurplusTurnReceipt | null; summary: string; }
export type AppSettingsPatch = Partial<Pick<AppStateSnapshot, "doorPaused" | "localVoiceAutoSpeak" | "localUseDownloadedVoice" | "responseEffort" | "freeMemory" | "unfilteredLocal" | "doorModel" | "veniceAllTiers" | "venicePays" | "proofFreshness" | "welcomed" | "completedCodingAgentQuickstart" | "quickBarShortcut" | "checkUpdatesAutomatically" | "autoWithdrawBeforeExpiry" | "localUseMemory" | "localSyncHermesMemory" | "localShareMachineInfo" | "localUseAiProfile" | "surplusPrivacyLevel" | "surplusRequireZdr" | "surplusTrustedOnly" | "surplusRouteObjective" | "surplusMinDiscountPct" | "surplusProviderPin" | "surplusMaxTurnMicroUSD" | "surplusPreferPermit2Upto" | "primeTor" | "primeTeamId" | "primeShowGatewayModels" | "openrouterRequireZdr" | "openrouterAllowedHosts" | "openrouterAttribution" | "engyRequireZdr" | "engyAllowedRegions" | "engyRequestToploc" | "chutesE2eeEnabled" | "offlineSessionEnforced" | "orbioTor">> & { smartPrivatePreset?: SmartPrivatePreset; acceptWalletTerms?: boolean; acceptAnonFundsTerms?: boolean; clearVeniceUncertainTopUp?: boolean; clearSurplusUncertainPayment?: boolean };
export interface CloudCostEstimate { route: DoorRoute; model: string; approxInputTokens: number; typicalReplyMinTokens: number; typicalReplyMaxTokens: number; fundingSourceLabel: string; availableCapacityNote: string | null; isCapacityWarning: boolean; displayRange: string; }
export interface CloudActivityExportDto { filename: string; mimeType: string; content: string; }
export interface PrivateInboxItem extends Timestamped { title: string; content: string; source: "note" | "clipboard" | "file" | "pdf" | "image_ocr" | "audio_transcript"; sourceLabel: string | null; status: PrivateInboxStatus; promotedTo: string[]; }
export interface AiProfileEntry extends Timestamped { category: AiProfileCategory; text: string; status: "approved" | "pending"; source: string; }
export interface AiProfileData { enabledCategories: AiProfileCategory[]; entries: AiProfileEntry[]; }
export interface KnowledgeSnapshotMeta { id: string; kind: KnowledgeSnapshotKind; label: string; sha256: string; byteLen: number; createdAt: string; }
export interface SecretFirewallDemoResult { secretBlocked: boolean; bytesSent: number; detectedSecretKinds: string[]; maskedPiiOutput: string; restoredPiiOutput: string; piiRoundtripExact: boolean; shieldedEntityCount: number; summary: string; }
export interface UnifiedActivityEntryDto { id: string; timestamp: string; source: "door" | "permission" | "spend" | string; actor: string; status: string; title: string; detail: string; costText?: string | null; }
export interface PermissionGrant { id: string; appId: string; appName: string; scope: ContextPermissionScope; duration: PermissionDuration; grantedAt: string; expiresAt: string | null; allowedProfileCategories: AiProfileCategory[]; allowedOutputFolder?: string | null; inferenceBudgetMicroUsd?: number | null; inferenceSpentMicroUsd?: number; }
export interface PermissionAuditEntry { id: string; timestamp: string; appId: string; appName: string; scope: ContextPermissionScope; decision: "allowed" | "denied" | "hard_blocked" | "timed_out" | "revoked" | string; detail: string; }
export interface ContextPermissionPrompt { promptId: string; appId: string; appName: string; scope: ContextPermissionScope; scopeTitle: string; detail: string; timeoutSeconds: number; }
export interface ContextPermissionDecision { allowed: boolean; duration: PermissionDuration | null; allowedProfileCategories: AiProfileCategory[]; }
export interface RegentsAccountStatusDto { connected: boolean; suspendedByProfile: boolean; profileNotice: string | null; deviceId: string | null; account: RegentsAccountSummary | null; }
export interface PendingDeviceLinkDto { shortCode: string; qrUrl: string; pollIntervalSeconds: number; expiresAtUnix: number; }
export interface PhoneCompanionStatusDto { available: boolean; detectedLanOrigin: string | null; savedTailscaleOrigin: string | null; fingerprint: string; pairedDeviceName: string | null; pendingDeviceName: string | null; requestId: string | null; inviting: boolean; hasGuardianBundle: boolean; inbox: Array<{ id: string; title: string; messageCount: number; preview: string }>; approvals: Array<{ id: string; kind: string; title: string; summary: string; amountMicroUsd: number; formattedAmount: string; reason: string; status: "pending" | "approved" | "rejected" | "expired" | "cancelled" | string; createdAt: string; expiresAt: string }>; devices?: Array<{ name: string; id: string; capabilities: string[] }>; problem: string | null; }
export interface PhonePairingInviteDto { url: string; invite: string; tailscaleOrigin: string | null; fingerprint: string; expiresAt: string; }
export type NetworkTelemetrySnapshotDto = Record<"uploadBps" | "downloadBps" | "torUploadBps" | "torDownloadBps" | "directUploadBps" | "directDownloadBps" | "totalUploadBytes" | "totalDownloadBytes" | "torTotalUploadBytes" | "torTotalDownloadBytes" | "directTotalUploadBytes" | "directTotalDownloadBytes", number> & {
  txHistory: number[]; rxHistory: number[]; torState: "on" | "starting" | "off"; cloudTorRunning: boolean; walletTorRunning: boolean;
  policyProfile: SecurityProfile | string; verdict: NetworkPolicyVerdict; anomalyMessage: string | null; watcherActive: boolean; backend: string;
  provisioningActive?: boolean; offlineSessionEnforced?: boolean;
  processes: Array<{ pid: number; name: string; isTor: boolean; uploadBps: number; downloadBps: number; totalUpload: number; totalDownload: number }>;
  externalSockets: Array<{ pid: number; processName: string; remoteAddress: string; remotePort: number; isTor: boolean }>;
};
export type TaskmarketFinancialCertainty = "noneSent" | "possiblySent" | "confirmed" | "refunded" | "unknown";
export type TaskmarketErrorClass = "approvalRequired" | "grantExpired" | "policyBlocked" | "walletLocked" | "budgetExceeded" | "runtimeUnavailable" | "unsupportedCapability" | "stateChanged" | "rateLimited" | "networkUnavailable" | "definitivelyRefused" | "outcomeUnknown" | "recordedPending" | "compatibilityBlocked" | "integrityFailure" | "legalAcceptanceRequired";
export interface TaskmarketOperationDto {
  opId: string; kind: TaskmarketOpKind; phase: TaskmarketOpPhase;
  chainId: number; taskId: string | null; workerAddress: string | null; submissionId: string | null; artifactId: string | null; artifactIds?: string[]; approvedArtifactSha256: string | null;
  idempotencyKey: string; requestPath?: string; requestBodyJson?: string; approvalSummary: string; exactEffect: string; approvedByHuman: boolean; biometricVerified?: boolean; approvedAt?: string | null; approvalExpiresAt?: string | null; inspectedTermsDigest?: string | null; acceptanceScope?: string | null; proposedBy?: string | null;
  approvedMaxMicroUsd: number; escrowMicroUsd: number; feeCeilingMicroUsd: number; paymentTxHash?: string | null; remoteIntentId?: string | null; remoteIntentStatus?: string | null; refundTxHash?: string | null;
  paymentOutcome: TaskmarketOutcomeTrack; taskActionOutcome: TaskmarketOutcomeTrack; indexingOutcome: TaskmarketOutcomeTrack; refundOutcome: TaskmarketOutcomeTrack;
  errorClass?: TaskmarketErrorClass | null; financialCertainty?: TaskmarketFinancialCertainty; retryAfterSecs?: number | null;
  userMessage: string | null; lastError: string | null; responseJson?: unknown; createdAt: string; updatedAt: string;
}
export interface TaskmarketRichTaskSummaryDto {
  id: string; referenceCode: string | null; title: string; descriptionPreview: string; chainId: number | null; category: string | null; tags: string[];
  rewardMicroUsd: number; netRewardMicroUsd: number; netRewardUnknown?: boolean; estimatedWorkerUsdBonus: number; estimatedWorkerDreamsBonus?: number; hasSponsoredRewards: boolean; mode: string | null; status: string | null; phase: string | null;
  submissionCount: number; pitchCount: number; auctionBidCount: number; expiryRemainingSecs: number | null;
  eligibility: { eligible: boolean; reasons: string[] }; briefSafety: { flagged: boolean; riskLevel: string; reasons: string[] };
  settlement: { requester: string | null; requesterDisplayName: string | null; reviewWindowSecs: number | null; maxRevisions: number | null; releaseAllowed: boolean | null; escrowTxHash: string | null; webUrl: string; evaluator?: string | null; reviewDeadline?: string | null; decisionDeadline?: string | null };
}
export interface TaskmarketRichTaskDetailDto extends TaskmarketRichTaskSummaryDto { description: string; feedback: string | null; checks: Array<Record<string, unknown>>; metricDescription: string | null; metricTarget: string | null; pendingActions: string[]; raw: unknown; }
export interface TaskmarketWalletBalanceDto { chainId: number; walletAddress: string; nativeSymbol: string; nativeWei: string; stableSymbol: string; stableMicroUsd: number; rpcError: string | null; }
export interface TaskmarketIsolatedWorkspaceDto { taskId: string; workspacePath: string; promptSeed: string; }
export interface TaskmarketModelRecommendationDto { category: string; modelId: string; adapterId: string | null; rationale: string; fitsHardware: boolean; installed: boolean; missingCapability: string | null; }
export interface TaskmarketPlaybookEntryDto { id: string; taskId: string; category: string; tags: string[]; harnessId?: string | null; modelId: string; adapterId: string | null; accepted: boolean; rating: number; netRewardMicroUsd: number; bonusMicroUsd: number; cloudSpendMicroUsd: number; feesMicroUsd: number; trueNetProfitMicroUsd: number; computeSecs: number; winningNotes: string; recordedAt: string; }
export interface TaskmarketSubmissionSummaryDto { submissionId: string | null; workerAddress: string | null; status: string | null; rejectedAt?: string | null; isRejected?: boolean; submittedAt?: string | null; artifactCount: number; artifacts: Array<Record<string, unknown>>; }
export interface TaskmarketSubmissionListDto { taskId: string; count: number; submissions: TaskmarketSubmissionSummaryDto[]; raw?: unknown; }
export interface TaskmarketSubmissionArtifactDto { key: string | null; fileName: string | null; mimeType: string | null; sizeBytes: number | null; role: string | null; kind?: string | null; sha256: string | null; keccak256?: string | null; hasSha256: boolean; }
export interface TaskmarketSubmissionManifestDto { taskId: string; submissionId: string; artifacts: TaskmarketSubmissionArtifactDto[]; allArtifactsHaveSha256: boolean; deliverableHash?: string | null; computedManifestHash?: string | null; hashFunction?: string | null; submitTxHash?: string | null; commitmentVerified?: boolean; verificationLevel?: "localBytesChecked" | "apiManifestMatched" | "chainCommitmentVerified"; raw?: unknown; }
export interface TaskmarketLegalPolicyLinkDto { key: string; url: string; version?: string | null; sha256?: string | null; }
export interface TaskmarketLegalStatusDto { accepted: boolean; hasLocalReceipt: boolean; walletAddress: string | null; currentBundleVersion: string | null; currentBundleDigest: string | null; localBundleDigest: string | null; policies: TaskmarketLegalPolicyLinkDto[]; acceptanceAvailable?: boolean; enforcementEnabled?: boolean; bundleStatus?: string | null; acceptanceStatement?: string | null; cachedBundleVersion?: string | null; versionChanged?: boolean; enforcementActivated?: boolean; }
export interface TaskmarketCombinedLegalDocDto { bundleVersion: string; bundleDigest: string; bundleStatus: string | null; effectiveAt: string | null; publishedAt: string | null; acceptanceAvailable: boolean; enforcementEnabled: boolean; acceptanceStatement: string | null; sections: Array<{ key: string; title: string; version: string | null; url: string; sha256: string | null; sha256Verified: boolean; markdown: string }>; combinedMarkdown: string; fromCache?: boolean; versionChangedSinceCache?: boolean; enforcementActivatedSinceCache?: boolean; }
export interface CloakBaseWalletDto { kind: "taskmarket" | "venice" | "surplus" | "opengradient"; group: "work" | "cloud"; label: string; address: string; stableMicroUsd: number; nativeWei: string; balanceChecked: boolean; }
export interface TaskmarketActionQueueItemDto { taskId?: string; command?: string; action?: string; priority?: string; reason?: string; }
export interface TaskmarketActionQueueDto { address?: string; items?: TaskmarketActionQueueItemDto[]; }
export interface HermesProfileStatusDto { name: string; homeDir: string; configPath: string; isActive: boolean; providerWired: boolean; activeModelRouted: boolean; localAuxEnabled: boolean; contextMcpWired: boolean; pluginInstalled: boolean; hasMemories: boolean; }
export interface HermesInstallationStatusDto { detected: boolean; hasDesktopApp: boolean; desktopAppPath: string | null; desktopVariant: string | null; hasCli: boolean; cliPath: string | null; activeProfile: string; profiles: HermesProfileStatusDto[]; }
export interface HermesWireOptionsDto { profileName?: string | null; switchActiveModel?: boolean; wireContextMcp?: boolean; localAuxEnabled?: boolean; installPlugin?: boolean; }
export interface HermesWireOutcomeDto { profileName: string; configPath: string; pluginPath: string | null; wire: WireOutcome; activeModelSwitched: boolean; localAuxEnabled: boolean; }
export interface HermesCloudFindingDto { relativePath: string; severity: string; category: string; detail: string; }
export interface HermesCloudAuditReportDto { profileName: string; scannedFiles: number; secretFindingCount: number; piiFindingCount: number; clean: boolean; findings: HermesCloudFindingDto[]; summary: string; }
export interface HermesCloudBundleFileDto { relativePath: string; sha256: string; byteLen: number; secretsRedacted: number; piiMasked: number; }
export interface HermesCloudBundleExportDto { profileName: string; outputDir: string; exportedAt: string; files: HermesCloudBundleFileDto[]; excludedFiles: string[]; totalSecretsRedacted: number; totalPiiMasked: number; bundleSha256: string; summary: string; }
export interface HermesRemoteMcpLeaseSummaryDto { id: string; label: string; tokenPrefix: string; createdAt: string; expiresAt: string; remainingMinutes: number; allowedTools: string[]; callCount: number; secretsRedactedCount: number; }
export interface HermesRemoteMcpStatusDto { allowedByProfile: boolean; blockedReason: string | null; activeLeases: HermesRemoteMcpLeaseSummaryDto[]; }
export interface HermesRemoteMcpCreateOutcomeDto { lease: HermesRemoteMcpLeaseSummaryDto; oneTimeToken: string; sshTunnelCommand: string; tailscaleServeCommand: string; remoteMcpJsonSnippet?: string; remoteHermesYamlSnippet: string; }
export interface HarnessLaunchPlanDto { toolId: string; toolName: string; mode: string; command: string; args: string[]; cwd: string; env: Record<string, string>; clipboardPrompt?: string | null; shellCommand: string; }
export interface TaskmarketCorpusOverlapHitDto { sourceLabel: string; matchedWords: number; snippet: string; }
export interface TaskmarketMetadataScrubReportDto { scrubbed: boolean; format: string; removedFields: string[]; warning?: string | null; }
export interface TaskmarketAdvisoryReviewDto { flagged: boolean; concerns: string[]; summary: string; modelId: string; advisoryDisclaimer: string; }
export interface TaskmarketMarginBudgetDto { taskId: string; rewardMicroUsd: number; maxCloudSpendMicroUsd: number; spentCloudMicroUsd: number; harnessId?: string | null; }
export interface TaskmarketCleanRoomSummaryDto { cleanRoomId: string; draftId?: string | null; taskId?: string | null; aliasCount: number; strippedCommentCount: number; createdAt: string; }
export interface TaskmarketCleanRoomAliasEntryDto { original: string; alias: string; category: string; }
export interface TaskmarketCleanRoomAbstractResultDto { cleanRoomId: string; abstractedBrief: string; abstractedFiles: Array<{ fileName: string; content: string }>; aliasCount: number; replacementsApplied: number; strippedCommentCount: number; aliasPreview: TaskmarketCleanRoomAliasEntryDto[]; residualDisclosureScan: { passed: boolean; secretCount: number; piiCount: number; findings: string[] }; honestBoundaryNote: string; }
export interface TaskmarketStagedDiffManifestDto { sessionId: string; manifestSha256: string; changes: Array<{ relativePath: string; kind: string; baselineSha256?: string | null; stagedSha256?: string | null; previewDiff: string }>; }
export interface TaskmarketStagedApplyOutcomeDto { appliedPaths: string[]; deletedPaths: string[]; manifestSha256: string; }
export interface TaskmarketCleanRoomDeabstractResultDto { cleanRoomId: string; files: Array<{ fileName: string; targetRelativePath: string; deabstractedContent: string; replacementsRestored: number; safety: { flagged: boolean; riskLevel: string; reasons: string[] } }>; totalRestored: number; safetyRiskLevel: string; safetyReasons: string[]; stagedSessionId?: string | null; stagedDiffManifest?: TaskmarketStagedDiffManifestDto | null; untrustedDataWarning: string; }
export interface TaskmarketHoldoutSuiteSummaryDto { suiteId: string; draftId?: string | null; taskId?: string | null; checkCount: number; passThresholdPct: number; createdAt: string; }
export interface TaskmarketHoldoutEvalReportDto { suiteId: string; passedCount: number; failedCount: number; unsupportedCount: number; totalCount: number; earnedWeight: number; totalWeight: number; scorePct: number; thresholdPct: number; passed: boolean; executionBoundary: string; results: Array<{ id: string; label: string; fileName?: string | null; status: "passed" | "failed" | "unsupported"; weight: number; detail: string }>; }
export interface TaskmarketQuarantinedReportDto { taskId: string; submissionId: string; verificationLevel: string; commitmentVerified: boolean; allChecksPassed: boolean; allHashesMatched: boolean; safetyRiskLevel: string; safetyReasons: string[]; untrustedDataWarning: string; files: Array<{ fileName: string; actualSha256: string; sizeBytes: number; hashMatched: boolean; previewText?: string | null; previewTruncated: boolean }>; holdoutReport?: TaskmarketHoldoutEvalReportDto | null; }
export interface TaskmarketDraftTaskResultDto { draftId: string; draftSha256: string; readyToPropose: boolean; disclosureScan: { passed: boolean; findings: string[] }; cleanRoomId?: string | null; holdoutSuiteId?: string | null; holdoutCheckCount?: number; }
export interface TaskmarketPromotedAdapterDto { category: string; baseModelId: string; adapterId: string; adapterPath?: string | null; datasetSha256?: string | null; basePassPct: number; adapterPassPct: number; baseTps: number; adapterTps: number; qualityDeltaPct: number; speedRatio: number; promotedAt: string; }
export interface TaskmarketLoraCandidateDto { category: string; acceptedCount: number; avgRating: number; avgNetProfitMicroUsd: number; topBaseModel: string; readyToTrain: boolean; threshold: number; promotedAdapter?: TaskmarketPromotedAdapterDto | null; headline: string; }
export interface TaskmarketLoraFlywheelPrepDto { category: string; baseModelId: string; dataset: { rowCount: number; datasetSha256: string; outputPath?: string | null; mlxLoraCommand: string }; ramPlan: { fits: boolean; evictResidentChatFirst: boolean; recommendedRank: number; recommendedMaxSeqLen: number; summary: string; mlxCommand: string }; appleSiliconHost: boolean; honestNote: string; }
export interface TaskmarketDeadEndDto { id: string; scope: string; title: string; attemptedApproach: string; failureSymptom: string; avoidanceRule: string; tags: string[]; harnessId?: string | null; modelId?: string | null; createdAt: string; }
export interface TaskmarketScoutAlertDto { alertId: string; taskId: string; title: string; category?: string | null; netRewardMicroUsd: number; eligible: boolean; safetyRiskLevel: string; scoutLabel: string; scoutReason: string; estimatedFit?: string | null; verifiedLocally: boolean; dismissed: boolean; createdAt: string; }
export interface TaskmarketSnapshotDto {
  config: { enabled: boolean; paused: boolean; workerPaused?: boolean; agentRequesterEnabled?: boolean; maxAgentProposedEscrowMicroUsd?: number; workerMarginCapBps?: number; disclosureReviewRule?: string | null; defaultAgentHarness?: string | null; adapter: "directApi" | "bundledCli"; baseUrl: string; chainId: number; securityProfile: SecurityProfile; requireTor: boolean; torSocksPort: number | null; torSocksUnixPath?: string | null; requireBiometricOnFinancialOps: boolean; computePolicy: "localOnly" | "privateCloudAllowed"; wallet: { walletAddress: string | null; singleAuthoritativeComputer: boolean; dedicatedTaskmarketWallet: boolean }; grant: { allowedCategories?: string[]; rollingFeeAllowanceMicroUsd: number; feeSpentMicroUsd?: number; expiresAt: string | null; maxActiveCommitments: number; autoPublishArtifacts?: boolean }; withdrawalPins: Record<string, { chainId: number; pinnedAddress: string }>; bundledCliPath: string | null; bundledCliWalletDir: string | null };
  networkGate: { allowed: boolean; securityProfile: SecurityProfile; requireTor: boolean; torSocksPort: number | null; torSocksUnixPath?: string | null; computePolicy: "localOnly" | "privateCloudAllowed"; reason: string | null };
  capabilities: Record<"browse" | "prepare" | "claim" | "submit" | "fund" | "accept" | "reject" | "release" | "stake" | "paidBid" | "withdraw", TaskmarketActionPolicy> & { xmtpEnabled: boolean };
  walletStatus?: { configured: boolean; walletAddress: string | null; keyStoredInVault: boolean; secretBacking: string; secretBackingOsManaged?: boolean };
  operations: TaskmarketOperationDto[];
  artifacts: Array<{ artifactId: string; taskId: string; fileName: string; mimeType: string; role: string; sizeBytes: number; frozenSha256: string; frozenKeccak256?: string; checkReport: { passed: boolean; hasUnsupported: boolean; results: Array<{ check: string; status: "passed" | "failed" | "unsupported"; detail: string }>; checkedAt: string }; leakScan?: { passed: boolean; secretCount: number; piiCount: number; binaryUnscanned?: boolean; privateTermHits?: string[]; corpusOverlapHits?: TaskmarketCorpusOverlapHitDto[]; advisoryDisclaimer?: string; findings: string[] }; metadataScrubbed?: TaskmarketMetadataScrubReportDto | null; verificationLevel: "localBytesChecked" | "apiManifestMatched" | "chainCommitmentVerified"; uploadedKey?: string | null; uploadedAt?: string | null; createdAt: string }>;
  events: Array<{ id: string; kind: string; taskId: string | null; address: string | null; chainId: number | null; createdAt: string | null; payload: unknown }>;
  queuedNotificationIds: string[]; spendSnapshot: SpendSnapshot; lastSpendPersistenceError: string | null;
  modelLeaderboard: Array<{ harnessId?: string | null; modelId: string; adapterId: string | null; category: string; attempts: number; accepted: number; acceptRatePct: number; avgRating?: number; totalNetProfitMicroUsd: number; netUsdPerHour: number }>;
  playbookCount: number; hasLegalReceipt?: boolean; taskBudgets?: Record<string, TaskmarketMarginBudgetDto>; cleanRooms?: TaskmarketCleanRoomSummaryDto[]; holdoutSuites?: TaskmarketHoldoutSuiteSummaryDto[]; loraCandidates?: TaskmarketLoraCandidateDto[]; promotedAdapters?: TaskmarketPromotedAdapterDto[]; deadEnds?: TaskmarketDeadEndDto[]; scoutAlerts?: TaskmarketScoutAlertDto[]; platformIsolation?: { platform: string; available: string[]; note: string; sandboxSummary?: string | null; fullWorkerSandbox?: boolean; ownerAuthMode?: "windowsHello" | "linuxPolkit" | "holdToConfirm" | string };
}

// Metadata tables & domain helpers
export const RESPONSE_EFFORT_META: Record<ResponseEffort, { title: string; detail: string }> = { low: { title: "Quick", detail: "Brief reasoning for quick everyday replies" }, medium: { title: "Standard", detail: "Standard reasoning for everyday coding and writing" }, high: { title: "Thorough", detail: "Thorough reasoning for hard math, debugging, and architecture" } };
export const FREE_MEMORY_OPTS: Array<{ value: FreeMemory; label: string }> = [{ value: "twoMinutes", label: "2 min" }, { value: "fiveMinutes", label: "5 min" }, { value: "fifteenMinutes", label: "15 min" }, { value: "oneHour", label: "1 hour" }, { value: "never", label: "Never" }];
export const PROOF_FRESHNESS_OPTS: Array<{ value: ProofFreshness; label: string }> = [{ value: "everyMessage", label: "Every message" }, { value: "tenMinutes", label: "10 minutes" }, { value: "oneHour", label: "1 hour" }];
export const VAULT_WALLET_KIND_META: Record<VaultWalletKind, { label: string; asset: string }> = { tempo: { label: "Tempo", asset: "USDC.e on Tempo" }, venice: { label: "Venice", asset: "USDC on Base" }, surplus: { label: "Surplus", asset: "USDC on Base (isolated)" }, arc: { label: "Arc", asset: "USDC on Arc Mainnet" }, opengradient: { label: "OpenGradient", asset: "$OPG + ETH gas on Base (isolated)" }, zkapi: { label: "zkAPI", asset: "ETH on Ethereum Mainnet" } };
const usdBridge = (displayName: string, shortLabel: string, symbol: string, gasSummary: string) => ({ displayName, shortLabel, symbol, isUsdStablecoin: true, gasSummary, presets: ["5", "10", "25"] });
export const BRIDGE_ASSET_META: Record<BridgeAsset, { displayName: string; shortLabel: string; symbol: string; isUsdStablecoin: boolean; gasSummary: string; presets: string[] }> = {
  arcUSDC: usdBridge("Arc · USDC", "Arc", "USDC", "Paid in Arc USDC, no ETH needed"), baseUSDC: usdBridge("Base · USDC (Venice)", "Base", "USDC", "Gasless EIP-3009 permit ($0.00 Base ETH needed)"),
  tempoUSDCe: usdBridge("Tempo · USDC.e (Boundless)", "Tempo", "USDC.e", "Paid in Tempo USDC.e, no ETH needed"),
  ethereumETH: { displayName: "Ethereum · ETH (zkAPI)", shortLabel: "Ethereum", symbol: "ETH", isUsdStablecoin: false, gasSummary: "Paid in Ethereum ETH via zkAPI Tor wallet", presets: ["0.005", "0.01", "0.025"] },
};
export const SECURITY_PROFILE_META: Record<SecurityProfile, { title: string; summary: string; allowed: string[]; blocked: string[] }> = {
  localOnly: { title: "Local PC only", summary: "Blocks all cloud AI and cloud wallets. Only models on this PC, Connected Apps that use them, and downloads you start are allowed.", allowed: ["Chat with built-in models and local servers on this PC", "Connected Apps sent to this PC for free, with Privacy Shield", "Local folders, Obsidian notes, and model downloads you start"], blocked: ["NEAR, Venice, Boundless, and zkAPI", "Cloud wallet balances and paid Connected Apps", "Cloud integrations, and telling providers you use Cloak"] },
  anonCloud: { title: "zkAPI only", summary: "Allows models on this PC plus zkAPI only. Tor, Cover Traffic, and prompt rewriting on this PC stay on. Providers tied to an account or a single wallet are blocked.", allowed: ["Everything in Local PC only", "zkAPI, paying with a fresh one-time key over Tor", "Connected Apps sent to this PC for free, or to zkAPI"], blocked: ["NEAR, which needs an account, and Venice and Boundless, which pay from one wallet", "Cloud traffic without Tor, and turning off Cover Traffic or prompt rewriting", "Telling providers you use Cloak, and integrations that can identify you"] },
  privateCloud: { title: "Cloud allowed", summary: "Allows models on this PC plus NEAR, Venice, Boundless, and zkAPI, and Connected Apps on any route. Each provider has its own privacy protections and way to pay.", allowed: ["This PC plus NEAR, Venice, Boundless, and zkAPI, each with its own protections", "Connected Apps on every route, local or cloud, with Cloak Firewall", "Tor for any provider, and checks that NEAR replies are signed"], blocked: ["Nothing is blocked. Each provider still keeps its own privacy, proof, and spending rules."] },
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
  phala: { label: "Phala", shortLabel: "Phala" },
  orbio_incognito: { label: "Orbio Incognito", shortLabel: "Orbio (Incognito)" },
  orbio_gateway: { label: "Orbio Gateway", shortLabel: "Orbio" },
  opengradient_private: { label: "OpenGradient Private", shortLabel: "OG Private" },
  opengradient_verified: { label: "OpenGradient Verified", shortLabel: "OG Verified" },
};
export const AI_PROFILE_CATEGORIES: Array<{ id: AiProfileCategory; title: string; hint: string }> = (
  [["about_me", "About Me", "Role, background, and domain expertise."], ["how_i_work", "How I Work", "Communication style, tools, and formatting preferences."], ["my_projects", "My Projects", "Active workstreams, repos, and long-term goals."], ["what_ive_learned", "What I've Learned", "Notes, principles, and reusable references."], ["my_instructions", "My Instructions", "Standing rules for Local AI responses."]] as const
).map(([id, title, hint]) => ({ id, title, hint }));

export const modelFixTitle = (fix: "download" | "repair", downloading: boolean) => downloading ? "Downloading Model…" : fix === "repair" ? "Repair Model" : "Download Model";
export const firstStop = (s: Phase3RuntimeStatusDto): { part: StopPart; stop: Stop } | null => s.torStop ? { part: "tor", stop: s.torStop } : s.vmStop ? { part: "vm", stop: s.vmStop } : null;
export const routeAllowedInProfile = (route: DoorRoute, profile: SecurityProfile) => route === "local" || (route === "zkapi" ? profile !== "localOnly" : profile === "privateCloud");
export function resolveAppRouteStatus(app: Pick<ConnectedAppDto, "localOnly" | "route" | "allowedAlternatives">, profile: SecurityProfile, defaultRoute: DoorRoute, failover: boolean): { blocked: boolean; route: DoorRoute | null; label: string; tone: "green" | "amber" | "neutral" } {
  if (app.localOnly) return { blocked: false, route: "local", label: "On this PC only", tone: "green" };
  const chosen = app.route ?? defaultRoute;
  if (routeAllowedInProfile(chosen, profile)) return { blocked: false, route: chosen, label: DOOR_ROUTE_META[chosen].shortLabel, tone: chosen === "local" ? "green" : "neutral" };
  const alt = app.allowedAlternatives.find((r) => routeAllowedInProfile(r, profile));
  if (alt) return { blocked: false, route: alt, label: `${DOOR_ROUTE_META[alt].shortLabel} (alt)`, tone: alt === "local" ? "green" : "amber" };
  if (failover && profile === "anonCloud") return { blocked: false, route: "zkapi", label: "zkAPI (failover)", tone: "amber" };
  return { blocked: true, route: null, label: `Blocked (${DOOR_ROUTE_META[chosen].shortLabel})`, tone: "amber" };
}
export const routeRewords = (route: DoorRoute) => route === "zkapi" || route === "venice" || route === "tempo" || route === "surplus" || route === "opengradient_verified" || route === "phala";
export const enforcesPromptRewriting = (profile: SecurityProfile) => profile === "anonCloud";

const DIGITS = /^\d+$/;
const WEI_PER_ETH = 10n ** 18n;
function microsFromDigits(whole: string, frac: string): number | null {
  if (!DIGITS.test(whole) || !/^\d{0,6}$/.test(frac)) return null;
  const m = BigInt(whole) * 1_000_000n + BigInt(frac.padEnd(6, "0"));
  return m <= BigInt(Number.MAX_SAFE_INTEGER) ? Number(m) : null;
}
const USD_FMT = new Intl.NumberFormat("en-US", { style: "currency", currency: "USD", minimumFractionDigits: 2, maximumFractionDigits: 2 });
const USD_TINY_FMT = new Intl.NumberFormat("en-US", { style: "currency", currency: "USD", minimumFractionDigits: 4, maximumFractionDigits: 4 });
const INT_FMT = new Intl.NumberFormat("en-US");
const COMPACT_FMT = new Intl.NumberFormat("en-US", { notation: "compact", maximumFractionDigits: 1 });
const RTF = new Intl.RelativeTimeFormat(undefined, { numeric: "auto" });
const DATE_MED = new Intl.DateTimeFormat(undefined, { dateStyle: "medium" });
export const formatCount = (n: number): string => (Number.isFinite(n) ? INT_FMT.format(Math.trunc(n)) : "0");
export const formatCompactCount = (n: number): string => (!Number.isFinite(n) ? "0" : Math.abs(n) < 1000 ? String(Math.trunc(n)) : COMPACT_FMT.format(Math.trunc(n)));
export const formatSignedUsd = (dollars: number): string => {
  if (!Number.isFinite(dollars)) return "$0.00";
  const sign = dollars < 0 ? "-" : "", a = Math.abs(dollars);
  return `${sign}${USD_FMT.format(a)}`;
};
export const formatMicroUsd = (microUsd: number): string => {
  if (!Number.isFinite(microUsd)) return "$0.00";
  const sign = microUsd < 0 ? "-" : "", d = Math.abs(microUsd) / 1_000_000;
  return d === 0 ? "$0.00" : d < 0.0001 ? `${sign}<$0.0001` : `${sign}${(d < 0.01 ? USD_TINY_FMT : USD_FMT).format(d)}`;
};
export const parseUsdToMicro = (raw: string): number | null => { const m = /^(\d+)(?:\.(\d{1,6}))?$/.exec(raw.trim().replace(/^\$/, "")); return m ? microsFromDigits(m[1], m[2] ?? "") : null; };
export const parseArcUsd = (raw: string): number | null => {
  let t = raw.trim().replace(/^\$/, "");
  if (t.includes(",")) { if (!/^\d{1,3}(,\d{3})+\.\d+$/.test(t) && !/^\d{1,3}(,\d{3}){2,}$/.test(t)) return null; t = t.replaceAll(",", ""); }
  const p = t.split("."); return (!p[0] && !p[1]) || p.length > 2 ? null : microsFromDigits(p[0] || "0", p[1] ?? "");
};
export const parseTopUpUsd = (raw: string): number | null => { const p = raw.trim().replace(/^\$/, "").split("."), m = p.length <= 2 ? microsFromDigits(p[0], p[1] ?? "") : null; return m && m > 0 ? m : null; };
export const exactUsd = (micros: number): string => {
  if (!Number.isFinite(micros) || micros <= 0) return "$0.00";
  const s = Math.trunc(micros), whole = Math.floor(s / 1_000_000).toLocaleString("en-US"), frac = String(s % 1_000_000).padStart(6, "0").replace(/0{1,4}$/, "");
  return `$${whole}.${frac}`;
};
export const dollarsToCents = (d: number): string => (!Number.isFinite(d) ? "$0.00" : d > 0 && d < 0.01 ? "<$0.01" : d < 0 && d > -0.01 ? "-<$0.01" : d.toLocaleString("en-US", { style: "currency", currency: "USD" }));
export function ethText(wei: string, up = false): string | null {
  if (!DIGITS.test(wei)) return null;
  const unit = 10n ** 12n, value = BigInt(wei), rest = value % unit;
  let micro = value / unit;
  if (up ? rest > 0n : rest * 2n > unit || (rest * 2n === unit && micro % 2n === 1n)) micro += 1n;
  if (value > 0n && micro === 0n) return "<0.000001 ETH";
  const frac = (micro % 1_000_000n).toString().padStart(6, "0").replace(/0+$/, "");
  return `${(micro / 1_000_000n).toLocaleString("en-US")}${frac ? `.${frac}` : ""} ETH`;
}
export const ethTextGwei = (gwei: number) => (!Number.isFinite(gwei) || gwei < 0 ? "0 ETH" : (ethText((BigInt(Math.trunc(gwei)) * 1_000_000_000n).toString()) as string));
export const ethExact = (wei: string): string | null => (!DIGITS.test(wei) ? null : ((v) => { const f = (v % WEI_PER_ETH).toString().padStart(18, "0").replace(/0+$/, ""); return `${v / WEI_PER_ETH}${f ? `.${f}` : ""}`; })(BigInt(wei)));
export const weiFromEth = (typed: string): string | null => { const m = /^(\d*)(?:\.(\d{0,18}))?$/.exec(typed.trim()); return m ? `${m[1]}${(m[2] ?? "").padEnd(18, "0")}`.replace(/^0+/, "") || null : null; };
export function parseDepositDollars(text: string): { micros: number | null; over50: boolean } {
  const m = /^(\d+)(?:\.(\d{0,6}))?$/.exec(text.trim().replaceAll("$", "")), micros = m ? microsFromDigits(m[1], m[2] ?? "") : null;
  return { micros: micros && micros > 0 && micros <= 1_000_000_000_000 ? micros : null, over50: m !== null && (micros === null || micros > 50_000_000) };
}
export const zkapiBand = (expiryTs: number, nowMs: number): "far" | "near" | "due" => { const left = expiryTs * 1000 - nowMs; return left <= 0 ? "due" : left <= 10 * 86_400_000 ? "near" : "far"; };
export function zkapiConfirmBlock(status: ZkApiWalletStatusDto, route: ZkApiRoute, quote: ZkApiQuote): string | null {
  const chain = status.wallet.view.chain;
  if (!chain || !DIGITS.test(chain.balanceWei)) return null;
  const balance = BigInt(chain.balanceWei);
  if (route !== "return" && chain.paused) return "Paused by operator";
  if (route === "withdrawal") return DIGITS.test(quote.requiredFeeWei) && balance < BigInt(quote.requiredFeeWei) ? "Not enough ETH for the fee" : null;
  if (!DIGITS.test(quote.requiredTotalWei)) return null;
  const total = BigInt(quote.requiredTotalWei);
  return balance < total ? `Not enough ETH: ${ethText((total - balance).toString(), true)} more needed` : null;
}
export function zkapiQuoteDollars(quote: ZkApiQuote, wei: string): number | null {
  if (quote.inputMicroUsd === null || !DIGITS.test(quote.principalWei) || !DIGITS.test(wei)) return null;
  const principal = BigInt(quote.principalWei);
  return principal === 0n ? null : Number((BigInt(quote.inputMicroUsd) * BigInt(wei) * 1_000n) / principal) / 1e9;
}
export interface OrbioAccountKeyInfoDto { balanceUsd: number | null; usageUsd: number | null; limitUsd: number | null; appFeeBps: number | null; label: string | null; scopes: string[]; checkedAt: string; }
export interface OrbioConnectionStatusDto { state: "disconnected" | "connected" | "suspendedByProfile" | "refreshUncertain" | "revoked"; allowedInCurrentProfile: boolean; profileNotice: string | null; clientId: string; grantedScopes: string[]; expiresAtUnix: number | null; keyInfo: OrbioAccountKeyInfoDto | null; uncertainReason: string | null; }
export interface OrbioEvidenceScopeDto { provider: "phala" | "near" | "orbio-private"; softwareTrust: string; keySource: string; upstreamEvidence: string; composePinned: boolean; keyCustodyAppraised: boolean; honestyNote: string; }
export interface OrbioVerificationReceiptDto { operationId: string; receiptId: string | null; servingProvider: string; model: string; protocol: string; outcome: string; scope: OrbioEvidenceScopeDto; attestationChecks: string[]; receiptChecks: string[]; promptTokens: number | null; completionTokens: number | null; costStatus: string; chargeNotice: string | null; recordedAt: string; }
export interface OrbioSuiteStatusDto { connection: OrbioConnectionStatusDto; incognitoWorkerReady: boolean; incognitoWorkerDetail: string; torQualified: boolean; recentReceipts: OrbioVerificationReceiptDto[]; unresolvedOperations: number; }
export interface OrbioPrivateModelDto { provider: "phala" | "near" | "orbio-private"; id: string; name: string; contextLength: number | null; maxOutputTokens: number | null; inputUsdPerMtok: number | null; outputUsdPerMtok: number | null; }
export interface OrbioGatewayModelDto { id: string; name: string; contextLength: number | null; supportsTools: boolean; supportsVision: boolean; inputUsdPerMtok: number | null; outputUsdPerMtok: number | null; }
export interface OrbioPrivateTextResultDto { operationId: string; provider: string; model: string; text: string; reasoning: string | null; receipt: OrbioVerificationReceiptDto; }
export interface OrbioToolSpecDto { name: string; description: string; category: string; requiresSocialScope: boolean; requiresPublishConsent: boolean; estimatedCostMicroUsd: number | null; }
export interface OrbioInfraToolSpecDto { name: string; description: string; mutatesRemoteState: boolean; requiresExpiryConsent: boolean; }

export interface SecretsBrokerKeySettingDto { cache_seconds?: number | null; git_signing_only: boolean; }
export interface SecretsBrokerPolicyDto { host_label: string; op_path: string; allowed_vaults: string[]; ssh_keys: string[]; key_settings: Record<string, SecretsBrokerKeySettingDto>; approval_cache_seconds: number; ssh_approval_max_minutes: number; approval_timeout_seconds: number; error?: string | null; }
export interface SecretsBrokerApprovalDto { id: string; hosts: string[]; keys: string[]; why: string; secondsLeft: number; }
export interface SecretsBrokerKnownHostDto { id: string; alias: string; allNames: string[]; keyType: string; fingerprint: string; rawLine: string; }
export interface SecretsBrokerAuditEntryDto { id: string; ts: string; kind: string; decision: string; host: string; summary: string; detail?: string | null; }
export interface SecretsBrokerTunnelStateDto { state: "stopped" | "connecting" | "running" | "retrying" | "error"; host?: string | null; id?: string | null; detail?: string | null; }
export interface SecretsBrokerSnapshotDto {
  isRunning: boolean; policy: SecretsBrokerPolicyDto; knownHosts: SecretsBrokerKnownHostDto[]; activeApprovals: SecretsBrokerApprovalDto[]; recentAudit: SecretsBrokerAuditEntryDto[];
  opCliPath: string | null; onePasswordAgentAvailable: boolean; biometricsLabel: string; localCliInstalled: boolean; remoteHost: string; tunnelState: SecretsBrokerTunnelStateDto;
  secretsSocketPath: string; agentSocketPath: string; baseDir: string; upstreamAgentPath: string; agentInstructionsSnippet: string; statusMessage?: string | null;
}

export interface OpenFaceSelectionDto {
  id: string; mirrorUrl: string; repoType: string; repoId: string; revision: string; subset: string;
  partIndex: number; partTotal: number; infohashV1: string; infohashV2: string;
  manifestSha256: string; signedPayloadSha256: string;
  archiveOnly: boolean; trustPolicyVersion: string;
}
export interface LiveModelShareTransferDto {
  selection: OpenFaceSelectionDto | null;
  id: string; kind: "download-https" | "download-p2p" | "seed"; repoId: string; installId: string | null;
  infohashV1: string; infohashV2: string | null; phase: string;
  downloadedBytes: number; uploadedBytes: number; totalBytes: number;
  livePeers: number; downloadSpeedBps: number; uploadSpeedBps: number; uploadCapBps: number | null;
  error: string | null; updatedAt: string;
}
export interface CommittedShareInstallDto {
  installId: string; artifactId: string; groupId: string; repoId?: string | null; licenseSpdx?: string | null; totalBytes: number; runtimeViewDir: string;
}
export interface ModelShareStatusDto {
  posture: { platform: string; sandboxMode: string; sandboxEnforced: boolean; parentDeathWired: boolean; detail: string };
  capabilities: { protocolVersion: number; engineName: string; engineVersion: string; disableUploadCompiled: boolean; v1ExactMetainfo: boolean; hybridV1V2Interop?: boolean; bep47PaddingSupported?: boolean; upnpDisabledByDefault: boolean; lsdDisabledByDefault: boolean; dhtDisabledInV1Pilot: boolean; readOnlySeedSupported: boolean };
  coordinator: {
    policyEpoch: number; securityProfile: SecurityProfile; offlineSessionEnforced: boolean;
    installs?: Record<string, CommittedShareInstallDto>;
    shares?: Record<string, { pauseReasons: string[] }>;
  };
  liveTransfers?: LiveModelShareTransferDto[];
  workerBinaryAvailable?: boolean;
  seedBlocks?: Record<string, string>;
}
export interface OpenFaceAuditedItemDto {
  selection: OpenFaceSelectionDto; downloadIssue: string | null;
  files: { path: string; size: number; sha256: string; url: string }[];
  repoId: string; repoType: string; revision: string; upstreamUrl: string; license: string | null;
  totalSizeBytes: number; fileCount: number; formats: string[]; infohashV1: string; infohashV2: string; magnetUri: string;
  seederCount: number; trackerSeeders: number; trackerLeechers: number; health: string; hasTorrentBlob: boolean;
  locallyVerifiedWitnesses: number; validSignatureCount: number; trustBadge: string; pickleWarningFiles: string[];
  seedingEligible: boolean; seedingDenialReason: string | null; summary: string; torrentUrl: string;
}
export interface OpenFaceBrowseResponseDto {
  mirrorUrl: string; total: number; items: OpenFaceAuditedItemDto[]; note: string;
  stats?: { total_repos: number; verified_repos: number; endangered_count: number; active_swarm_seeders: number; active_swarm_leechers: number } | null;
}
export interface LocalTorrentInspectDto {
  kind: "torrent" | "magnet";
  torrent?: { name: string; infohashV1: string; infohashV2?: string | null; isHybridV2?: boolean; paddingFileCount?: number; metainfoSha256: string; rawInfoSha256: string; totalBytesDecimal: string; fileCount: number; pickleWarningFiles?: string[]; trustBadge: string; installPermitted: boolean };
  magnet?: { infohashV1: string; infohashV2?: string | null; isHybridV2?: boolean; displayName: string | null; trackerHints: string[]; webseedHints?: string[]; trustBadge: string; note: string };
}

export function liveActiveGrants(grants: PermissionGrant[], apps: ConnectedAppDto[], doorPaused: boolean): PermissionGrant[] {
  if (doorPaused) return [];
  const activeIds = new Set(apps.filter((a) => !a.paused).map((a) => a.id));
  return grants.filter((g) => activeIds.has(g.appId));
}
export const formatMicroUsdInput = (microUsd: number) => (microUsd / 1_000_000).toFixed(2);
export const formatRelativeTime = (iso: string): string => {
  const parsed = Date.parse(iso);
  if (!Number.isFinite(parsed) || parsed <= 0) return "Unknown";
  const diffSec = Math.round((parsed - Date.now()) / 1000), abs = Math.abs(diffSec);
  if (diffSec > 0 && diffSec <= 300) return "just now";
  if (abs < 60) return "just now";
  if (abs < 3600) return RTF.format(Math.trunc(diffSec / 60), "minute");
  if (abs < 86400) return RTF.format(Math.trunc(diffSec / 3600), "hour");
  if (abs < 7 * 86400) return RTF.format(Math.trunc(diffSec / 86400), "day");
  return DATE_MED.format(new Date(parsed));
};
