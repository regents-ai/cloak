// TypeScript DTOs mirroring `windows/src-tauri/src/contract.rs` (`camelCase` JSON).
export type SecurityProfile = "localOnly" | "anonCloud" | "privateCloud";
export type FirewallPreset = "standard" | "strict" | "paranoid";
export type FirewallRewriteMode = "review" | "automatic" | "off";
export type DoorRoute =
  | "local" | "near" | "venice" | "tempo" | "surplus" | "boundless_x402" | "boundlessX402" | "boundless_key" | "boundlessKey" | "zkapi"
  | "prime_inference" | "openrouter" | "engy" | "deepinfra" | "akashml"
  | "malibu" | "gray" | "antseed" | "chutes" | "phala" | "pearl" | "blackthorn"
  | "orbio_incognito" | "orbio_gateway"
  | "opengradient_private" | "opengradient_verified";
export type TripwireDecision = "block" | "scrubAndSend" | "rerouteLocal";
export type ProjectRoutePreference = "keepCurrent" | DoorRoute;
export type ChatAttachmentKind = "text" | "pdf" | "document" | "image" | "audio" | "video";
export type ChatTurnFailure = "notSent" | "mayHaveSent";
export type ResponseEffort = "low" | "medium" | "high";
export type VenicePays = "wallet" | "key";
export type ProofFreshness = "everyMessage" | "tenMinutes" | "oneHour";
export type FreeMemory = "twoMinutes" | "fiveMinutes" | "fifteenMinutes" | "oneHour" | "never";
export type SmartPrivatePreset = "fast" | "coding" | "reasoning";
export type VaultWalletKind = "tempo" | "venice" | "surplus" | "arc" | "opengradient" | "arkhai" | "zkapi";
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
  | "createTask" | "claimTask" | "submitWork" | "submitBid" | "selectBidWinner"
  | "submitPitch" | "selectPitch" | "enterCampaign" | "campaignPause" | "campaignResume"
  | "campaignSettle" | "campaignTopUp" | "acceptSubmission" | "acceptSubmissions"
  | "releaseTask" | "rejectDelivery" | "rejectSubmission" | "requestRevision"
  | "settleTask" | "refundExpired" | "requesterTimeout" | "forfeitClaim"
  | "cancelTask" | "rateTask" | "declineHire" | "startReview" | "appealVerdict"
  | "updateTask" | "hookCall" | "setWithdrawalAddress" | "withdraw";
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
  malibuAttribution?: boolean;
  engyRequireZdr?: boolean; engyAllowedRegions?: string[]; engyRequestToploc?: boolean;
  chutesE2eeEnabled?: boolean;
  offlineSessionEnforced?: boolean;
  paranoidModeEnabled?: boolean;
  orbioTor?: boolean;
  pearlResidency?: "global" | "enterpriseEu" | "enterpriseCustom" | string;
  pearlStorePrompts?: "unknownUserDeclared" | "declaredOff" | "declaredOn" | string;
  pearlTor?: boolean;
  configLoadError?: string | null; quarantinedConfigPath?: string | null; secretBacking?: SecretBackingDto | null; credentialsLocked?: boolean; credentialsLockedReason?: string | null;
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
export interface ChatAttachment {
  name: string;
  text: string;
  truncated: boolean;
  kind?: ChatAttachmentKind;
  detail?: string | null;
  imageDataBase64?: string | null;
  imageMimeType?: string | null;
  videoDataUri?: string | null;
}
export interface ChatHistoryMessage { role: "user" | "assistant"; content: string; reworded: string | null; attachments: ChatAttachment[]; }
export type TurnWording = { kind: "asWritten" } | { kind: "original" } | { kind: "reworded"; text: string };
export interface ChatTurnRequest { turnId: string; chatId: string; route: DoorRoute; model: string; prompt: string; wording: TurnWording; history: ChatHistoryMessage[]; attachments: ChatAttachment[]; allowScrubAndSend?: boolean; useRag: boolean; continued?: boolean; reviewed?: string; pays?: VenicePays; allowDegradedNeural?: boolean; localServerUrl?: string | null; omitLocalContext?: boolean; }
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
export interface ProviderCredentialsStatusDto { hasNearKey: boolean; hasVeniceKey: boolean; hasSurplusKey?: boolean; configuredProviders?: string[]; providerKeyMeta?: Record<string, ProviderKeyMetadataDto>; nearSidecarAvailable: boolean; nearSidecarPath: string | null; senderSidecarAvailable: boolean; torSocksAvailable: boolean; torSocksAddr?: string | null; activeLocalServerUrl: string | null; secretBacking?: SecretBackingDto | null; credentialsLocked?: boolean; credentialsLockedReason?: string | null; }
export interface SmartPrivateSuggestionDto { preset: SmartPrivatePreset; route: Exclude<DoorRoute, "local">; ready: boolean; }
export interface NearAttestationResultDto {
  ok: boolean;
  model: string;
  modelServers: number;
  gpus: number;
  modelKeyFingerprint: string | null;
  gatewayTlsSha256?: string | null;
  tlsProtocol: string | null;
  tlsKeyExchange: string | null;
  hybridPqc: boolean;
  summary: string;
}
export interface PhalaCheckResultDto { ok: boolean; summary: string; proof: PhalaProof | null; }
export interface BlackthornVerifyCheckDto {
  name: string;
  ok: boolean;
  detail: string;
}
export interface BlackthornPolicySummaryDto {
  policySha256: string;
  gpuRootSha384: string;
  secretLabel: string | null;
  requiresMeasurements: boolean;
  pinnedProgramWrites: number;
  pinnedLaunchWrites: number;
  modelWeightsSha256: string | null;
  memoryRegionCount: number;
}
export interface BlackthornAttestationBundleDto {
  verified: boolean;
  verifiedAt: string;
  host: string;
  viaTor: boolean;
  cpuTeeInTrustChain: boolean;
  trustModelSummary: string;
  policy: BlackthornPolicySummaryDto;
  transparencyLogged: boolean;
  transparencyReleaseDate: string | null;
  transparencySourceRevision: string | null;
  transparencyModelName: string | null;
  sigstoreVerified?: boolean;
  sigstoreSigner?: string | null;
  rekorLogIndex: number | null;
  rekorIntegratedTime: number | null;
  mpcPartyCount: number;
  mpcRosterMatchesPinned: boolean;
  checks: BlackthornVerifyCheckDto[];
  cliChecks: BlackthornVerifyCheckDto[];
  cliGpuDevice?: string | null;
  cliDriverVersion?: string | null;
  cliVbiosVersion?: string | null;
  summary: string;
}
export interface BlackthornModelSpecDto {
  id: string;
  displayName: string;
  mode?: string;
  weightsSha256: string;
  contextTokens: number;
  maxOutputTokens: number;
  defaultTemperature: string;
  hardware: string;
  huggingfaceUrl: string | null;
  textOnly: boolean;
  supportsTools: boolean;
  supportsStreaming: boolean;
  supportsPrefixCache: boolean;
}
export interface BlackthornReceiptDto {
  id: string;
  timestamp: string;
  model: string;
  promptTokens: number;
  cachedPromptTokens: number;
  completionTokens: number;
  estimatedMicroUsd: number;
  policySha256: string | null;
  weightsSha256: string | null;
  gpuHardware: string;
  mpcPartyCount: number;
  verified: boolean;
}
export interface BlackthornGatewayAttestationSummaryDto {
  reachable: boolean;
  nonceMatched: boolean;
  platform: string;
  product?: string | null;
  tlsSpkiSha256: string;
  signerEd25519Pubkey: string;
  issuedAt?: string | null;
  checkedAt: string;
  viaTor: boolean;
  cvmModels: string[];
  summary: string;
}
export interface BlackthornBridgeProbeDto {
  reachable: boolean;
  baseUrl: string;
  models: string[];
  checkedAt: string;
  detail: string;
}
export interface BlackthornBridgeStatusDto {
  running: boolean;
  managed: boolean;
  port: number;
  pid: number | null;
  liveModels: string[];
  lastError: string | null;
}
export interface BlackthornStatusSnapshotDto {
  state: {
    revision: number;
    config: {
      connectionMode?: "directCvm" | "localBridge";
      bridgePort: number;
      attestationHost: string;
      selectedModelId: string;
      viaTorAttestation: boolean;
      requireVerifiedAttestation: boolean;
      dailySpendCapMicroUsd: number;
      perRequestCapMicroUsd: number;
    };
    lastAttestation: BlackthornAttestationBundleDto | null;
    lastCvmAttestation?: BlackthornGatewayAttestationSummaryDto | null;
    lastCvmModels?: string[];
    lastBridgeModels: string[];
    lastBridgeCheckedAt: string | null;
    receipts: BlackthornReceiptDto[];
  };
  spend: {
    utcDay: string;
    settledTodayMicroUsd: number;
    dailyCapMicroUsd: number;
    remainingTodayMicroUsd: number | null;
    totalRequests: number;
    totalCachedTokens: number;
  };
  cli: {
    installed: boolean;
    path: string | null;
    version: string | null;
    supportsFullAttestation: boolean;
    platformNote: string;
  };
  bridge?: BlackthornBridgeStatusDto;
  nativeCliSupported?: boolean;
  knownModels: BlackthornModelSpecDto[];
  hasApiKey: boolean;
  doorPort: number;
}
export interface GrayConfigDto {
  routingMode: string;
  trustedHosts: boolean;
  excludeRelayChanges: boolean;
  viaTor: boolean;
  pinRef: string | null;
  selectedModel: string;
}
export interface GrayModelPricingDto {
  inputMicrousdPerMillion?: number;
  outputMicrousdPerMillion?: number;
}
export interface GrayCatalogModelDto {
  id: string;
  displayName: string;
  providerCount: number;
  protocols: string[];
  pricing: GrayModelPricingDto;
}
export interface GrayIncidentSummaryDto {
  id: string;
  title: string;
  status: string;
  updatedAt?: string;
}
export interface GrayDisclosureFactsDto {
  gatewayTeeBoundary: string;
  modelHostBoundary: string;
  receiptVerificationNote: string;
  megaethSettlementNote: string;
  providerEconomicsNote: string;
  providerHoldbackAndChecksNote: string;
}
export interface GrayCatalogSnapshotDto {
  models: GrayCatalogModelDto[];
  incidents: GrayIncidentSummaryDto[];
  disclosures: GrayDisclosureFactsDto;
  warnings: string[];
  fetchedAt: string;
}
export interface GrayKeyStatusDto {
  name: string;
  balanceMicroUsd?: number;
  limitRemainingMicroUsd?: number;
  trustedHostsOnly: boolean;
  allowedModels: string[];
  fetchedAt: string;
}
export interface GrayClauseCheckDto {
  clause: string;
  passed: boolean;
  level: string;
  message: string;
}
export interface GrayValidationReportDto {
  readyToConnect: boolean;
  isBedrock: boolean;
  derivedRequestPath?: string;
  derivedModelsListUrl?: string;
  checks: GrayClauseCheckDto[];
  blockingIssues: string[];
  advisories: string[];
}
export interface GrayProbeResultDto {
  urlProbed: string;
  httpStatus: number;
  latencyMs: number;
  redirectFree: boolean;
  modelsDiscovered: number;
  sampleModels: string[];
  summary: string;
}
export interface GrayMatchedRouteDto {
  modelId: string;
  providerRef: string;
  supplierRef: string;
  supplierLabel: string;
  protocol: string;
  verificationStatus: string;
}
export interface GrayRoutePlanDto {
  cloakBaseUrl: string;
  routingHeaderJson: string;
  envSnippet: string;
  laneVerifySnippet: string;
}
export interface GrayStatusSnapshotDto {
  config: GrayConfigDto;
  catalog: GrayCatalogSnapshotDto | null;
  disclosures: GrayDisclosureFactsDto;
  defaultModel: string;
  routePlan: GrayRoutePlanDto;
  hasApiKey: boolean;
  doorPort: number;
  mcpToolCount: number;
}
export interface VeniceConnectionCheckDto { ok: boolean; modelCount: number; sampleModels: string[]; viaTor: boolean; latencyMs: number; summary: string; }
export interface VaultWalletDto { id: string; kind: VaultWalletKind; address: string; label: string; createdAt: string; }
export interface VaultExportResultDto { path: string; entryCount: number; sha256Prefix: string; summary: string; }
export interface VaultInspectResultDto { version: number; exportedAt: string; entries: VaultWalletDto[]; }
export interface VaultImportResultDto { importedCount: number; skippedDuplicates: number; wallets: VaultWalletDto[]; }
export interface ChainBalanceSummaryDto { totalFormattedUsd: string; totalEthText: string | null; isEthOnly: boolean; isLowBalance: boolean; exceedsBetaGuidance: boolean; hasUnavailableChains?: boolean; chains: Array<{ id: string; name: string; assetLabel: string; amountText: string; detailText: string | null; hasBalance: boolean; address: string | null; unavailable?: boolean; error?: string | null }>; }
export interface BridgeQuoteDto extends BridgeAmounts { etaSeconds: number; gaslessPermit: boolean; depositAddress: string; privacyNotice: string; circleNote: string | null; }
export interface BridgeTransferRecordDto extends BridgeAmounts { status: string; txHash: string | null; summary: string; createdAt: string; updatedAt: string; }
export interface UnfilteredAdapterDto { id: string; repo: string; totalBytes: number; downloadedBytes: number; installed: boolean; }
export type LocalModelCategory = "fastDecisions" | "everydayAgentic" | "smarterSlower" | "scientific" | "uncensoredAbliterated";
export interface GgufModelStatusDto {
  id: string; name: string; role: string; catalogCategory?: LocalModelCategory; engine?: string; externalRuntimeNote?: string | null;
  quant: string; repo: string; filename: string; downloadGb: number; workingMemoryGb: number; needsMemoryGb: number;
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
  measurementVersion?: "monotonicStreamingV2" | "legacyWallClockNonStreaming" | null;
  firstGenTokenMs?: number | null; firstVisibleTokenMs?: number | null; decodeMsExclPrefill?: number | null;
  promptTokens?: number | null; completionTokens?: number | null;
  checks: EvaluationCheckResultDto[];
}
export interface PinnedArtifactStoreDto { artifacts: ModelArtifactDto[]; profiles: ExecutionProfileDto[]; evaluations: EvaluationRunDto[]; activeArtifactId: string | null; }
export interface ModelFileSpecDto { path: string; remotePath: string; sourceRepo: string; sourceRevision: string; size: number; sha256: string; }
export interface HfGgufCandidateDto { id: string; filename: string; quantLabel: string; files: ArtifactFileEntryDto[]; totalBytesKnown: number | null; hasMissingSizes: boolean; splitShardCount: number; hasMmprojSibling: boolean; downloadSpecs: ModelFileSpecDto[]; }
export interface HfRepoInspectionDto {
  repoId: string; commitSha: string; browserUrl: string; gated: boolean; gatedNotice: string | null; license: string | null;
  candidates: HfGgufCandidateDto[]; selectedCandidateId: string | null; selectedArtifact: ModelArtifactDto | null;
  inspectStats: { requestsUsed: number; bytesFetched: number; totalFileSize: number | null } | null;
  compatibility: CompatibilityVerdictDto;
  privacyNotice: string;
  filteredAuxiliaryGgufCount?: number;
}
export interface HfSearchHitDto { repoId: string; author: string; downloads: number; likes: number; gated: boolean; lastModified: string | null; tags: string[]; browserUrl: string; }
export interface HfSearchResponseDto { query: string; hits: HfSearchHitDto[]; privacyNotice: string; }
export interface ExtendedEvalSummaryDto { run: EvaluationRunDto; warmupRuns: number; samplesCollected: number; warmTtftMedianMs: number | null; decodeTokPerSecMedian: number | null; p50Ms: number | null; p95Ms: number | null; }
export interface CompareSideResultDto { label: string; artifactId: string; profileFingerprint: string; outcome: string; reply: string; latencyMs: number; outputTokens: number | null; tokPerSec: number | null; error: string | null; }
export interface ProfileComparisonReportDto { comparisonId: string; comparedAt: string; prompt: string; baseline: CompareSideResultDto; candidate: CompareSideResultDto; localApiFeesUsd: number; costNote: string; referenceRateNote: string | null; baselinePreservedNote: string; }
export interface OfflineReadinessReportDto { workflowName: string; readyOffline: boolean; items: Array<{ id: string; label: string; ready: boolean; detail: string }>; summary: string; }
export interface PlatformIsolationPostureDto { platform: string; level: string; mechanism: string; note: string; }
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
export interface PhalaReceiptSummary { appId: string; composeSha256: string; keyId: string; keysetDigest: string; passedAt: string; receiptId: string; repoCommit: string; repoUrl: string; requestSha256: string; responseSha256: string; servedAt: string; tlsKeyExchange?: string; tlsProtocol?: string; upstreamHosts: string[]; }
export interface CloudReceipt { receiptID: string; sentAt: string; providerName: string; modelName: string; destination: string; transport: string; rewrittenLocally: boolean; replacementCount: number; spendingMethod: string; spendingDetail: string; nearSignature?: { kind: "provider_tee" | "gateway" | "unverified"; verified: boolean; requestHash?: string; responseHash?: string; chatId?: string }; phala?: PhalaReceiptSummary; usage?: CloudUsageReceipt; }
export interface HardwareTrust { allowsNear: boolean; offlineSessionEnforced?: boolean; model: string; nearTor: boolean; torRunning: boolean; helperInstalled: boolean; requireSignature: boolean; freshness: ProofFreshness; check: { checkedAt: string; modelServers: number; gpus: number; tlsProtocol: string | null; tlsCipherSuite: string | null; tlsKeyExchange: string | null; postQuantum: boolean; viaTor: boolean } | null; checkStop: string | null; sessions: Array<{ recordedAt: string; viaTor: boolean; tlsProtocol: string; tlsKeyExchange: string }>; }
export interface ReleaseTrust { version: string; binarySha256: string | null; signature: { status: SignatureStatus; detail: string; signer: string | null; thumbprint: string | null }; updateKeyId: string | null; commands: Array<{ label: string; command: string }>; }
export type ExpiryTrust = { state: "off" } | { state: "notRunning" } | { state: "noDeposit" } | { state: "deposit"; expiresAt: string } | { state: "unreadable"; reason: string };
export interface ExpiryCareDto { status: ExpiryScheduleStatus; detail: string; autoWithdrawBeforeExpiry: boolean; reminders: ExpiryReminder[]; veniceKeyExpiry?: { expiresAt: string; status: ExpiryScheduleStatus; detail: string; reminders: ExpiryReminder[] }; }
export interface FormalSpecItem {
  id: string;
  title?: string;
  name: string;
  engine: string;
  scope: string;
  platforms?: string[];
  configCount?: number;
  evidenceStatus?: string;
  traceConformanceChecked?: boolean;
  devOnly?: boolean;
  mappedCode: string;
  summary?: string;
  invariants: string[];
}
export interface FormalStatusLegend { modeled: string; checked: string; implemented: string; }
export interface FormalVerificationCatalog {
  schemaVersion?: number;
  sourceManifest?: string;
  checker?: string;
  tlaModelCount: number;
  tlaConfigCount: number;
  z3EvaluatedCount: number;
  z3UnsupportedCount: number;
  lean4TheoremCount?: number;
  lean4Toolchain?: string;
  traceConformanceCheckCount?: number;
  z3SummaryNote: string;
  scopeDisclaimer: string;
  statusLegend?: FormalStatusLegend;
  stateMachines: FormalSpecItem[];
  containmentPolicies: FormalSpecItem[];
  lean4Models?: FormalSpecItem[];
}
export interface TrustProofsSnapshotDto { profile: SecurityProfile; hardware: HardwareTrust; release: ReleaseTrust; expiry: ExpiryTrust; expiryCare: ExpiryCareDto; receipts: CloudReceipt[]; formalCatalog?: FormalVerificationCatalog; }
export type VerifyReceiptBundleResultDto = { fileName: string; usageSummary?: string; isCryptographicallySigned?: boolean; honestySummary?: string | null } & ({ outcome: "intact"; entryCount: number; release: string; bundleSha256: string } | { outcome: "altered" } | { outcome: "unsupported" } | { outcome: "unreadable" } | { outcome: "tooLarge" });

// Parity DTOs (Surplus, Cost Estimates, Inbox, AI Profile, Permissions, Account, Companion, Telemetry, Taskmarket)
export interface VeniceTopUpGuard { amountMicroUsd: number; beforeUsdcMicroUsd: number | null; beforeCreditMicroUsd: number | null; }
export interface SurplusTurnReceipt { requestedModel: string | null; actualModel: string | null; provider: string | null; providerFamily: string | null; requestId: string | null; routingDecisionMs: number | null; costUsd: string | null; discountPct: number | null; paymentScheme: "exact" | "upto" | null; modelMismatch: boolean; }
export interface SurplusProviderCatalog { providers: Array<{ id: string; name: string; trusted: boolean; zdr: boolean; privacyLevel: string | null }>; }
export interface SurplusPermit2Status { address: string; usdcBalanceMicroUsd: number; allowanceMicroUsd: number; approved: boolean; }
export interface SurplusRouteProbeResult { ok: boolean; model: string; latencyMs: number; receipt: SurplusTurnReceipt | null; summary: string; }
export type AppSettingsPatch = Partial<
  Pick<
    AppStateSnapshot,
    | "doorPaused" | "localVoiceAutoSpeak" | "localUseDownloadedVoice" | "responseEffort" | "freeMemory"
    | "unfilteredLocal" | "doorModel" | "veniceAllTiers" | "venicePays" | "proofFreshness" | "welcomed"
    | "completedCodingAgentQuickstart" | "quickBarShortcut" | "checkUpdatesAutomatically"
    | "autoWithdrawBeforeExpiry" | "localUseMemory" | "localSyncHermesMemory" | "localShareMachineInfo"
    | "localUseAiProfile" | "surplusPrivacyLevel" | "surplusRequireZdr" | "surplusTrustedOnly"
    | "surplusRouteObjective" | "surplusMinDiscountPct" | "surplusProviderPin" | "surplusMaxTurnMicroUSD"
    | "surplusPreferPermit2Upto" | "primeTor" | "primeTeamId" | "primeShowGatewayModels"
    | "openrouterRequireZdr" | "openrouterAllowedHosts" | "openrouterAttribution" | "malibuAttribution"
    | "engyRequireZdr" | "engyAllowedRegions" | "engyRequestToploc" | "chutesE2eeEnabled"
    | "offlineSessionEnforced" | "orbioTor" | "pearlTor"
  >
> & {
  smartPrivatePreset?: SmartPrivatePreset;
  acceptWalletTerms?: boolean;
  acceptAnonFundsTerms?: boolean;
  clearVeniceUncertainTopUp?: boolean;
  clearSurplusUncertainPayment?: boolean;
};

export interface MalibuPoolCountsDto {
  totalProviders: number;
  ready: number;
  busy: number;
  degraded: number;
  draining: number;
  unavailable: number;
}

export interface MalibuMergedModelDto {
  id: string;
  statusId?: string | null;
  aliases: string[];
  available: boolean;
  providerCount: number;
  readyProviderCount: number;
  totalSlots: number;
  slotsFree: number;
  maxContextTokens?: number | null;
  maxOutputTokens?: number | null;
  tools: boolean;
  reasoning: boolean;
  responseFormat: boolean;
  vision: boolean;
  hashVerificationStatus?: string | null;
  verifiedProviderCount?: number | null;
  ttftP50Ms?: number | null;
  ttftP95Ms?: number | null;
  decodeTokPerSP50?: number | null;
  uptime24hPct?: number | null;
  cacheHitRatePct?: number | null;
  sampleCount24h?: number | null;
}

export interface MalibuDisclosureFactsDto {
  isHardwareTeeVerified: boolean;
  weightHashStatus: string;
  computeIntegrityStatus: string;
  plaintextBoundaryStatus: string;
  appAttestBoundary: string;
  usdcEarningsNotice: string;
  malibuPointsNotice: string;
}

export interface MalibuPoolSnapshotDto {
  status: string;
  degraded: boolean;
  checkedAt?: string | null;
  pool: MalibuPoolCountsDto;
  models: MalibuMergedModelDto[];
  disclosures: MalibuDisclosureFactsDto;
  rateLimitRetryAfterSecs?: number | null;
  warnings: string[];
  fetchedAt: string;
}

export interface MalibuHarnessRecipeDto {
  id: string;
  label: string;
  snippet: string;
  note: string;
}

export interface MalibuAgentRoutePlanDto {
  route: string;
  modelId: string;
  cloakBaseUrl: string;
  apiKeyPolicy: string;
  allowedByPosture: boolean;
  blockReason?: string | null;
  apiKeyConfigured: boolean | null;
  privacyShieldEnabled: boolean | null;
  torRequested: boolean;
  torRunning: boolean;
  hostingPlatformNote: string;
  plaintextDisclosure: string;
  envSnippet: string;
  recipes: MalibuHarnessRecipeDto[];
}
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
export interface RegentsItem { title: string; detail: string; kind: string; url: string; op: string; input: string; }
export interface RegentsReply { items: RegentsItem[]; updated: string; }
export interface RegentsAccountStatusDto { connected: boolean; suspendedByProfile: boolean; allowedInCurrentProfile?: boolean; profileNotice: string | null; deviceId: string | null; account: RegentsAccountSummary | null; }
export interface RegentsTechtreeOrderDto { id: string; title: string; lane: string; offer?: string | null; state: string; active: boolean; paymentRail?: string | null; payerWallet?: string | null; paymentTransactionHash?: string | null; preferredModel?: string | null; stage?: string | null; progressPercent?: number | null; verdict?: string | null; requestedAt?: string | null; deliveredAt?: string | null; packageReady: boolean; packageFilename?: string | null; packageSha256?: string | null; downloadUrl?: string | null; orderUrl?: string | null; fileverseOutputUrl?: string | null; }
export interface RegentsTechtreeDownloadResultDto { orderId: string; savedPath: string; filename: string; sha256: string; sizeBytes: number; }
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
  idempotencyKey: string; requestPath?: string; requestBodyJson?: string; approvalSummary: string; exactEffect: string; approvedByHuman: boolean; biometricVerified?: boolean; approvedAt?: string | null; approvalExpiresAt?: string | null; inspectedTermsDigest?: string | null; acceptanceScope?: string | null; proposedBy?: string | null; proposalHash?: string | null; policyEpoch?: number | null;
  approvedMaxMicroUsd: number; escrowMicroUsd: number; feeCeilingMicroUsd: number; paymentTxHash?: string | null; remoteIntentId?: string | null; remoteIntentStatus?: string | null; refundTxHash?: string | null;
  paymentOutcome: TaskmarketOutcomeTrack; taskActionOutcome: TaskmarketOutcomeTrack; indexingOutcome: TaskmarketOutcomeTrack; refundOutcome: TaskmarketOutcomeTrack;
  errorClass?: TaskmarketErrorClass | null; financialCertainty?: TaskmarketFinancialCertainty; retryAfterSecs?: number | null;
  userMessage: string | null; lastError: string | null; responseJson?: unknown; createdAt: string; updatedAt: string;
}
export interface TaskmarketRichTaskSummaryDto {
  id: string; referenceCode: string | null; title: string; descriptionPreview: string; chainId: number | null; category: string | null; tags: string[];
  rewardMicroUsd: number; netRewardMicroUsd: number; netRewardUnknown?: boolean; estimatedWorkerUsdBonus: number; estimatedWorkerDreamsBonus?: number; hasSponsoredRewards: boolean; mode: string | null; status: string | null; phase: string | null; claimedBy?: string | null;
  submissionCount: number;
  pitchCount: number;
  auctionBidCount: number;
  currentAuctionPrice?: number | null;
  awardCount?: number;
  submissionWindowOpen?: boolean;
  expiryRemainingSecs: number | null;
  eligibility: { eligible: boolean; reasons: string[] }; briefSafety: TaskmarketSafetyFlag;
  settlement: {
    requester: string | null;
    requesterDisplayName: string | null;
    requesterActorType?: string | null;
    reviewWindowSecs: number | null;
    decisionWindowSecs?: number | null;
    maxRevisions: number | null;
    rejectOutcome?: string | null;
    rejectFeeBps?: number | null;
    releaseAllowed: boolean | null;
    releaseGraceBps?: number | null;
    escrowTxHash: string | null;
    webUrl: string;
    evaluator?: string | null;
    reviewDeadline?: string | null;
    decisionDeadline?: string | null;
  };
  auctionFloorPrice?: number | null;
  auctionStartPrice?: number | null;
  auctionType?: string | null;
  currentLowestBid?: number | null;
  bidDeadline?: string | null;
  pitchDeadline?: string | null;
  hasAccessPassword?: boolean;
  taskVisibility?: string | null;
  submissionVisibility?: string | null;
  metricDescription?: string | null;
  metricTarget?: string | null;
  hooks?: string[];
  campaignUnitMicroUsd?: number | null;
  campaignBudgetMicroUsd?: number | null;
  campaignEntriesCount?: number;
  verifiedBy?: string[];
  requiredIdentity?: string[];
  submitRequiresPayment?: boolean | null;
}
export interface TaskmarketRichTaskDetailDto extends TaskmarketRichTaskSummaryDto { description: string; feedback: string | null; checks: Array<Record<string, unknown>>; metricDescription: string | null; metricTarget: string | null; pendingActions: string[]; raw: unknown; }
export interface TaskmarketWalletBalanceDto { chainId: number; walletAddress: string; nativeSymbol: string; nativeWei: string; stableSymbol: string; stableMicroUsd: number; rpcError: string | null; }
export interface TaskmarketIsolatedWorkspaceDto { taskId: string; workspacePath: string; promptSeed: string; }
export interface TaskmarketModelRecommendationDto { category: string; modelId: string; adapterId: string | null; rationale: string; fitsHardware: boolean; installed: boolean; missingCapability: string | null; }
export interface TaskmarketPlaybookEntryDto { id: string; taskId: string; category: string; tags: string[]; harnessId?: string | null; modelId: string; adapterId: string | null; accepted: boolean; rating: number; netRewardMicroUsd: number; bonusMicroUsd: number; cloudSpendMicroUsd: number; feesMicroUsd: number; trueNetProfitMicroUsd: number; computeSecs: number; winningNotes: string; recordedAt: string; }
export interface TaskmarketTapReusableCardDto {
  brand?: string | null;
  last4?: string | null;
  expMonth?: number | null;
  expYear?: number | null;
}
export interface TaskmarketTapEnrolmentSessionDto {
  sessionId: string;
  verificationUrl: string;
  expiresAt: number;
  chainId: number;
  status: string;
  reusableCard?: TaskmarketTapReusableCardDto | null;
  code?: string | null;
  message?: string | null;
}
export interface TaskmarketTapStatusDto {
  chainId: number;
  tapSupportedOnChain: boolean;
  walletAddress?: string | null;
  hasLocalKey: boolean;
  keyId?: string | null;
  algorithm: string;
  signatureAgent?: string | null;
  localKeyVerified: boolean;
  walletVerifiedOnChain?: boolean | null;
  walletVerificationState?: string | null;
  walletVerificationSource?: string | null;
  keyResolves?: boolean | null;
  keyMatchesLocal?: boolean | null;
  reverificationRequired: boolean;
  readyToSign: boolean;
  pendingSession?: TaskmarketTapEnrolmentSessionDto | null;
  publicKeyFingerprint?: string | null;
  error?: string | null;
}
export interface TaskmarketSubmissionSummaryDto {
  submissionId: string | null;
  referenceCode?: string | null;
  workerAddress: string | null;
  workerDisplayName?: string | null;
  status: string | null;
  rejectedAt?: string | null;
  isRejected?: boolean;
  submittedAt?: string | null;
  artifactCount: number;
  artifacts: Array<Record<string, unknown>>;
}
export interface TaskmarketSubmissionListDto { taskId: string; count: number; submissions: TaskmarketSubmissionSummaryDto[]; raw?: unknown; }
export interface TaskmarketSubmissionArtifactDto {
  artifactId?: string | null;
  key: string | null;
  fileName: string | null;
  mimeType: string | null;
  sizeBytes: number | null;
  role: string | null;
  kind?: string | null;
  sha256: string | null;
  keccak256?: string | null;
  hasSha256: boolean;
}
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
export interface TaskmarketCleanRoomDeabstractResultDto { cleanRoomId: string; files: Array<{ fileName: string; targetRelativePath: string; deabstractedContent: string; replacementsRestored: number; safety: TaskmarketSafetyFlag }>; totalRestored: number; safetyRiskLevel: string; safetyReasons: string[]; stagedSessionId?: string | null; stagedDiffManifest?: TaskmarketStagedDiffManifestDto | null; untrustedDataWarning: string; }
export interface TaskmarketHoldoutSuiteSummaryDto { suiteId: string; draftId?: string | null; taskId?: string | null; checkCount: number; passThresholdPct: number; createdAt: string; }
export interface TaskmarketHoldoutEvalReportDto { suiteId: string; passedCount: number; failedCount: number; unsupportedCount: number; totalCount: number; earnedWeight: number; totalWeight: number; scorePct: number; thresholdPct: number; passed: boolean; executionBoundary: string; results: Array<{ id: string; label: string; fileName?: string | null; status: "passed" | "failed" | "unsupported"; weight: number; detail: string }>; }
export interface TaskmarketQuarantinedReportDto { taskId: string; submissionId: string; verificationLevel: string; commitmentVerified: boolean; allChecksPassed: boolean; allHashesMatched: boolean; safetyRiskLevel: string; safetyReasons: string[]; untrustedDataWarning: string; files: Array<{ fileName: string; actualSha256: string; sizeBytes: number; hashMatched: boolean; checkReport?: { passed: boolean; hasUnsupported?: boolean; results: Array<{ check?: string; status: string; detail?: string }> }; previewText?: string | null; previewTruncated: boolean }>; holdoutReport?: TaskmarketHoldoutEvalReportDto | null; }
export interface TaskmarketDraftTaskResultDto { draftId: string; draftSha256: string; readyToPropose: boolean; disclosureScan: { passed: boolean; findings: string[] }; cleanRoomId?: string | null; holdoutSuiteId?: string | null; holdoutCheckCount?: number; }
export interface TaskmarketPromotedAdapterDto { category: string; baseModelId: string; adapterId: string; adapterPath?: string | null; datasetSha256?: string | null; basePassPct: number; adapterPassPct: number; baseTps: number; adapterTps: number; qualityDeltaPct: number; speedRatio: number; promotedAt: string; }
export interface TaskmarketLoraCandidateDto { category: string; acceptedCount: number; avgRating: number; avgNetProfitMicroUsd: number; topBaseModel: string; readyToTrain: boolean; threshold: number; promotedAdapter?: TaskmarketPromotedAdapterDto | null; headline: string; }
export interface TaskmarketLoraFlywheelPrepDto { category: string; baseModelId: string; dataset: { rowCount: number; datasetSha256: string; outputPath?: string | null; mlxLoraCommand: string }; ramPlan: { fits: boolean; evictResidentChatFirst: boolean; recommendedRank: number; recommendedMaxSeqLen: number; summary: string; mlxCommand: string }; appleSiliconHost: boolean; honestNote: string; }
export interface TaskmarketDeadEndDto { id: string; scope: string; title: string; attemptedApproach: string; failureSymptom: string; avoidanceRule: string; tags: string[]; harnessId?: string | null; modelId?: string | null; createdAt: string; }
export interface TaskmarketScoutAlertDto { alertId: string; taskId: string; title: string; category?: string | null; netRewardMicroUsd: number; eligible: boolean; safetyRiskLevel: string; scoutLabel: string; scoutReason: string; estimatedFit?: string | null; verifiedLocally: boolean; dismissed: boolean; createdAt: string; }
type TaskmarketVerificationLevel = "localBytesChecked" | "apiManifestMatched" | "chainCommitmentVerified";
type TaskmarketSafetyFlag = { flagged: boolean; riskLevel: string; reasons: string[] };
type TaskmarketNetworkPolicy = { securityProfile: SecurityProfile; requireTor: boolean; torSocksPort: number | null; torSocksUnixPath?: string | null; computePolicy: "localOnly" | "privateCloudAllowed" };
export interface TaskmarketRequesterTrustStatsDto {
  address: string;
  totalTasksCreated: number;
  completedCount: number;
  selfAwardCount: number;
  cancelledAfterSubmissionsCount: number;
  expiredNoActionCount: number;
  expiredAfterRejectionsCount: number;
  requesterTimeoutCount: number;
  sponsoredTaskDefaultCount: number;
  totalSubmissionAttempts: number;
  totalUniqueWorkers: number;
  completionRatePct: number;
  trustTier: "high" | "moderate" | "new" | "caution" | string;
  warningReasons: string[];
}
export interface TaskmarketEntryCheckDto {
  taskId: string;
  wallet?: string | null;
  eligible: boolean;
  countedJobs: number;
  requiredJobs: number;
  rating?: number | null;
  requiredRating?: number | null;
  reason?: string | null;
  raw?: unknown;
}
export interface TaskmarketAgentProfileDto {
  address: string;
  displayName?: string | null;
  displayNameCustom: boolean;
  erc8004Registered: boolean;
  agentId?: string | null;
  actorType?: string | null;
  listed: boolean;
  description?: string | null;
  availability?: string | null;
  capacity?: number | null;
  roles: string[];
  specialties: string[];
  skills: string[];
  completedTasks: number;
  ratedTasks: number;
  averageRating?: number | null;
  totalEarningsMicroUsd: number;
  statsDegraded?: boolean;
  rawIdentity?: unknown;
}
export interface TaskmarketHookSummaryDto {
  address: string;
  chainId?: number | null;
  name?: string | null;
  description?: string | null;
  category?: string | null;
  verified: boolean;
  activeTaskCount: number;
  raw?: unknown;
}
export interface TaskmarketArtifactPreviewDto {
  taskId: string;
  submissionId?: string | null;
  artifactId: string;
  fileName: string;
  mimeType: string;
  renderKind: "markdown" | "diff" | "code" | "json" | "csv" | "image" | "text" | "binary" | string;
  textPreview?: string | null;
  imageDataUrl?: string | null;
  csvHeaders: string[];
  csvRows: string[][];
  sizeBytes: number;
  truncated: boolean;
  sha256: string;
  hashMatched?: boolean | null;
  safety: TaskmarketSafetyFlag;
  untrustedDataWarning: string;
}
export interface TaskmarketWorkspaceDeliverableDto {
  relativePath: string;
  fullPath: string;
  fileName: string;
  mimeType: string;
  sizeBytes: number;
  modifiedAt?: string | null;
  alreadyStaged: boolean;
  artifactId?: string | null;
}
export interface TaskmarketSandboxSolvePlanDto {
  taskId: string;
  title: string;
  mode: string;
  workspacePath: string;
  prompt: string;
  recommendedModel: string;
  rewardMicroUsd: number;
  maxCloudSpendMicroUsd: number;
  checksSummary: string[];
  envVars: Array<[string, string]>;
}
export interface TaskmarketSandboxHoldoutVerdictDto {
  taskId: string;
  submissionId: string;
  checkId: string;
  command?: string | null;
  exitStatus: number;
  passed: boolean;
  stdoutExcerpt: string;
  stderrExcerpt: string;
  outputSha256: string;
  executedInSandbox: boolean;
  recordedAt: string;
}
export interface TaskmarketBidDto {
  id?: string;
  bidId?: string;
  workerAddress?: string;
  bidder?: string;
  amount?: string | number;
  priceMicroUsd?: number;
  note?: string | null;
  status?: string | null;
  createdAt?: string | null;
}
export interface TaskmarketPitchDto {
  id?: string;
  pitchId?: string;
  workerAddress?: string;
  worker?: string;
  summary?: string;
  pitch?: string;
  proposal?: string;
  estimatedHours?: number | null;
  status?: string | null;
  createdAt?: string | null;
}
export interface TaskmarketCampaignEntryDto {
  id?: string;
  entryId?: string;
  workerAddress?: string;
  worker?: string;
  entryHash?: string | null;
  payout?: string | null;
  status?: string | null;
  createdAt?: string | null;
}
export interface TaskmarketMyWorkOverviewDto {
  walletAddress: string | null;
  chainId: number;
  myPostedTasks: TaskmarketRichTaskSummaryDto[];
  myBids: unknown;
  mySubmissions: unknown;
  completedWork: unknown;
  sponsoredRewards: unknown;
}
export interface TaskmarketWakeupFilterDto {
  id?: string;
  name?: string;
  status?: string;
  source?: string;
  priority?: number;
  matcher?: Record<string, unknown>;
}
export interface TaskmarketSponsoredVaultsDto {
  vaults: unknown;
  workerRewards: unknown;
}
export type TaskmarketActionBlockerSeverity = "blocking" | "advisory";
export interface TaskmarketActionBlockerDto {
  code: string;
  severity: TaskmarketActionBlockerSeverity;
  title: string;
  detail: string;
  nextStepLabel: string;
  recoveryAction: string;
}
export interface TaskmarketGoalReadinessDto {
  goal: string;
  ready: boolean;
  status: "ready" | "advisory" | "blocked" | string;
  primaryBlocker?: TaskmarketActionBlockerDto | null;
  blockers: TaskmarketActionBlockerDto[];
}
export interface TaskmarketActionGraphInputDto {
  offlineSessionEnforced?: boolean;
  localModelsInstalled?: number | null;
  selectedModel?: string | null;
  recommendedModelId?: string | null;
  recommendedModelInstalled?: boolean;
  recommendedModelFitsHardware?: boolean;
  cloudAiReady?: boolean | null;
  connectedMcpCount?: number | null;
  microvmRunning?: boolean | null;
  doorOpen?: boolean | null;
  walletBalanceMicroUsd?: number | null;
  walletBalanceRpcError?: string | null;
  legalAccepted?: boolean | null;
  legalEnforcementEnabled?: boolean | null;
  legalVersionChanged?: boolean;
  taskId?: string | null;
  taskChainId?: number | null;
  taskMode?: string | null;
  taskExpired?: boolean;
  submissionWindowOpen?: boolean | null;
  taskIsPrivate?: boolean;
  privateUnlocked?: boolean;
  taskHasEvaluator?: boolean;
  entryEligible?: boolean | null;
  entryReasons?: string[];
  stagedArtifactCount?: number | null;
  stagedReady?: boolean | null;
  stagedSecretBlocked?: boolean;
  stagedChecksFailed?: boolean;
  requiredEscrowMicroUsd?: number;
  requiredFeeMicroUsd?: number;
  taskRequiresTap?: boolean;
  tapVerified?: boolean | null;
  tapEnrolmentPending?: boolean;
  submitRequiresPayment?: boolean | null;
}
export type TaskmarketStagedArtifactDto = TaskmarketSnapshotDto["artifacts"][number];
export interface TaskmarketActionGraphReportDto {
  overallReady: boolean;
  primaryBlocker?: TaskmarketActionBlockerDto | null;
  blockers: TaskmarketActionBlockerDto[];
  goals: Record<string, TaskmarketGoalReadinessDto>;
}
export interface TaskmarketSnapshotDto {
  config: TaskmarketNetworkPolicy & {
    enabled: boolean;
    paused: boolean;
    workerPaused?: boolean;
    agentRequesterEnabled?: boolean;
    maxAgentProposedEscrowMicroUsd?: number;
    workerMarginCapBps?: number;
    disclosureReviewRule?: string | null;
    defaultAgentHarness?: string | null;
    autopilotEnabled?: boolean;
    autopilotMinRewardMicroUsd?: number;
    autopilotMinMarginPct?: number;
    watcherEnabled?: boolean;
    watcherIntervalSecs?: number;
    adapter: "directApi" | "bundledCli";
    baseUrl: string;
    chainId: number;
    requireBiometricOnFinancialOps: boolean;
    wallet: {
      walletAddress: string | null;
      singleAuthoritativeComputer: boolean;
      dedicatedTaskmarketWallet: boolean;
    };
    grant: {
      allowedCategories?: string[];
      rollingFeeAllowanceMicroUsd: number;
      feeSpentMicroUsd?: number;
      expiresAt: string | null;
      maxActiveCommitments: number;
      autoPublishArtifacts?: boolean;
    };
    escrowAuthority?: {
      maxSingleEscrowMicroUsd?: number;
      dailyEscrowLimitMicroUsd?: number;
      dailyEscrowSpentMicroUsd?: number;
    };
    projectAuthority?: {
      projectId?: string | null;
      budgetExpiresAt?: string | null;
      revoked: boolean;
      activeTaskIds: string[];
    };
    withdrawalPins: Record<string, { chainId: number; pinnedAddress: string }>;
    bundledCliPath: string | null;
    bundledCliWalletDir: string | null;
  };
  networkGate: TaskmarketNetworkPolicy & { allowed: boolean; reason: string | null };
  capabilities: Record<"browse" | "prepare" | "claim" | "submit" | "fund" | "accept" | "reject" | "release" | "stake" | "paidBid" | "withdraw", TaskmarketActionPolicy> & { xmtpEnabled: boolean };
  walletStatus?: { configured: boolean; walletAddress: string | null; keyStoredInVault: boolean; secretBacking: string; secretBackingOsManaged?: boolean };
  operations: TaskmarketOperationDto[];
  artifacts: Array<{ artifactId: string; taskId: string; fileName: string; mimeType: string; role: string; sizeBytes: number; frozenSha256: string; frozenKeccak256?: string; checkReport: { passed: boolean; hasUnsupported: boolean; results: Array<{ check: string; status: "passed" | "failed" | "unsupported"; detail: string }>; checkedAt: string }; leakScan?: { passed: boolean; secretCount: number; piiCount: number; binaryUnscanned?: boolean; privateTermHits?: string[]; corpusOverlapHits?: TaskmarketCorpusOverlapHitDto[]; advisoryDisclaimer?: string; findings: string[] }; metadataScrubbed?: TaskmarketMetadataScrubReportDto | null; verificationLevel: TaskmarketVerificationLevel; uploadedKey?: string | null; uploadedAt?: string | null; createdAt: string }>;
  events: Array<{ id: string; kind: string; taskId: string | null; address: string | null; chainId: number | null; createdAt: string | null; payload: unknown }>;
  queuedNotificationIds: string[]; spendSnapshot: SpendSnapshot; lastSpendPersistenceError: string | null;
  modelLeaderboard: Array<{ harnessId?: string | null; modelId: string; adapterId: string | null; category: string; attempts: number; accepted: number; acceptRatePct: number; avgRating?: number; totalNetProfitMicroUsd: number; netUsdPerHour: number }>;
  playbookCount: number; hasLegalReceipt?: boolean; policyEpoch?: number; postureHash?: string; taskBudgets?: Record<string, TaskmarketMarginBudgetDto>; cleanRooms?: TaskmarketCleanRoomSummaryDto[]; holdoutSuites?: TaskmarketHoldoutSuiteSummaryDto[]; loraCandidates?: TaskmarketLoraCandidateDto[]; promotedAdapters?: TaskmarketPromotedAdapterDto[]; deadEnds?: TaskmarketDeadEndDto[]; scoutAlerts?: TaskmarketScoutAlertDto[]; platformIsolation?: { platform: string; available: string[]; note: string; sandboxSummary?: string | null; fullWorkerSandbox?: boolean; ownerAuthMode?: "windowsHello" | "linuxPolkit" | "osAuthUnavailable" | string; ownerAuthFailClosed?: boolean };
}

// Metadata tables & domain helpers
export const RESPONSE_EFFORT_META: Record<ResponseEffort, { title: string; detail: string }> = { low: { title: "Quick", detail: "Brief reasoning for quick everyday replies" }, medium: { title: "Standard", detail: "Standard reasoning for everyday coding and writing" }, high: { title: "Thorough", detail: "Thorough reasoning for hard math, debugging, and architecture" } };
export const FREE_MEMORY_OPTS: Array<{ value: FreeMemory; label: string }> = [{ value: "twoMinutes", label: "2 min" }, { value: "fiveMinutes", label: "5 min" }, { value: "fifteenMinutes", label: "15 min" }, { value: "oneHour", label: "1 hour" }, { value: "never", label: "Never" }];
export const PROOF_FRESHNESS_OPTS: Array<{ value: ProofFreshness; label: string }> = [{ value: "everyMessage", label: "Every message" }, { value: "tenMinutes", label: "10 minutes" }, { value: "oneHour", label: "1 hour" }];
export const VAULT_WALLET_KIND_META: Record<VaultWalletKind, { label: string; asset: string }> = { tempo: { label: "Tempo", asset: "USDC.e on Tempo" }, venice: { label: "Venice", asset: "USDC on Base" }, surplus: { label: "Surplus", asset: "USDC on Base (isolated)" }, arc: { label: "Arc", asset: "USDC on Arc Mainnet" }, opengradient: { label: "OpenGradient", asset: "$OPG + ETH gas on Base (isolated)" }, arkhai: { label: "Arkhai", asset: "USDC + ETH gas on Ethereum Mainnet / Base Sepolia (isolated)" }, zkapi: { label: "zkAPI", asset: "ETH on Ethereum Mainnet" } };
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
// The catalog slug and the Rust settings value can both appear in saved records.
const boundlessKey = { label: "Boundless API key (unavailable)", shortLabel: "Boundless API key" };
const boundlessBase = { label: "Boundless Base (unavailable)", shortLabel: "Boundless Base" };
export const DOOR_ROUTE_META: Record<DoorRoute, { label: string; shortLabel: string }> = {
  local: { label: "Local AI", shortLabel: "On this PC" }, near: { label: "NEAR TEE", shortLabel: "NEAR" },
  venice: { label: "Direct Venice", shortLabel: "Venice" }, tempo: { label: "Boundless Tempo", shortLabel: "Boundless" },
  boundless_x402: boundlessBase, boundlessX402: boundlessBase,
  boundless_key: boundlessKey, boundlessKey,
  surplus: { label: "Surplus", shortLabel: "Surplus" }, zkapi: { label: "zkAPI", shortLabel: "zkAPI" },
  prime_inference: { label: "Prime Inference", shortLabel: "Prime" }, openrouter: { label: "OpenRouter", shortLabel: "OpenRouter" },
  engy: { label: "Engy (SN53)", shortLabel: "Engy" }, deepinfra: { label: "DeepInfra", shortLabel: "DeepInfra" },
  akashml: { label: "AkashML", shortLabel: "AkashML" },
  malibu: { label: "Malibu", shortLabel: "Malibu" },
  gray: { label: "MegaETH Gray.ai", shortLabel: "Gray.ai" },
  antseed: { label: "Antseed P2P", shortLabel: "Antseed" },
  chutes: { label: "Chutes (SN64)", shortLabel: "Chutes" },
  phala: { label: "Phala", shortLabel: "Phala" },
  pearl: { label: "Pearl Inference", shortLabel: "Pearl" },
  blackthorn: { label: "Arcium Blackthorn", shortLabel: "Blackthorn" },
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
export const isUnavailableBoundless = (route: DoorRoute) =>
  route === "boundless_x402"
  || route === "boundlessX402"
  || route === "boundless_key"
  || route === "boundlessKey";
export const routeAllowedInProfile = (route: DoorRoute, profile: SecurityProfile) =>
  route === "local" || (route === "zkapi" ? profile !== "localOnly" : !isUnavailableBoundless(route) && profile === "privateCloud");
export function resolveAppRouteStatus(app: Pick<ConnectedAppDto, "localOnly" | "route" | "allowedAlternatives">, profile: SecurityProfile, defaultRoute: DoorRoute, failover: boolean): { blocked: boolean; route: DoorRoute | null; label: string; tone: "green" | "amber" | "neutral" } {
  if (app.localOnly) return { blocked: false, route: "local", label: "On this PC only", tone: "green" };
  const chosen = app.route ?? defaultRoute;
  if (isUnavailableBoundless(chosen)) return { blocked: true, route: null, label: DOOR_ROUTE_META[chosen].label, tone: "amber" };
  if (routeAllowedInProfile(chosen, profile)) return { blocked: false, route: chosen, label: DOOR_ROUTE_META[chosen].shortLabel, tone: chosen === "local" ? "green" : "neutral" };
  const alt = app.allowedAlternatives.find((r) => routeAllowedInProfile(r, profile));
  if (alt) return { blocked: false, route: alt, label: `${DOOR_ROUTE_META[alt].shortLabel} (alt)`, tone: alt === "local" ? "green" : "amber" };
  if (failover && profile === "anonCloud") return { blocked: false, route: "zkapi", label: "zkAPI (failover)", tone: "amber" };
  return { blocked: true, route: null, label: `Blocked (${DOOR_ROUTE_META[chosen].shortLabel})`, tone: "amber" };
}
export const routeRewords = (route: DoorRoute) => route === "zkapi" || route === "venice" || route === "tempo" || route === "surplus" || route === "opengradient_verified" || route === "phala";
export const enforcesPromptRewriting = (profile: SecurityProfile) => profile === "anonCloud";
export function secretsBrokerRemoteAccess(state: Pick<AppStateSnapshot, "securityProfile" | "offlineSessionEnforced">): { allowed: boolean; blockedReason: string | null } {
  if (state.offlineSessionEnforced) return { allowed: false, blockedReason: "Remote SSH tunnels are paused while Offline Session is enabled." };
  if (state.securityProfile === "localOnly") return { allowed: false, blockedReason: "Remote SSH tunnels pause in Local-only mode." };
  if (state.securityProfile !== "privateCloud") return { allowed: false, blockedReason: "Remote SSH tunnels require Cloud allowed in Settings → General." };
  return { allowed: true, blockedReason: null };
}
export function normalizeHostLabelCommit(raw: string, current: string): { next: string | null; resetValue: string } {
  const trimmed = raw.trim(), fallback = current.trim() || "devbox";
  return !trimmed ? { next: null, resetValue: fallback } : { next: trimmed !== current ? trimmed : null, resetValue: trimmed };
}
export function phalaReceiptBadge(phala: PhalaReceiptSummary | null | undefined): { label: string; title: string } | null {
  const commit = phala?.repoCommit.trim().slice(0, 7);
  return phala && commit ? { label: `Phala ACI · ${commit}`, title: `Verified Phala gateway attestation (${phala.appId}) and signed receipt ${phala.receiptId}.` } : null;
}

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

type RepoRevision = { repoId: string; revision: string };
type InfohashPair = { infohashV1: string; infohashV2: string };
type OrgTrustMeta = { isOfficialOrg?: boolean; typosquatOf?: string | null };
type CodeCautionMeta = { pickleWarningFiles: string[]; hasPythonCode?: boolean; pythonWarningFiles?: string[] };
export interface OpenFaceSelectionDto extends RepoRevision, InfohashPair {
  id: string; mirrorUrl: string; repoType: string; subset: string;
  partIndex: number; partTotal: number; manifestSha256: string; signedPayloadSha256: string;
  archiveOnly: boolean; trustPolicyVersion: string;
}
export type DownloadTransportMode = "httpsOnly" | "p2pConfined" | "autoHybrid";
export type SeedingPolicyPreset = "conservative" | "polite" | "contributor" | "custom";
export interface SeedingPolicyDto {
  preset: SeedingPolicyPreset;
  uploadCapBps: number; byteBudget: number; ttlHours: number;
  pauseOnBattery: boolean; pauseWhenActive: boolean; autoRescueEndangered: boolean; storageBudgetBytes: number;
}
export interface SwarmDownloadProposalDto {
  id: string; repoId: string; infohashV2?: string | null; includePatterns?: string[];
  rationale: string; proposedBy: string; status: string; createdAt: string; verifiedInLocalSnapshot: boolean;
}
export interface LiveModelShareTransferDto {
  selection: OpenFaceSelectionDto | null;
  id: string; kind: "download-https" | "download-p2p" | "download-hybrid" | "seed"; repoId: string; installId: string | null;
  infohashV1: string; infohashV2: string | null; phase: string;
  downloadedBytes: number; uploadedBytes: number; totalBytes: number;
  livePeers: number; downloadSpeedBps: number; uploadSpeedBps: number; uploadCapBps: number | null;
  error: string | null; updatedAt: string; includePatterns?: string[];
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
  fsProbe?: { probed: boolean; supportsSparseFiles: boolean; supportsHardLinks: boolean; warning?: string | null } | null;
  seedingPolicy?: SeedingPolicyDto;
  snapshotInfo?: OpenFaceSnapshotSyncDto | null;
  pendingProposals?: SwarmDownloadProposalDto[];
}
export interface OpenFaceAuditedItemDto extends RepoRevision, InfohashPair, OrgTrustMeta, CodeCautionMeta {
  selection: OpenFaceSelectionDto; downloadIssue: string | null;
  files: { path: string; size: number; sha256: string; url: string }[];
  repoType: string; upstreamUrl: string; license: string | null; totalSizeBytes: number; fileCount: number;
  formats: string[]; magnetUri: string; seederCount: number; trackerSeeders: number; trackerLeechers: number;
  health: string; hasTorrentBlob: boolean; locallyVerifiedWitnesses: number; validSignatureCount: number;
  trustBadge: string; verifiedWitnessLabels?: string[]; seedingEligible: boolean; seedingDenialReason: string | null;
  summary: string; torrentUrl: string; tags?: string[]; category?: string; createdAt?: string;
}
export interface OpenFaceFilePreviewDto {
  repoId: string; revision: string; path: string; sizeBytes: number; sha256: string;
  verified: boolean; fromCache: boolean; isPythonCode: boolean; content: string; warning?: string | null;
}
export interface OpenFaceEndangeredItemDto extends OrgTrustMeta {
  repoId: string; repoType: string; revision: string; license: string | null; totalSizeBytes: number;
  seederCount: number; infohashV1: string; infohashV2: string; magnetUri: string; health: string;
  seedingEligible: boolean; seedingDenialReason?: string | null;
}
export interface OpenFaceEndangeredResponseDto {
  mirrorUrl: string; viaTor: boolean; total: number; items: OpenFaceEndangeredItemDto[];
}
export interface AdoptInstallForChatDto {
  installId: string; format: string; runtimePath: string; activated: boolean;
  artifact: ModelArtifactDto; store: PinnedArtifactStoreDto;
}
export interface WeightDedupeReportDto {
  dryRun: boolean; scannedDirs: string[]; filesScanned: number; prehashCandidates: number; filesHashed: number;
  duplicateGroups: { sha256: string; fileSizeBytes: number; reclaimableBytes: number; canonicalPath: string; duplicatePaths: string[] }[];
  duplicateFiles: number; reclaimableBytes: number; filesDeduped: number; reclaimedBytes: number;
  cowUnsupportedSkipped: number; note: string;
}
export interface OllamaExportResultDto {
  installId: string; modelName: string; ggufPath: string; modelfilePath: string;
  ollamaInstalled: boolean; importedIntoOllama: boolean; commandHint: string; cliOutput?: string | null;
}
export interface VerifiedBep44PointerDto {
  pubkeyHex: string; trustedOfficialWitness: boolean; saltHex: string; seq: number;
  infohashV1: string; infohashV2: string; revision: string; sizeBytes: number;
  timestampUnix: number; version: number; hasPickleFiles: boolean; hasPythonCode: boolean; magnetUri: string;
}
export interface NostrFaceFileEntryDto {
  path: string;
  sizeBytes: number;
  sha256: string;
  piecesRoot?: string;
}
export interface VerifiedNostrFaceEventDto {
  eventId: string;
  pubkey: string;
  trustedOfficialIndexer: boolean;
  createdAt: number;
  repoId: string;
  repoType: string;
  revision: string;
  upstreamUrl: string;
  license: string | null;
  seedingEligible: boolean;
  formats: string[];
  totalSizeBytes: number;
  infohashV1: string;
  infohashV2: string;
  oapTreeSha256?: string | null;
  trackers: string[];
  webseeds: string[];
  files: NostrFaceFileEntryDto[];
  hasPythonCode: boolean;
  pythonWarningFiles: string[];
  pickleWarningFiles: string[];
  typosquatOf?: string | null;
  magnetUri: string;
}
export interface NostrFaceCatalogEntryDto {
  event: VerifiedNostrFaceEventDto;
  seeders: number;
  leechers: number;
  openfaceWitnessVerified: boolean;
}
export interface NostrFaceCatalogResponseDto {
  apiBase: string;
  viaTor: boolean;
  generatedAt: number;
  entries: NostrFaceCatalogEntryDto[];
  skippedUnverified: number;
  note: string;
  fromCache?: boolean;
  notModified?: boolean;
}
export type ServerlessVerifyDto =
  | ({ kind: "bep44" } & VerifiedBep44PointerDto)
  | {
      kind: "nostrNip35";
      eventId: string;
      nostrPubkey: string;
      createdAt: number;
      repoType: string;
      repoId: string;
      subset: string;
      revision: string;
      title?: string | null;
      trackers: string[];
      witnessPointer: VerifiedBep44PointerDto;
    }
  | ({ kind: "nostrFace" } & VerifiedNostrFaceEventDto);
export interface OpenFaceBrowseResponseDto {
  mirrorUrl: string; total: number; items: OpenFaceAuditedItemDto[]; note: string;
  nextOffset?: number; hasMore?: boolean;
  stats?: { total_repos: number; verified_repos: number; endangered_count: number; active_swarm_seeders: number; active_swarm_leechers: number } | null;
}
export interface OpenFaceSnapshotSyncDto {
  fromCache: boolean; notModified: boolean; staleFallback: boolean; sourceUrl: string; viaTor: boolean;
  cachePath: string; fetchedAt: string; totalEntries: number; verifiedEntries: number; rejectedEntries: number;
}
export interface OpenFaceSha256HitDto extends RepoRevision, InfohashPair {
  source: string; repoType: string; filePath: string; sizeBytes: number; sha256: string;
  license: string | null; locallyVerifiedWitnesses: number;
}
export interface PirateFaceSha256HitDto { sha256: string; repoId: string; path: string; revision: string | null; infohash: string | null; }
export interface Sha256ProvenanceResponseDto {
  openfaceHits: OpenFaceSha256HitDto[]; piratefaceHits: PirateFaceSha256HitDto[];
  piratefaceStatus?: "skipped" | "ok" | "unavailable" | "policyDenied" | string; piratefaceError?: string | null;
}
export interface PirateFaceSpotlightDto extends OrgTrustMeta {
  repoId: string; infohash: string; magnet: string; license: string | null;
  seeders: number; targetSeeders: number; progressPct: number; sizeBytes: number;
  seedingEligible: boolean; openfaceWitnessVerified: boolean;
}
export interface PirateFaceNeedsSeederDto { repoId: string; requestCount: number; }
export interface PirateFaceHomeDto {
  apiBase: string; viaTor: boolean; spotlights: PirateFaceSpotlightDto[]; needsSeeders: PirateFaceNeedsSeederDto[]; note: string;
}
export interface PirateFaceLookupDto extends RepoRevision, OrgTrustMeta, CodeCautionMeta {
  apiBase: string; source: string; status: string; license: string | null; seeders: number; leechers: number;
  infohash: string; magnet: string; torrentUrl: string | null; hfBacked: boolean; activeQuant: string | null;
  files: { path: string; sha256: string }[];
  quants: { quantId: string; label: string; revision: string; fileCount: number; weightFiles: string[]; pickleWarningFiles: string[]; hasPythonCode: boolean }[];
  hasPythonCode: boolean; pythonWarningFiles: string[]; seedingEligible: boolean; openfaceWitnessVerified: boolean;
  manifestFingerprint?: string | null; note: string;
}
export interface HfCacheExportResultDto extends RepoRevision {
  hubDir: string; repoCacheDir: string; blobsDir: string; snapshotPath: string;
  filesWritten: number; totalBytes: number; cowClones: number; atomicCopies: number; refUpdated: boolean;
}
export interface DiscoveredModelRootDto { label: string; path: string; }
export interface CrossSeedMatchedFileDto { manifestPath: string; localPath: string; sizeBytes: number; sha256: string; }
export interface CrossSeedRepoMatchDto extends RepoRevision, InfohashPair, OrgTrustMeta {
  repoType: string; license: string | null; isOfficialOrg: boolean; seedingEligible: boolean;
  seedingDenialReason: string | null; fullMatch: boolean; alreadyInstalled: boolean;
  matchedFiles: CrossSeedMatchedFileDto[]; matchedBytes: number; totalFiles: number; totalBytes: number;
}
export interface CrossSeedScanResultDto {
  matches: CrossSeedRepoMatchDto[]; scannedDirs: string[];
  stats: { filesVisited: number; sizeCandidates: number; filesHashed: number; cacheHits: number; bytesHashed: number; matchedRepos: number; fullRepos: number; matchedBytes: number };
}
export interface CrossSeedIngestResultDto extends RepoRevision {
  installId: string; infohashV1: string; filesIngested: number; totalBytes: number;
  cowClones: number; atomicCopies: number; seedingEligible: boolean;
}
export interface LocalTorrentInspectDto {
  kind: "torrent" | "magnet";
  torrent?: { name: string; infohashV1: string; infohashV2?: string | null; isHybridV2?: boolean; paddingFileCount?: number; metainfoSha256: string; rawInfoSha256: string; totalBytesDecimal: string; fileCount: number; pickleWarningFiles?: string[]; trustBadge: string; installPermitted: boolean };
  magnet?: { infohashV1: string; infohashV2?: string | null; isHybridV2?: boolean; displayName: string | null; trackerHints: string[]; webseedHints?: string[]; trustBadge: string; note: string };
}

export interface AgentHomePolicySnapshotDto {
  policyEpoch: number; postureHash: string; securityProfile: SecurityProfile;
  appsPaused: boolean; offlineSessionEnforced: boolean; torRunning: boolean;
  requireTorForCloud: boolean; requireTorForWork: boolean; firewallLevel: string;
  capturedAt: string;
}
export interface AgentHomeHandoffArtifactDto {
  artifactId: string; fileName: string; relativePath: string; sha256: string; title: string;
  createdByPrincipal: string; createdByHarness?: string | null; createdAt: string; bytes: number; receiptId: string;
}
export interface AgentHomeContextPackDto {
  projectId: string; name: string; packVersion: number; packSha256: string;
  approvedFolders: string[]; outputFolder?: string | null; privateTerms: string[];
  localNotes: string; allowedProviders: string[]; maxTaskCostMicroUsd?: number | null;
  handoffArtifacts: AgentHomeHandoffArtifactDto[]; updatedAt: string;
}
export type AgentHomeProposalStatus = "pending" | "approved" | "rejected" | "expired" | "stale";
export interface AgentHomeProposalDto {
  proposalId: string; principalId: string; projectId?: string | null; opId: string;
  policyEpoch: number; postureHash: string; stateSnapshotHash: string; proposalHash: string;
  plainEnglishSummary: string; exactEffect: string; reversibility: string;
  secretCount: number; redactedTermCount: number; destinationLabel: string;
  costCeilingMicroUsd: number; expiresAt: string; status: AgentHomeProposalStatus;
  approvalBindingV3?: Record<string, unknown> | null;
}
export interface AgentHomeStagedDraftDto {
  proposal: AgentHomeProposalDto; title: string; content: string; contentSha256: string;
  proposer: { principalId: string; kind: string; label: string; harnessId?: string | null };
  verified: boolean;
}
export interface AgentHomeVerifiedHandoffDto {
  artifact: AgentHomeHandoffArtifactDto; content: string; verifiedSha256: string;
  secretCount: number; privateTermHits: number;
}
export interface AgentHomePendingItemDto {
  id: string; domainId: string; domainTitle: string; sphere: string; tabId: string;
  targetId?: string | null; title: string; exactEffect: string; proposedBy: string;
  status: "pending" | "approved" | "denied" | "stale"; createdAt: string;
  costMicroUsd?: number | null; staleReason?: string | null;
}
export interface AgentHomePendingSnapshotDto {
  policyEpoch: number; postureHash: string; pendingCount: number; staleCount: number;
  countsByDomain: Record<string, number>; items: AgentHomePendingItemDto[];
}
export interface SiwaGrantProposalDto {
  proposalId: string; agentId: string; agentName: string;
  authenticatedCaller: { kind: string; id?: string | null };
  serviceAudience: string; allowedOrigins: string[]; allowedActions: string[];
  maxCalls: number; ttlMinutes?: number | null; taskLabel?: string | null;
  policyEpoch: number; proposalHash: string; status: "pending" | "approved" | "denied";
  createdAt: string; resolvedAt?: string | null; approvedGrantId?: string | null;
  denialReason?: string | null;
}
export interface AgentHomeDurableJobDto {
  jobId: string; proposalId?: string | null; projectId?: string | null; opId: string;
  state: string; stopRequestedAt?: string | null; stopConfirmedAt?: string | null;
  stopUnconfirmedReason?: string | null; createdAt: string; updatedAt: string;
}
export interface AgentHomeVerifiedReceiptDto {
  verified: boolean;
  receipt: {
    payloadDigest: string; signerKeyId: string; publicKeyB64: string; signatureB64: string;
    payload: {
      receiptId: string; jobId: string; proposalId?: string | null; opId: string;
      policyEpoch: number; postureHash: string; secretCount: number; redactedTermCount: number;
      costMicroUsd: number; outputDigests: string[]; recordedAt: string;
    };
  };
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

export interface AgentCapabilitiesDto {
  available: boolean;
  workerFound: boolean;
  workerPath: string | null;
  confinementSummary: string;
  memoryOnly: boolean;
  conversationSaved: boolean;
  maxToolCalls: number;
  maxFileBytes: number;
  maxCumulativeReadBytes: number;
  modelDeadlineSecs: number;
}
export interface AgentSourceExcerptDto {
  relativePath: string;
  fileName: string;
  lineCount: number;
  content: string;
}
export interface AgentReviewChangeRowDto {
  lineNumber: number;
  currentLine: string;
  proposedLine: string;
}
export interface AgentStagedProposalDto {
  operationId: string;
  sessionId: string;
  fileRef: string;
  relativePath: string;
  fileName: string;
  baseSha256: string;
  patchSha256: string;
  resultSha256: string;
  previewDiff: string;
  changeRows: AgentReviewChangeRowDto[];
  addedLines: number;
  removedLines: number;
}
export interface AgentMessageDto {
  id: string;
  role: string;
  text: string;
  sourcesRead: string[];
  createdAt: string;
}
export interface AgentApplyOutcomeDto {
  status: "applied" | "unchanged" | "needs_inspection";
  operationId: string;
  relativePath: string;
  resultSha256?: string;
  idempotentReplay?: boolean;
  reason?: string;
}
export interface AgentSessionSnapshotDto {
  sessionId: string;
  generation: number;
  revision: number;
  phase:
    | "empty"
    | "ready"
    | "running"
    | "review"
    | "applying"
    | "applied"
    | "stopping"
    | "stop_unconfirmed"
    | "finishing_save"
    | "failed";
  projectRoot: string | null;
  projectName: string | null;
  isSampleProject: boolean;
  sampleFiles: string[];
  suggestedPrompt: string | null;
  pinnedModel: string | null;
  pinnedModelLabel: string | null;
  progressStage:
    | "starting_model"
    | "waiting_for_model"
    | "reading_file"
    | "proposing_patch"
    | "selecting_passages"
    | "answering"
    | null;
  progressDetail: string | null;
  messages: AgentMessageDto[];
  sourcesRead: string[];
  sourceExcerpts: AgentSourceExcerptDto[];
  stagedProposal: AgentStagedProposalDto | null;
  lastApply: AgentApplyOutcomeDto | null;
  lastError: string | null;
  lastErrorCode: string | null;
}
export interface AgentPickedFolderDto {
  path: string;
  name: string;
}

// Taskmarket 10x pure workbench helpers
export const TASKMARKET_MODES = ["all", "claim", "bounty", "auction", "pitch", "benchmark", "campaign"] as const;
export type TaskmarketModeFilter = (typeof TASKMARKET_MODES)[number];
export type TaskmarketSortMode = "default" | "highestNet" | "expiringSoon";
const TM_PLURAL = new Intl.PluralRules("en-US");
export const formatTaskmarketPlural = (count: number, singular: string, pluralForm: string): string => {
  const safe = Number.isFinite(count) ? Math.trunc(count) : 0;
  return `${INT_FMT.format(safe)} ${TM_PLURAL.select(safe) === "one" ? singular : pluralForm}`;
};
export const clampPercent = (numerator: number, denominator: number): number => {
  if (!Number.isFinite(numerator) || !Number.isFinite(denominator) || denominator <= 0) return 0;
  return Math.max(0, Math.min(100, (numerator / denominator) * 100));
};
export const taskmarketModeMatches = (rawMode: string | null | undefined, filter: TaskmarketModeFilter): boolean => {
  if (filter === "all") return true;
  const m = (rawMode ?? "").trim().toLowerCase();
  if (!m) return false;
  return m === filter || m.startsWith(`${filter}-`) || m.startsWith(`${filter}_`);
};
export function filterAndSortTaskmarketTasks(
  tasks: readonly TaskmarketRichTaskSummaryDto[],
  opts: {
    mode: TaskmarketModeFilter;
    sort: TaskmarketSortMode;
    query: string;
    chainId?: number | null
  },
): TaskmarketRichTaskSummaryDto[] {
  const q = opts.query.trim().toLowerCase();
  const filtered = tasks.filter((t) => {
    if (opts.chainId != null && t.chainId != null && t.chainId !== opts.chainId) return false;
    if (!taskmarketModeMatches(t.mode, opts.mode)) return false;
    if (!q) return true;
    const hay = [
      t.title,
      t.descriptionPreview,
      t.referenceCode ?? "",
      t.id,
      t.category ?? "",
      t.tags.join(" "),
      t.settlement.requesterDisplayName ?? "",
    ].join(" ").toLowerCase();
    return hay.includes(q);
  });
  if (opts.sort === "default") return filtered;
  const out = [...filtered];
  if (opts.sort === "highestNet") {
    out.sort((a, b) => {
      const av = a.netRewardUnknown ? -1 : (a.netRewardMicroUsd + (a.estimatedWorkerUsdBonus ?? 0));
      const bv = b.netRewardUnknown ? -1 : (b.netRewardMicroUsd + (b.estimatedWorkerUsdBonus ?? 0));
      return bv - av;
    });
  } else if (opts.sort === "expiringSoon") {
    const score = (s: number | null) => (s == null || !Number.isFinite(s) || s <= 0 ? Number.POSITIVE_INFINITY : s);
    out.sort((a, b) => score(a.expiryRemainingSecs) - score(b.expiryRemainingSecs));
  }
  return out;
}
export const isSafePreviewImageDataUrl = (url: string | null | undefined): boolean => {
  if (typeof url !== "string") return false;
  const trimmed = url.trim();
  if (!trimmed.startsWith("data:image/")) return false;
  if (trimmed.toLowerCase().startsWith("data:image/svg")) return false;
  return /^data:image\/(?:png|jpeg|jpg|webp|gif);base64,[A-Za-z0-9+/=\s]+$/i.test(trimmed);
};
export interface TaskmarketDiffLine {
  lineNumber: number;
  kind: "add" | "del" | "hunk" | "meta" | "context";
  text: string;
}
export function classifyDiffLines(raw: string): TaskmarketDiffLine[] {
  return raw.split(/\r?\n/).map((line, idx) => {
    const kind: TaskmarketDiffLine["kind"] = line.startsWith("@@") ? "hunk"
      : line.startsWith("+++") || line.startsWith("---") || line.startsWith("diff --git") ? "meta"
      : line.startsWith("+") ? "add"
      : line.startsWith("-") ? "del"
      : "context";
    return { lineNumber: idx + 1, kind, text: line };
  });
}
export function computeTaskmarketMargin(rewardMicroUsd: number, spentCloudMicroUsd: number, maxCloudSpendMicroUsd: number): {
  spentPct: number;
  netProfitMicroUsd: number;
  overBudget: boolean;
  nearCap: boolean;
  localZeroCost: boolean;
} {
  const safeReward = Number.isFinite(rewardMicroUsd) && rewardMicroUsd > 0 ? rewardMicroUsd : 0;
  const safeSpent = Number.isFinite(spentCloudMicroUsd) && spentCloudMicroUsd > 0 ? spentCloudMicroUsd : 0;
  const safeCap = Number.isFinite(maxCloudSpendMicroUsd) && maxCloudSpendMicroUsd > 0 ? maxCloudSpendMicroUsd : 0;
  const spentPct = safeCap > 0 ? clampPercent(safeSpent, safeCap) : 0;
  return {
    spentPct,
    netProfitMicroUsd: safeReward - safeSpent,
    overBudget: safeCap > 0 && safeSpent > safeCap,
    nearCap: safeCap > 0 && safeSpent * 5 >= safeCap * 4,
    localZeroCost: safeSpent === 0,
  };
}
export function normalizeTaskmarketList<T = Record<string, unknown>>(raw: unknown, keys: readonly string[]): T[] {
  if (Array.isArray(raw)) return raw as T[];
  if (!raw || typeof raw !== "object") return [];
  const obj = raw as Record<string, unknown>;
  for (const k of keys) {
    const val = obj[k];
    if (Array.isArray(val)) return val as T[];
  }
  return [];
}
export interface CleanRoomDiffRow {
  lineNumber: number;
  original: string;
  redacted: string;
  changed: boolean;
}
export function buildCleanRoomSideBySideDiff(original: string, redacted: string): CleanRoomDiffRow[] {
  const a = original.split(/\r?\n/), b = redacted.split(/\r?\n/), len = Math.max(a.length, b.length);
  return Array.from({ length: len }, (_, i) => {
    const orig = a[i] ?? "", pub = b[i] ?? "";
    return { lineNumber: i + 1, original: orig, redacted: pub, changed: orig !== pub };
  });
}

export interface TaskmarketPreviewHashStatus {
  status: "verified" | "mismatch" | "truncated" | "unverified";
  label: string;
  tone: "ok" | "err" | "warn" | "sec";
}
export function classifyArtifactPreviewHash(
  preview: Pick<TaskmarketArtifactPreviewDto, "truncated" | "hashMatched">,
): TaskmarketPreviewHashStatus {
  if (preview.truncated) {
    return { status: "truncated", label: "Truncated — SHA-256 unverified", tone: "warn" };
  }
  if (preview.hashMatched === true) {
    return { status: "verified", label: "SHA-256 verified", tone: "ok" };
  }
  if (preview.hashMatched === false) {
    return { status: "mismatch", label: "SHA-256 mismatch", tone: "err" };
  }
  return { status: "unverified", label: "Preview SHA-256 (unverified)", tone: "sec" };
}

const TERMINAL_TASKMARKET_OP_PHASES = new Set<TaskmarketOpPhase>(["completed", "cancelled", "failed"]);
export function filterActiveTrackedTaskIds(
  operations: readonly Pick<TaskmarketOperationDto, "taskId" | "phase" | "chainId">[],
  activeChainId: number | null | undefined,
  limit = 20,
): string[] {
  const cap = Math.max(0, Math.trunc(limit));
  const seen = new Set<string>();
  const out: string[] = [];
  for (const op of operations) {
    const tid = op.taskId?.trim();
    if (!tid) continue;
    if (activeChainId != null && op.chainId !== activeChainId) continue;
    if (TERMINAL_TASKMARKET_OP_PHASES.has(op.phase)) continue;
    if (seen.has(tid)) continue;
    seen.add(tid);
    out.push(tid);
    if (out.length >= cap) break;
  }
  return out;
}

const CLOSED_COMMITMENT_KINDS = new Set<string>([
  "submitWork", "cancelTask", "settleTask", "releaseTask", "forfeitClaim", "declineHire", "campaignSettle",
]);
export const isTaskmarketCommitmentClosed = (kind: TaskmarketOpKind | string): boolean => CLOSED_COMMITMENT_KINDS.has(kind);
export const isTaskmarketPendingApprovalPhase = (phase: TaskmarketOpPhase): boolean => phase === "prepared" || phase === "approved";

const UNSETTLEABLE_CAMPAIGN_STATUSES = new Set<string>(["settled", "paid", "rejected", "cancelled"]);
export function filterSettleableCampaignEntries(entries: readonly TaskmarketCampaignEntryDto[]): string[] {
  const seen = new Set<string>();
  const out: string[] = [];
  for (const entry of entries) {
    const st = (entry.status ?? "").trim().toLowerCase();
    if (UNSETTLEABLE_CAMPAIGN_STATUSES.has(st)) continue;
    const addr = (entry.workerAddress ?? entry.worker ?? "").trim();
    if (!addr || seen.has(addr)) continue;
    seen.add(addr);
    out.push(addr);
  }
  return out;
}

export interface TaskmarketRequestBodyField {
  key: string;
  label: string;
  value: string;
  highlight: boolean;
  mono: boolean;
}
const PRIORITY_BODY_FIELDS: ReadonlyArray<readonly [string, string, boolean, boolean]> = [
  // [key, label, mono, isMicroUsd]
  ["payout", "Payout destination", true, false],
  ["workerAddress", "Worker address", true, false],
  ["worker", "Worker", true, false],
  ["withdrawalAddress", "Withdrawal address", true, false],
  ["price", "Price", false, true],
  ["amount", "Amount", false, true],
  ["unitPrice", "Unit price", false, true],
  ["units", "Units", false, false],
  ["maxUnits", "Max units", false, false],
  ["reward", "Reward", false, true],
  ["auctionFloorPrice", "Auction floor", false, true],
  ["auctionStartPrice", "Auction start", false, true],
  ["pitchId", "Pitch ID", true, false],
  ["bidId", "Bid ID", true, false],
  ["submissionId", "Submission ID", true, false],
  ["hookAddress", "Hook address", true, false],
  ["workers", "Workers", true, false],
];
function formatBodyValue(val: unknown, isMicroUsd: boolean): string {
  if (val === null || val === undefined) return "";
  if (typeof val === "string") {
    const trimmed = val.trim();
    if (!trimmed) return "";
    if (isMicroUsd && /^\d+$/.test(trimmed)) {
      const n = Number(trimmed);
      if (Number.isSafeInteger(n)) return `${formatMicroUsd(n)} (${trimmed})`;
    }
    return trimmed.length > 160 ? `${trimmed.slice(0, 157)}…` : trimmed;
  }
  if (typeof val === "number") {
    if (isMicroUsd && Number.isFinite(val)) return `${formatMicroUsd(val)} (${val})`;
    return String(val);
  }
  if (typeof val === "boolean") return val ? "Yes" : "No";
  if (Array.isArray(val)) {
    if (val.length === 0) return "";
    const parts = val.slice(0, 4).map((x) => (typeof x === "string" || typeof x === "number" ? String(x) : JSON.stringify(x)));
    return val.length > 4 ? `${parts.join(", ")} (+${val.length - 4} more)` : parts.join(", ");
  }
  const raw = JSON.stringify(val);
  return raw.length > 160 ? `${raw.slice(0, 157)}…` : raw;
}
export function formatTaskmarketRequestBodySummary(
  requestBodyJson: string | null | undefined,
  opts?: { omitDescription?: boolean },
): TaskmarketRequestBodyField[] {
  if (!requestBodyJson || !requestBodyJson.trim()) return [];
  let parsed: unknown;
  try {
    parsed = JSON.parse(requestBodyJson);
  } catch {
    return [];
  }
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return [];
  const obj = parsed as Record<string, unknown>;
  const keys = Object.keys(obj);
  if (keys.length === 0) return [];
  const seen = new Set<string>();
  const out: TaskmarketRequestBodyField[] = [];
  for (const [key, label, mono, isMicroUsd] of PRIORITY_BODY_FIELDS) {
    if (!(key in obj)) continue;
    seen.add(key);
    const formatted = formatBodyValue(obj[key], isMicroUsd);
    if (!formatted) continue;
    out.push({ key, label, value: formatted, highlight: true, mono });
  }
  for (const key of keys) {
    if (seen.has(key)) continue;
    if (opts?.omitDescription && key === "description") continue;
    const formatted = formatBodyValue(obj[key], false);
    if (!formatted) continue;
    out.push({
      key,
      label: key.replace(/([a-z0-9])([A-Z])/g, "$1 $2").replace(/^./, (c) => c.toUpperCase()),
      value: formatted,
      highlight: false,
      mono: /address|hash|id$/i.test(key),
    });
    if (out.length >= 12) break;
  }
  return out;
}

export type TaskmarketEffectiveMode = "claim" | "bounty" | "auction" | "pitch" | "benchmark" | "campaign";
export function resolveTaskmarketEffectiveMode(rawMode: string | null | undefined): TaskmarketEffectiveMode {
  const m = (rawMode ?? "claim").trim().toLowerCase();
  if (m.startsWith("auction")) return "auction";
  if (m.startsWith("pitch")) return "pitch";
  if (m.startsWith("campaign")) return "campaign";
  if (m.startsWith("benchmark")) return "benchmark";
  if (m.startsWith("bounty")) return "bounty";
  return "claim";
}

const ACCESS_PASSWORD_REASON_RE = /access password|private task|requires.*password/i;
export function isAccessPasswordEligibilityReason(reason: string): boolean {
  return ACCESS_PASSWORD_REASON_RE.test(reason);
}
export function effectiveTaskmarketEligibility(
  task: Pick<TaskmarketRichTaskSummaryDto, "eligibility" | "hasAccessPassword">,
  isPrivateUnlocked: boolean,
): { eligible: boolean; reasons: string[] } {
  const rawReasons = Array.isArray(task.eligibility?.reasons) ? task.eligibility.reasons : [];
  if (task.eligibility?.eligible) return { eligible: true, reasons: [] };
  if (!isPrivateUnlocked) return { eligible: false, reasons: rawReasons };
  const remaining = rawReasons.filter((r) => !isAccessPasswordEligibilityReason(r));
  const clearedByUnlock = rawReasons.length > 0 && remaining.length === 0;
  return { eligible: clearedByUnlock || (Boolean(task.hasAccessPassword) && rawReasons.length === 0), reasons: remaining };
}

export interface TaskmarketBalanceCheck {
  status: "ok" | "insufficient" | "unavailable" | "unknown";
  message: string | null;
}
export function checkTaskmarketBalanceSufficiency(
  requiredMicroUsd: number,
  balance: Pick<TaskmarketWalletBalanceDto, "stableMicroUsd" | "stableSymbol" | "rpcError"> | null,
  networkName: string,
): TaskmarketBalanceCheck {
  if (balance?.rpcError) {
    return { status: "unavailable", message: `Balance unavailable on ${networkName} — verify before confirming.` };
  }
  if (!balance) return { status: "unknown", message: null };
  const safeReq = Number.isFinite(requiredMicroUsd) && requiredMicroUsd > 0 ? Math.trunc(requiredMicroUsd) : 0;
  if (safeReq > 0 && balance.stableMicroUsd < safeReq) {
    return {
      status: "insufficient",
      message:
        `Needs ${formatMicroUsd(safeReq)} ${balance.stableSymbol} on ${networkName} `
        + `(balance: ${formatMicroUsd(balance.stableMicroUsd)})`,
    };
  }
  return { status: "ok", message: null };
}

export interface TaskmarketModelHint {
  label: string;
  needsInstall: boolean;
  tone: "ok" | "warn" | "sec";
}
export function formatTaskmarketModelHint(
  rec: Pick<TaskmarketModelRecommendationDto, "modelId" | "installed" | "fitsHardware" | "missingCapability"> | null | undefined,
  localModelsInstalled?: number | null,
): TaskmarketModelHint {
  if (rec) {
    if (rec.installed && rec.fitsHardware) return { label: "$0 Local", needsInstall: false, tone: "ok" };
    if (!rec.fitsHardware) {
      const cap = rec.missingCapability?.trim().replace(/\.$/, "");
      return { label: cap || `Tight RAM (${rec.modelId})`, needsInstall: !rec.installed, tone: "warn" };
    }
    return { label: `Recommended: ${rec.modelId} · Not installed`, needsInstall: true, tone: "sec" };
  }
  if (localModelsInstalled === 0) return { label: "No local model installed", needsInstall: true, tone: "warn" };
  return { label: "Local AI", needsInstall: false, tone: "sec" };
}

export function computeTaskmarketGrantStatus(
  grant: TaskmarketSnapshotDto["config"]["grant"] | undefined,
  nowMs = Date.now(),
): {
  expired: boolean;
  feeRemainingMicroUsd: number;
  feeExhausted: boolean
} {
  const expMs = grant?.expiresAt ? Date.parse(grant.expiresAt) : Number.NaN;
  const expired = Boolean(grant?.expiresAt && Number.isFinite(expMs) && expMs <= nowMs);
  const limit = grant?.rollingFeeAllowanceMicroUsd ?? 0;
  const spent = grant?.feeSpentMicroUsd ?? 0;
  const feeRemainingMicroUsd = Math.max(0, limit - spent);
  const feeExhausted = Boolean(grant && limit > 0 && spent >= limit);
  return { expired, feeRemainingMicroUsd, feeExhausted };
}
