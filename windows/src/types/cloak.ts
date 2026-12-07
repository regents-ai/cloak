// TypeScript DTOs mirroring `windows/src-tauri/src/contract.rs` and
// `docs/windows-plan.md` Section 3 verbatim (`camelCase` JSON).

export type SecurityProfile = "localOnly" | "anonCloud" | "privateCloud";
export type FirewallPreset = "standard" | "strict" | "paranoid";
export type FirewallLevel = "standard" | "strict" | "paranoid" | "custom";
export type FirewallRewriteMode = "review" | "automatic" | "off";
export type DoorRoute = "local" | "near" | "venice" | "tempo" | "surplus" | "zkapi";
export type TripwireDecision = "block" | "scrubAndSend" | "rerouteLocal";

export interface FirewallSettingsSnapshot {
  securityProfile: SecurityProfile;
  blockSecrets: boolean;
  tripwireHud: boolean;
  maskEntities: boolean;
  neuralPiiFailurePolicyIsBlock: boolean;
  spendGuardEnabled: boolean;
  rewriteMode: FirewallRewriteMode;
  tokenTor: boolean;
  nearTor: boolean;
  nearRequireSignature: boolean;
  cover: boolean;
  clipboardSecretGuard: boolean;
  boundlessAttribution: boolean;
}

export interface FirewallRulePatch {
  blockSecrets?: boolean;
  tripwireHud?: boolean;
  maskEntities?: boolean;
  neuralPii?: boolean;
  neuralPiiFailurePolicyIsBlock?: boolean;
  spendGuardEnabled?: boolean;
  rewriteMode?: FirewallRewriteMode;
  tokenTor?: boolean;
  nearTor?: boolean;
  nearRequireSignature?: boolean;
  cover?: boolean;
  clipboardSecretGuard?: boolean;
  boundlessAttribution?: boolean;
  privateWords?: string;
}

/** Lifecycle status of the optional on-device NewmeanPII Smart masking model (`row 42`). */
export type NeuralPiiStatus =
  | { state: "notDownloaded" }
  | { state: "installed" }
  | { state: "downloading" }
  | { state: "loading" }
  | { state: "ready" }
  | { state: "failed"; message: string };

export interface NeuralPiiStatusSnapshot {
  status: NeuralPiiStatus;
  totalBytes: number;
  formattedSize: string;
  modelVersion: string;
  isInstalledOnDisk: boolean;
  isLoaded: boolean;
  buildInfo: string | null;
}

/** Lifecycle status of the optional offline Supertonic 3 ONNX read-aloud voice (`row 36`). */
export type OfflineVoiceState =
  | "notDownloaded"
  | "downloading"
  | "paused"
  | "installed"
  | "failed";

export interface OfflineVoiceStatusDto {
  state: OfflineVoiceState;
  downloadedBytes: number;
  totalBytes: number;
  currentFile: string | null;
  error: string | null;
  modelId: string;
  revision: string;
  voiceName: string;
  loaded: boolean;
}

export interface SpendPolicyDto {
  enabled: boolean;
  dailyLimitMicroUsd: number;
  monthlyLimitMicroUsd: number | null;
  perCallLimitMicroUsd: number;
  allowedNetworks: string[];
}

export interface SpendPolicyPatch {
  enabled?: boolean;
  dailyLimitMicroUsd?: number;
  monthlyLimitMicroUsd?: number;
  clearMonthlyLimit?: boolean;
  perCallLimitMicroUsd?: number;
  allowedNetworks?: string[];
}

export interface SpendReceiptDto {
  id: string;
  timestamp: string;
  service: string;
  provider?: string;
  network: string;
  asset: string;
  fundingKind?: "walletPayment" | "accountCredit";
  costSource?: "reported" | "estimated" | "unknown";
  leavesThisPc: string;
  authorizedMaxMicroUsd: number;
  actualChargeMicroUsd: number | null;
  diemCreditsMicroUsd?: number | null;
  usdCreditsMicroUsd?: number | null;
  railLabel?: string;
  usageDetailSummary?: string | null;
  status: string;
}

export interface CloudSpendProviderBreakdownDto {
  providerId: string;
  providerName: string;
  requestCount: number;
  reportedCount: number;
  estimatedCount: number;
  unresolvedCount: number;
  diemMicroUsd: number;
  accountCreditUsdMicroUsd: number;
  walletStablecoinMicroUsd: number;
  totalComputeMicroUsd: number;
  shareOfCompute: number;
}

export interface CloudSpendSummaryDto {
  timeframe: string;
  providerFilter: string;
  generatedAt: string;
  totalRequests: number;
  reportedCount: number;
  estimatedCount: number;
  unresolvedCount: number;
  diemCreditsMicroUsd: number;
  accountCreditsUsdMicroUsd: number;
  walletStablecoinMicroUsd: number;
  totalComputeMicroUsd: number;
  providerBreakdowns: CloudSpendProviderBreakdownDto[];
}

export interface CloudSpendExportResultDto {
  fileName: string;
  entryCount: number;
  format: "csv" | "json";
}

export interface SpendSnapshot {
  spentTodayMicroUsd: number;
  reservedMicroUsd: number;
  spentThisMonthMicroUsd: number;
  reservedThisMonthMicroUsd: number;
  corruptLedgerReason: string | null;
  quarantinedFile: string | null;
  recentReceipts: SpendReceiptDto[];
}

export type ProjectRoutePreference = "keepCurrent" | "local" | "near" | "venice" | "tempo" | "surplus" | "zkapi";

export interface ProjectProfileDto {
  id: string;
  name: string;
  approvedFolders: string[];
  privateTerms: string;
  route: ProjectRoutePreference;
  doorModelOverride: string;
  localNotes: string;
  createdAt: string;
  updatedAt: string;
}

export interface ProjectProfileInputDto {
  id?: string | null;
  name: string;
  approvedFolders: string[];
  privateTerms: string;
  route: ProjectRoutePreference;
  doorModelOverride: string;
  localNotes: string;
}

/** Why the door for connected apps could not open (the Mac's `Door.Refusal`). */
export type DoorRefusal = { kind: "portTaken"; port: number } | { kind: "address" };

/** How the door for connected apps stands (the Mac's `Door.State`). */
export type DoorState =
  | { state: "closed" }
  | { state: "open"; port: number }
  | { state: "refused"; refusal: DoorRefusal };

export interface AppStateSnapshot {
  securityProfile: SecurityProfile;
  firewallLevel: FirewallLevel;
  firewallSnapshot: FirewallSettingsSnapshot;
  firewallCustomHighlights: string[];
  /** The port chosen for the door, which it listens on while open. */
  doorPort: number;
  door: DoorState;
  doorPaused: boolean;
  defaultRoute: DoorRoute;
  defaultModel: string;
  /** The server on this PC the person chose for Local AI, or null for Cloak's built-in model. */
  localServerUrl: string | null;
  /** The model every connected app is given when its own rules name none; empty is Auto. */
  doorModel: string;
  smartAutoFailover: boolean;
  /** The model last picked in Chat for each cloud provider. */
  chatModels: Partial<Record<Exclude<DoorRoute, "local">, string>>;
  privateWords: string;
  localVoiceAutoSpeak: boolean;
  /** Use the downloaded offline Supertonic 3 neural voice for read-aloud (`row 36`). */
  localUseDownloadedVoice?: boolean;
  /** On-device Smart masking (`NewmeanPII`, `row 42`). */
  neuralPii?: boolean;
  /** How long local models that read it think before answering. */
  responseEffort: ResponseEffort;
  /** The welcome tour has been shown once. */
  welcomed: boolean;
  /** The 3-step Coding-Agent Protection Quickstart has been completed once. */
  completedCodingAgentQuickstart: boolean;
  /** Venice's Anonymous models are listed beside its Private and TEE ones. */
  veniceAllTiers: boolean;
  /** How a new Venice chat is paid. */
  venicePays: VenicePays;
  /** How long a passed NEAR hardware check is used again. */
  proofFreshness: ProofFreshness;
  /** How long the built-in model may go unused before it leaves memory. */
  freeMemory: FreeMemory;
  /** The Quick Bar's shortcut, as "Alt+Space", or none. */
  quickBarShortcut: string | null;
  /** Why the shortcut last chosen is not the one working, naming what still is. */
  quickBarRefusal: string | null;
  /** Cloak looks for a Windows update once a day and offers it. */
  checkUpdatesAutomatically: boolean;
  /** The version the last automatic check found, waiting to be installed. */
  updateAvailable: string | null;
  /** A built-in model that has an Unfiltered adapter starts with it. */
  unfilteredLocal: boolean;
  /** Saved project profiles & active project id (`ProjectProfile.swift`, row 25). */
  projectProfiles: ProjectProfileDto[];
  activeProjectId: string | null;
  /** Opt-in NEAR AI Gateway trace export (`NearTraces.swift`, row 26). */
  nearShareTraces: boolean;
  /** Local-only AI context flags (`LocalContext.swift`, rows 57 & 58). */
  localUseMemory: boolean;
  localSyncHermesMemory: boolean;
  localShareMachineInfo: boolean;
  /** Local Wallet Terms of Service acceptance (`WalletTermsGate.swift`, row 69). */
  walletTermsAccepted: boolean;
  walletTermsAcceptedAt: string | null;
  spendSnapshot: SpendSnapshot;
  spendPolicy: SpendPolicyDto;
  platform: "windows" | "macos" | "linux";
  /** The person opted into withdrawing the zkAPI deposit 3 days before it expires (row 130). */
  autoWithdrawBeforeExpiry: boolean;
  /** Surplus Intelligence routing & payment preferences (macOS 0.7.x parity). */
  surplusPrivacyLevel?: SurplusPrivacyLevel;
  surplusRequireZdr?: boolean;
  surplusTrustedOnly?: boolean;
  surplusRouteObjective?: SurplusRouteObjective;
  surplusMinDiscountPct?: number | null;
  surplusProviderPin?: string | null;
  surplusMaxTurnMicroUSD?: number;
  surplusPreferPermit2Upto?: boolean;
  surplusUncertainPayment?: SurplusPaymentGuard | null;
  veniceUncertainTopUp?: VeniceTopUpGuard | null;
  /** Inject approved Portable AI Profile categories into Local AI chats only (never cloud). */
  localUseAiProfile?: boolean;
  /** Highest-priority credit glance for the tray header. */
  trayCreditGlance?: CloudCreditGlance | null;
}

export interface DetectedCodingTool {
  id: string;
  name: string;
  path: string;
  wired: boolean;
  wsl: boolean;
}

export interface WireOutcome {
  toolId: string;
  toolName: string;
  mode: string;
  configPath: string;
  summary: string;
  launchHint: string | null;
}

export interface DoorConnectionCheck {
  ok: boolean;
  statusCode: number;
  latencyMs: number;
  summary: string;
}

export interface ConnectedAppDto {
  id: string;
  name: string;
  keyPrefix: string;
  route: DoorRoute | null;
  effectiveRoute: DoorRoute;
  localOnly: boolean;
  modelOverride: string | null;
  allowedAlternatives: DoorRoute[];
  paused: boolean;
  pinned: boolean;
  spentTodayMicroUsd: number;
  reservedTodayMicroUsd: number;
  spentThisMonthMicroUsd: number;
  reservedThisMonthMicroUsd: number;
  /** The app's own limits; null follows the global spending limits. */
  dailyLimitMicroUsd: number | null;
  monthlyLimitMicroUsd: number | null;
  perRequestLimitMicroUsd: number | null;
  projectId?: string | null;
  createdAt: string;
}

/** A pinned app's private cloud, worked out as the tray menu's row for it (command 220). */
export type PinnedAppCloud =
  | { kind: "chooseProvider"; providers: DoorRoute[] }
  | { kind: "switch"; enabled: boolean; canSwitch: boolean; detail: string };

/** An app pinned to the tray, as the tray panel shows it (command 220). */
export interface PinnedAppDto {
  id: string;
  name: string;
  cloud: PinnedAppCloud;
}

/** One connected app's rules as its rules dialog saves them. */
export interface AppRulesDto {
  /** Sent only when the dialog's switch was changed. */
  localOnly: boolean | null;
  route: DoorRoute | null;
  modelOverride: string;
  allowedAlternatives: DoorRoute[];
  dailyLimitMicroUsd: number | null;
  monthlyLimitMicroUsd: number | null;
  perRequestLimitMicroUsd: number | null;
  projectId?: string | null;
  paused: boolean;
}

export interface CreatedAppResponse {
  app: ConnectedAppDto;
  oneTimeApiKey: string;
}

export interface ActivityEntryDto {
  id: string;
  timestamp: string;
  appName: string;
  route: DoorRoute;
  model: string;
  status: "allowed" | "scrubbed" | "blocked" | string;
  secretsBlocked: number;
  entitiesMasked: number;
  secretKinds: string[];
  costMicroUsd: number;
  summary: string;
  destinationHost: string;
  privacyMode: string;
  signatureStatus: string | null;
  redactedWirePreview: string;
}

export interface ScrubPreviewResult {
  scrubbed: string;
  secretCount: number;
  secretKinds: string[];
  entityCount: number;
}

/** `audio` and `video` carry a recording's transcript, a video's from its sound track. */
export type ChatAttachmentKind = "text" | "pdf" | "document" | "image" | "audio" | "video";

/** A file, image or recording attached to a Chat message, read strictly on this PC. Its contents go only to a Local AI chat. */
export interface ChatAttachment {
  name: string;
  text: string;
  /** Only the first part of the file is kept. */
  truncated: boolean;
  kind?: ChatAttachmentKind;
  /** Optional metadata detail (e.g. "3 pages", "640×480", "DOCX"). */
  detail?: string | null;
  /** In-memory base64 payload for local vision models only (never persisted to SQLite). */
  imageDataBase64?: string | null;
  /** Verified MIME type for local vision models (e.g. "image/png"). */
  imageMimeType?: string | null;
}

export interface ChatHistoryMessage {
  role: "user" | "assistant";
  content: string;
  /** On a message of yours reworded on this PC, the text sent in its place. */
  reworded: string | null;
  /** The files attached to it whose text Cloak still holds. */
  attachments: ChatAttachment[];
}

/** Which wording of its new message a turn sends (plan row 19); the back end checks it before anything leaves. */
export type TurnWording =
  /** As written, to a route that never rewords or with Never reword on. */
  | { kind: "asWritten" }
  /** As written, because the person pressed Send Original Text for this turn. */
  | { kind: "original" }
  /** Reworded on this PC; this text is sent in place of the prompt. */
  | { kind: "reworded"; text: string };

export interface ChatTurnRequest {
  /** Made here; the turn's one id, on its outgoing event and its response. */
  turnId: string;
  /** The chat the turn is asked in, whose Tor identity its Venice and Boundless requests carry. */
  chatId: string;
  route: DoorRoute;
  model: string;
  /** The new message as you wrote it. */
  prompt: string;
  wording: TurnWording;
  history: ChatHistoryMessage[];
  /** Files attached to this message. */
  attachments: ChatAttachment[];
  allowScrubAndSend?: boolean;
  /** Search the approved folders for notes to send with this turn. */
  useRag: boolean;
  /** The chat was continued from a local chat; local notes stay on this PC. */
  continued?: boolean;
  /** The fingerprint `reviewChatTurn` gave; a cloud request that no longer matches it is not sent. */
  reviewed?: string;
  /** How this chat's Venice turns are paid, kept from its first Venice turn; none takes the setting. */
  pays?: VenicePays;
  /** Explicitly allow a single turn to proceed regex-only when Smart masking is unavailable (`row 22`). */
  allowDegradedNeural?: boolean;
}

/** One earlier message of a reviewed request, as the provider receives it. */
export interface ReviewMessage {
  role: "user" | "assistant";
  content: string;
}

/** The exact request a cloud turn would send (`review_chat_turn`), or why the secret scan stops it. */
export type ChatTurnReview =
  | {
      state: "ready";
      request: SentRequest;
      earlier: ReviewMessage[];
      fingerprint: string;
      costEstimate?: CloudCostEstimate | null;
      degradedPrivacyReason?: string | null;
    }
  | { state: "blocked"; reason: string; neuralPiiBlocked?: boolean };

export interface RagCitationDto {
  relativePath: string;
  citation: string;
  snippet: string;
}

/** Why a turn ended without an answer: before contacting the provider, or after. */
export type ChatTurnFailure = "notSent" | "mayHaveSent";

/** What a provider counted for one reply. */
export interface TokenCounts {
  input: number;
  output: number;
}

export interface ChatTurnResponse {
  id: string;
  route: DoorRoute;
  model: string;
  reply: string;
  blocked: boolean;
  blockReason: string | null;
  failure: ChatTurnFailure | null;
  /** The person stopped the turn; `failure` then says whether its request had gone out. */
  stopped: boolean;
  secretsDetected: number;
  secretKinds: string[];
  entitiesMasked: number;
  costMicroUsd: number;
  /** What the provider counted for the reply; null when it reported nothing. */
  tokens: TokenCounts | null;
  /** Placeholders Cloak put back into the reply on this PC. */
  restoredCount: number;
  /** The NEAR response signature result; null off NEAR or when nothing came back. */
  nearSignature: NearSignature | null;
  /** What went to the provider; null when nothing left this PC. */
  sentRequest: SentRequest | null;
  guarantees: string[];
  timestamp: string;
  citations?: RagCitationDto[];
  attestationSummary?: string | null;
  surplusReceipt?: SurplusTurnReceipt | null;
  usageReceipt?: CloudUsageReceipt | null;
  /** True when blocked because Smart masking (`NewmeanPII`) is enabled in Block mode and unavailable. */
  neuralPiiBlocked?: boolean;
  /** Non-empty when Smart masking was unavailable and this turn proceeded in regex-only mode. */
  degradedPrivacyReason?: string | null;
}

/** A tool the agent started using, for its task's steps (`start_agent_task`). */
export interface AgentStep {
  tool: string;
  /** The command a shell step ran, or the file a read, edit or write step used. */
  detail: string | null;
}

/** What the window learns of a task under way, in order: each tool the agent starts using, and once, the task as the door reworded it. */
export type AgentTaskUpdate = { kind: "step"; step: AgentStep } | { kind: "reworded"; text: string };

/** A task to run in the Sealed VM, its model requests paid as its chat's are. */
export interface AgentTaskRequest {
  chatId: string;
  route: "zkapi" | "tempo" | "venice";
  model: string;
  task: string;
}

/** How a task ended: its answer, or why it has none. */
export type AgentTaskEnd =
  | { kind: "answered"; answer: string }
  | { kind: "stopped" }
  | { kind: "cloakStopped" }
  | { kind: "unreachable" }
  /** The door's sentence for why, when the door refused the agent's last request. */
  | { kind: "failed"; sentence: string | null };

/** The details of a NEAR response signature Cloak verified. */
export interface NearSigned {
  completion: string;
  algorithm: string;
  signerKey: string;
  requestHash: string;
  responseHash: string;
}

/** The NEAR response signature result on one reply. */
export type NearSignature =
  | ({ state: "modelVerified" } & NearSigned)
  | ({ state: "gatewayVerified" } & NearSigned)
  | { state: "unavailable"; completion: string | null }
  | { state: "invalidBlocked" }
  | { state: "unavailableBlocked" };

/** What a cloud turn handed to its provider (`cloak://chat-outgoing`). */
export interface SentRequest {
  turnId: string;
  sentAt: string;
  route: DoorRoute;
  model: string;
  destination: string;
  viaTor: boolean;
  /** The new message exactly as the provider receives it. */
  message: string;
  /** The message was reworded on this PC before it was sent. */
  rewrittenLocally: boolean;
  maskedCount: number;
  maskedKinds: string[];
  secretsScrubbed: number;
  secretKinds: string[];
  earlierMessages: number;
  /** Local notes sent with the message, by file. */
  noteFiles: string[];
  spendingMethod: string;
  spendingDetail: string;
}

// ---------------------------------------------------------------------------
// Phase-2 IPC DTOs (docs/windows-plan.md Section 4 verbatim)
// ---------------------------------------------------------------------------

export interface DiscoveredLocalServerDto {
  kind: string;
  baseUrl: string;
  models: string[];
  /** The models here that read a response effort. */
  effortModels: string[];
  active: boolean;
}

/** The Mac's Quick, Standard and Thorough. */
export type ResponseEffort = "low" | "medium" | "high";

/** What pays for a Venice chat: the Venice wallet's USDC on Base, or a saved Venice API key (the Mac's `VeniceChat.Pays`). */
export type VenicePays = "wallet" | "key";

/** How long a passed NEAR hardware check is used again before NEAR is checked anew. */
export type ProofFreshness = "everyMessage" | "tenMinutes" | "oneHour";

/** The Mac's response efforts (`LocalLlama.swift:82`). */
export const RESPONSE_EFFORT_META: Record<ResponseEffort, { title: string; detail: string }> = {
  low: { title: "Quick", detail: "Brief reasoning for quick everyday replies" },
  medium: { title: "Standard", detail: "Standard reasoning for everyday coding and writing" },
  high: { title: "Thorough", detail: "Thorough reasoning for hard math, debugging, and architecture" },
};

/** The Mac's Free memory choices. */
export type FreeMemory = "twoMinutes" | "fiveMinutes" | "fifteenMinutes" | "oneHour" | "never";

export interface RagFolderDto {
  id: string;
  path: string;
  name: string;
  fileCount: number;
  chunkCount: number;
  tagCount: number;
  wikilinkCount: number;
  lastIndexedAt: string | null;
  watching: boolean;
}

/** The whole folder index: files and passages across every folder, and its size on disk. */
export interface RagIndexSize {
  fileCount: number;
  chunkCount: number;
  bytes: number;
}

export interface RagHitDto {
  folderId: string;
  relativePath: string;
  citation: string;
  snippet: string;
  score: number;
  title: string | null;
  tags: string[];
  wikilinks: string[];
}

export interface ProviderCredentialsStatusDto {
  hasNearKey: boolean;
  hasVeniceKey: boolean;
  hasSurplusKey?: boolean;
  nearSidecarAvailable: boolean;
  nearSidecarPath: string | null;
  senderSidecarAvailable: boolean;
  torSocksAvailable: boolean;
  torSocksAddr: string | null;
  activeLocalServerUrl: string | null;
}

/** A Smart Private Cloud preset, which picks a cloud provider by its own order (the Mac's `SmartPrivatePreset`). */
export type SmartPrivatePreset = "fast" | "coding" | "reasoning";

/** One preset's cloud provider for Chat (the Mac's `SmartPrivateDecision`). */
export interface SmartPrivateSuggestionDto {
  preset: SmartPrivatePreset;
  route: Exclude<DoorRoute, "local">;
  /** The provider can answer now; otherwise it is the one to add funds or a key for. */
  ready: boolean;
}

export interface NearAttestationResultDto {
  ok: boolean;
  model: string;
  modelServers: number;
  gpus: number;
  modelKeyFingerprint: string | null;
  gatewayTlsSha256: string | null;
  tlsProtocol: string | null;
  tlsKeyExchange: string | null;
  hybridPqc: boolean;
  summary: string;
}

export interface VeniceConnectionCheckDto {
  ok: boolean;
  modelCount: number;
  sampleModels: string[];
  viaTor: boolean;
  latencyMs: number;
  summary: string;
}

export type VaultWalletKind = "tempo" | "venice" | "surplus" | "arc" | "zkapi";

export interface VaultWalletDto {
  id: string;
  kind: VaultWalletKind;
  address: string;
  label: string;
  createdAt: string;
}

export interface VaultExportResultDto {
  path: string;
  entryCount: number;
  sha256Prefix: string;
  summary: string;
}

export interface VaultInspectResultDto {
  version: number;
  exportedAt: string;
  entries: VaultWalletDto[];
}

export interface VaultImportResultDto {
  importedCount: number;
  skippedDuplicates: number;
  wallets: VaultWalletDto[];
}

export const VAULT_WALLET_KIND_META: Record<
  VaultWalletKind,
  { label: string; asset: string }
> = {
  tempo: { label: "Tempo", asset: "USDC.e on Tempo" },
  venice: { label: "Venice", asset: "USDC on Base" },
  surplus: { label: "Surplus", asset: "USDC on Base (isolated)" },
  arc: { label: "Arc", asset: "USDC on Arc Mainnet" },
  zkapi: { label: "zkAPI", asset: "ETH on Ethereum Mainnet" },
};

// ---------------------------------------------------------------------------
// Phase-2 Completion & Phase-3 DTOs (docs/windows-plan.md Section 5 verbatim)
// ---------------------------------------------------------------------------

export type BridgeAsset = "arcUSDC" | "baseUSDC" | "tempoUSDCe" | "ethereumETH";

export const BRIDGE_ASSET_META: Record<
  BridgeAsset,
  {
    displayName: string;
    shortLabel: string;
    symbol: string;
    isUsdStablecoin: boolean;
    gasSummary: string;
    presets: string[];
  }
> = {
  arcUSDC: {
    displayName: "Arc · USDC",
    shortLabel: "Arc",
    symbol: "USDC",
    isUsdStablecoin: true,
    gasSummary: "Paid in Arc USDC, no ETH needed",
    presets: ["5", "10", "25"],
  },
  baseUSDC: {
    displayName: "Base · USDC (Venice)",
    shortLabel: "Base",
    symbol: "USDC",
    isUsdStablecoin: true,
    gasSummary: "Gasless EIP-3009 permit ($0.00 Base ETH needed)",
    presets: ["5", "10", "25"],
  },
  tempoUSDCe: {
    displayName: "Tempo · USDC.e (Boundless)",
    shortLabel: "Tempo",
    symbol: "USDC.e",
    isUsdStablecoin: true,
    gasSummary: "Paid in Tempo USDC.e, no ETH needed",
    presets: ["5", "10", "25"],
  },
  ethereumETH: {
    displayName: "Ethereum · ETH (zkAPI)",
    shortLabel: "Ethereum",
    symbol: "ETH",
    isUsdStablecoin: false,
    gasSummary: "Paid in Ethereum ETH via zkAPI Tor wallet",
    presets: ["0.005", "0.01", "0.025"],
  },
};

export interface ChainBalanceRowDto {
  id: string;
  name: string;
  assetLabel: string;
  amountText: string;
  detailText: string | null;
  hasBalance: boolean;
  address: string | null;
}

export interface ChainBalanceSummaryDto {
  totalFormattedUsd: string;
  totalEthText: string | null;
  isEthOnly: boolean;
  isLowBalance: boolean;
  exceedsBetaGuidance: boolean;
  chains: ChainBalanceRowDto[];
}

export interface BridgeQuoteRequestDto {
  origin: BridgeAsset;
  destination: BridgeAsset;
  amountText: string;
  customRecipient?: string | null;
}

export interface BridgeQuoteDto {
  requestId: string;
  origin: BridgeAsset;
  destination: BridgeAsset;
  amountInFormatted: string;
  amountInSymbol: string;
  amountOutFormatted: string;
  amountOutSymbol: string;
  feeUsd: string;
  etaSeconds: number;
  gaslessPermit: boolean;
  depositAddress: string;
  privacyNotice: string;
  circleNote: string | null;
}

export interface BridgeExecuteRequestDto {
  requestId: string;
  origin: BridgeAsset;
  destination: BridgeAsset;
  amountText: string;
  customRecipient?: string | null;
}

export interface BridgeTransferRecordDto {
  requestId: string;
  origin: BridgeAsset;
  destination: BridgeAsset;
  amountInFormatted: string;
  amountInSymbol: string;
  amountOutFormatted: string;
  amountOutSymbol: string;
  feeUsd: string;
  status: string;
  txHash: string | null;
  summary: string;
  createdAt: string;
  updatedAt: string;
}

export interface GgufModelStatusDto {
  id: string;
  name: string;
  role: string;
  quant: string;
  repo: string;
  filename: string;
  downloadGb: number;
  workingMemoryGb: number;
  /** Memory this PC needs to run the model, in whole GB. */
  needsMemoryGb: number;
  testedContext: string;
  capabilities: string[];
  hasVisionMmproj: boolean;
  recommended: boolean;
  installed: boolean;
  /** Bytes already on this PC, a paused download's included; Download continues after them. */
  downloadedBytes: number;
  totalBytes: number;
  localPath: string | null;
  sha256Prefix: string | null;
  /** The model's optional Unfiltered adapter and how much of it is on this PC. */
  unfiltered: UnfilteredAdapterDto | null;
}

/** An Unfiltered adapter; its id is the download's id for Pause and progress events. */
export interface UnfilteredAdapterDto {
  id: string;
  repo: string;
  totalBytes: number;
  downloadedBytes: number;
  installed: boolean;
}

export type RewordingModelState = "installed" | "notInstalled" | "downloading";

/** The model that rewords a message on this PC (command 300). */
export interface RewordingModelDto {
  /** The download's id for Pause, Cancel and progress events. */
  id: string;
  name: string;
  state: RewordingModelState;
  totalBytes: number;
  /** Bytes already on this PC, a paused download's included; Download continues after them. */
  downloadedBytes: number;
  /** Memory this PC needs while Cloak rewords, in whole GB. */
  needsMemoryGb: number;
  fits: boolean;
  /** Why Download can't start, in words for the screen; null when it can. */
  blocked: string | null;
  /** Installed on a PC it fits. */
  canReword: boolean;
}

export type RewordStopReason = "tooLong" | "timedOut" | "refused" | "cancelled" | "stopped";

/** How a rewrite ended (command 303): its reworded texts, or why it stopped. */
export type RewordOutcomeDto =
  | { outcome: "reworded"; texts: string[] }
  /** `detail` says what to do next; empty when there is nothing to do. */
  | { outcome: "stopped"; reason: RewordStopReason; title: string; detail: string };

export interface GgufCatalogSnapshotDto {
  gpuBackend: string;
  modelsDir: string;
  llamaServerAvailable: boolean;
  llamaServerPath: string | null;
  /** This PC's installed memory in whole GB; null when Windows doesn't report it. */
  memoryGb: number | null;
  models: GgufModelStatusDto[];
  /** Model / adapter IDs whose download or cancel cleanup is currently in progress. */
  activeDownloads?: string[];
}

export interface ModelDownloadProgressEvent {
  modelId: string;
  fileName: string;
  downloadedBytes: number;
  totalBytes: number;
  percent: number;
  phase: string;
  message: string;
}

export interface ManagedLlamaStatusDto {
  running: boolean;
  modelId: string | null;
  modelName: string | null;
  baseUrl: string | null;
  gpuBackend: string;
  hasVisionMmproj: boolean;
  summary: string;
  /** Why the last start of a downloaded model stopped, until a start, download or delete of it. */
  stop: ModelStop | null;
}

/** Both run the model's download, which fetches again only files missing or changed. */
export type ModelFix = "download" | "repair";

/** A downloaded model that could not start, with its one fix (the Mac's `Fix`). */
export interface ModelStop {
  modelId: string;
  title: string;
  remedy: string;
  fix: ModelFix;
}

/** The fix's button words (the Mac's `Fix.title`); either reads Downloading Model… while the model downloads. */
export function modelFixTitle(fix: ModelFix, downloading: boolean): string {
  if (downloading) return "Downloading Model…";
  return fix === "repair" ? "Repair Model" : "Download Model";
}

/** One part of what Cloak holds in memory; `bytes` is null when it cannot be read. */
export interface MemoryPart {
  name: string;
  bytes: number | null;
}

/** What Cloak holds in memory now, part by part (the Mac's `Memory`). */
export interface MemoryDto {
  parts: MemoryPart[];
  /** Every part together; null unless each one was read. */
  total: number | null;
}

export interface HyperVPreflightCheckItemDto {
  id: string;
  label: string;
  ok: boolean;
  detail: string;
}

export interface HyperVPreflightDto {
  ready: boolean;
  osSupported: boolean;
  osVersion: string;
  vmComputeAvailable: boolean;
  computeCoreDllFound: boolean;
  guestKernelFound: boolean;
  guestInitrdFound: boolean;
  paymentDiskFound: boolean;
  torBinaryFound: boolean;
  niclessGuaranteed: boolean;
  remediationPowershell: string | null;
  summary: string;
  checks: HyperVPreflightCheckItemDto[];
}

export interface Phase3RuntimeStatusDto {
  torState: string;
  torBootstrapPercent: number;
  torSummary: string;
  torSocksAddr: string | null;
  torBinaryPath: string | null;
  coverTrafficLockedOn: boolean;
  coverTargetCount: number;
  hypervPreflight: HyperVPreflightDto;
  vmState: string;
  vmSummary: string;
  zkapiReady: boolean;
  /** Why Tor is stopped, when it stopped for one. */
  torStop: Stop | null;
  /** Why the Sealed VM is stopped, when it stopped for one. */
  vmStop: Stop | null;
  /** The Sealed VM's last startup check. */
  vmLastCheck: StartupCheck | null;
}

/**
 * Why Tor or the Sealed VM stopped, in the words `cloak status` prints (the Mac's `Reason`,
 * `CloakControl/Status.swift`). `startAgain` is the Mac's `Fix.start` (`Fix.swift`): a missing
 * or changed part has no fix.
 */
export interface Stop {
  title: string;
  remedy: string;
  startAgain: boolean;
}

/** The Sealed VM's startup check: cloak-sender's greeting within two minutes of boot. */
export interface StartupCheck {
  passed: boolean;
  at: string;
}

/** A part of Private Cloud that can stop. */
export type StopPart = "tor" | "vm";

/** The stop to name first: Tor's, then the Sealed VM's, since zkAPI reaches nothing without Tor. */
export function firstStop(status: Phase3RuntimeStatusDto): { part: StopPart; stop: Stop } | null {
  if (status.torStop) return { part: "tor", stop: status.torStop };
  if (status.vmStop) return { part: "vm", stop: status.vmStop };
  return null;
}

export interface TripwirePromptEvent {
  id: string;
  appName: string;
  destination: string;
  secretKinds: string[];
  canRerouteLocal: boolean;
  timeoutSeconds: number;
}

// ---------------------------------------------------------------------------
// Parity DTOs (NEAR Traces, Clipboard Guard, Local Memory, Diagnostics, Funds)
// ---------------------------------------------------------------------------

/** Where a voice note came from (the Mac's `VoiceNote.Source`). */
export type VoiceNoteSource = "liveMic" | "importedAudio";

/** One saved voice note (`workspace_voice::VoiceNote`, the Mac's `VoiceNote`). */
export interface VoiceNoteDto {
  id: string;
  title: string;
  /** RFC 3339. */
  created: string;
  durationSeconds: number;
  source: VoiceNoteSource;
  transcript: string;
  localSummary: string | null;
  actionItems: string[];
  modelUsed: string | null;
}

export interface VoiceNoteInputDto {
  id: string;
  title: string;
  durationSeconds: number;
  source: VoiceNoteSource;
  transcript: string;
}

export interface NearTraceTurnInput {
  sent: string;
  answer: string;
}

export interface NearTraceFileDto {
  chatId: string;
  turnCount: number;
  bytes: number;
  exportedAt: string;
}

export interface NearTracesSnapshotDto {
  shareTraces: boolean;
  tracesDir: string;
  exported: NearTraceFileDto[];
}

/** One finished cover fetch (`cloak-door::CoverEntry`, the Mac's `CoverEntry`). */
export interface CoverEntry {
  id: string;
  /** When the fetch finished, UTC to the second. */
  timestamp: string;
  url: string;
  /** The page's answer; absent when Tor or the network failed. */
  status?: number;
  bytes: number;
  durationMs: number;
  error?: string;
}

/** One step on an offline dataset's scale (`offline_data::OfflineTierDto`). */
export interface OfflineTierDto {
  level: number;
  label: string;
  summary: string;
  /** Every file up to this scale. */
  totalBytes: number;
  /** The files up to this scale not yet on this PC. */
  missingBytes: number;
}

/** A dataset download under way (`offline_data::OfflineProgressDto`, the Mac's `ProgressState`). */
export interface OfflineProgressDto {
  fileName: string;
  completedBytes: number;
  totalBytes: number;
  completedFiles: number;
  totalFiles: number;
}

/** A public dataset and how much of it is on this PC (`offline_data::OfflineDatasetDto`). */
export interface OfflineDatasetDto {
  id: string;
  name: string;
  subtitle: string;
  websiteUrl: string;
  sourceLabel: string;
  /** Plain text a Library collection can search. */
  searchable: boolean;
  /** The dataset's folder, written as the Library writes the folders it searches. */
  folder: string;
  tiers: OfflineTierDto[];
  selectedLevel: number;
  /** The highest scale fully on this PC; 0 for none. */
  downloadedLevel: number;
  hasFiles: boolean;
  progress: OfflineProgressDto | null;
  error: string | null;
}

export interface ClipboardSecretAlertDto {
  kinds: string[];
}

export interface ClipboardScrubResultDto {
  scrubbedCount: number;
}

export interface LocalMemorySnapshotDto {
  userMd: string;
  memoryMd: string;
  userLimit: number;
  memoryLimit: number;
  hasHermesMemories: boolean;
  memoriesDir: string;
  useMemory: boolean;
  syncHermes: boolean;
  shareMachineInfo: boolean;
}

export interface CrashNoticeDto {
  filename: string;
  modifiedAt: string;
  sizeBytes: number;
}

export interface DiagnosticReportDto {
  generatedAt: string;
  hasCrash: boolean;
  text: string;
}

export interface RevealedPrivateKeyDto {
  walletId: string;
  address: string;
  privateKeyHex: string;
}

/** The deposit as the payer's wallet and the chain at the latest block show it (`DepositView`). */
export interface ZkApiDepositView {
  wallet: {
    hasNote: boolean;
    pendingRequest: boolean;
    note: { noteId: number; expiryTs: number } | null;
  };
  chain: {
    block: number;
    time: number;
    paused: boolean;
    balanceWei: string;
    note: { status: string; expiryTs: number } | null;
  } | null;
}

/** One full read of the zkAPI wallet. Wei amounts are decimal strings; gwei amounts are numbers. */
export interface ZkApiWallet {
  view: ZkApiDepositView;
  funding: {
    address: string;
    chainId: number;
    ethBalance: string;
    amount: number | null;
    phase: string;
    depositStage: string | null;
    transactionHash: string | null;
  };
  withdrawal: {
    ethBalance: string;
    privateBalance: number;
    destination: string | null;
    noteId: number | null;
    phase: string;
    transactionHash: string | null;
  };
  returning: {
    ethBalance: string;
    phase: string;
    destination: string | null;
    transactionHash: string | null;
  };
}

/** Where the deposit is (`Payer.State`). */
export type ZkApiState =
  | { kind: "none" }
  | { kind: "depositing"; stage: string }
  | { kind: "ready" }
  | { kind: "settling" }
  | { kind: "withdrawing"; phase: string }
  | { kind: "taken" }
  | { kind: "failed"; phase: string };

export interface ZkApiWalletStatusDto {
  wallet: ZkApiWallet;
  state: ZkApiState;
  /** Why the follow calls after the read stopped. */
  stop: string | null;
}

/** The gas a withdrawal needs, read without reserving anything (`WithdrawalFeeEstimate`). */
export interface ZkApiWithdrawalFee {
  balanceWei: string;
  gasLimit: number;
  expectedFeeWei: string;
  requiredFeeWei: string;
  feeReserveWei: string;
  shortfallWei: string;
}

/** What the payer would sign if approved before `expiresAt`, in ms (`PayQuote`). `amount` is in gwei. */
export interface ZkApiQuote {
  inputMicroUsd: number | null;
  id: string;
  kind: string;
  amount: number;
  destination: string | null;
  noteId: number | null;
  principalWei: string;
  requiredFeeWei: string;
  requiredTotalWei: string;
  shortfallWei: string;
  expiresAt: number;
}

export type ZkApiRoute = "funding" | "withdrawal" | "return";

export type ZkApiApproveOutcome =
  | { outcome: "sent"; transaction: string | null }
  | { outcome: "stopped"; message: string; stale: boolean };

export interface VeniceModelRateLimitDto {
  model: string;
  requestsPerMinute: number | null;
  requestsPerDay: number | null;
  tokensPerMinute: number | null;
  tokensPerDay: number | null;
}

export interface VeniceCreditBalanceDto {
  apiKeyUsd: number | null;
  apiKeyDiem: number | null;
  apiKeyBundledCredits?: number | null;
  apiKeyCanSpend: boolean | null;
  apiKeyNextEpochBegins?: string | null;
  apiKeyExpiration?: string | null;
  apiKeyRateLimits?: VeniceModelRateLimitDto[];
  apiKeyCheckedAt?: string | null;
  apiKeyStop?: string | null;
  walletCreditUsd: number | null;
  walletCanConsume: boolean | null;
  /** One or two words for why the wallet's credit did not read. */
  walletCreditStop: string | null;
  walletBaseUsdcMicro: number | null;
  /** The least Venice takes for a top-up, in USDC millionths, when its terms read. */
  topUpLeastMicroUsd: number | null;
  viaTor: boolean;
}

export interface VeniceOnChainHoldingsDto {
  address: string;
  vvvWei: string;
  svvvWei: string;
  diemWei: string;
  vvvFormatted: string;
  svvvFormatted: string;
  diemFormatted: string;
  checkedAt: string;
  viaTor: boolean;
}

/** How one press of Top Up ended. `uncertain` when the payment may still settle on Base. */
export type VeniceTopUpOutcome =
  | { outcome: "added"; credited: number; balance: number }
  | { outcome: "stopped"; message: string; uncertain: boolean };

/** One press of Boundless's Withdraw: `requested` asks the network to close the deposit, `withdrawn` takes it back. */
export interface BoundlessWithdrawReceipt {
  step: "requested" | "withdrawn";
  transaction: string;
}

export interface ArcTransferReceipt {
  txHash: string;
  blockNumber: number | null;
  from: string;
  to: string;
  amount: string;
}

export interface CircleGatewayDepositReceipt {
  depositTxHash: string;
  sourceDomain: number;
  amount: string;
}

/** Circle Gateway's quote for a bridge from Arc to Base, with the fee cap the bridge will sign. */
export interface GatewayBridgeQuote {
  baseFeeUSDC: string;
  forwardingFeeUSDC: string | null;
  totalFeeUSDC: string;
  totalFeeMicros: number;
  maxBlockHeight: string;
  maxFeeMicros: number;
}

export interface CircleGatewayTransferReceipt {
  transferId: string | null;
  attestation: string | null;
  operatorSignature: string | null;
  totalFeeUSDC: string | null;
  mintTxHash: string | null;
  sourceDomain: number;
  destinationDomain: number;
  amount: string;
}

export interface CircleGatewayStatus {
  transferId: string;
  status: string;
  mintTxHash: string | null;
  hasAttestation: boolean;
}

/** A CCTP V2 burn sent on Arc for a mint on Base. */
export interface CircleCctpBurnReceipt {
  burnTxHash: string;
  sourceDomain: number;
  destinationDomain: number;
  recipient: string;
  amount: string;
  confirmed?: boolean | null;
}

export interface CircleCctpMintReceipt {
  mintTxHash: string;
  destinationDomain: number;
  alreadyMinted?: boolean | null;
}

/** Local Base ETH wallet chosen to pay permissionless CCTP V2 receiveMessage gas. */
export type CctpMintGasWallet = "venice" | "surplus" | "arc";

/** Where a kept burn has got to with Circle; ready once it can mint on Base. */
export interface CctpBurnCheck {
  status: string;
  ready: boolean;
  alreadyMinted?: boolean;
}

/** A CCTP V2 burn Cloak keeps until it is minted or cleared; 0 when resumed by its transaction. */
export interface KeptCctpBurn {
  burnTxHash: string;
  recipient: string;
  amountMicroUnits: number;
  createdAt: string;
  ready: boolean;
}

/** A Circle Gateway bridge Cloak keeps, so Check Status works after Cloak reopens. */
export interface KeptGatewayTransfer {
  transferId: string;
  recipient: string;
  amountMicroUnits: number;
  feeUsdc: string | null;
  status: string;
  mintTxHash: string | null;
  createdAt: string;
}

/** The Arc bridges Cloak keeps across restarts, newest first. */
export interface ArcBridges {
  cctpBurns: KeptCctpBurn[];
  gatewayTransfers: KeptGatewayTransfer[];
}

// ---------------------------------------------------------------------------
// Canonical copy & formatting helpers (1:1 with Cloak v0.6.3 Windows baseline)
// ---------------------------------------------------------------------------

export const SECURITY_PROFILE_META: Record<
  SecurityProfile,
  {
    title: string;
    summary: string;
    allowed: string[];
    blocked: string[];
  }
> = {
  localOnly: {
    title: "Local PC only",
    summary:
      "Blocks all cloud AI and cloud wallets. Only models on this PC, Connected Apps that use them, and downloads you start are allowed.",
    allowed: [
      "Chat with built-in models and local servers on this PC",
      "Connected Apps sent to this PC for free, with Privacy Shield",
      "Local folders, Obsidian notes, and model downloads you start",
    ],
    blocked: [
      "NEAR, Venice, Boundless, and zkAPI",
      "Cloud wallet balances and paid Connected Apps",
      "Cloud integrations, and telling providers you use Cloak",
    ],
  },
  anonCloud: {
    title: "zkAPI only",
    summary:
      "Allows models on this PC plus zkAPI only. Tor, Cover Traffic, and prompt rewriting on this PC stay on. Providers tied to an account or a single wallet are blocked.",
    allowed: [
      "Everything in Local PC only",
      "zkAPI, paying with a fresh one-time key over Tor",
      "Connected Apps sent to this PC for free, or to zkAPI",
    ],
    blocked: [
      "NEAR, which needs an account, and Venice and Boundless, which pay from one wallet",
      "Cloud traffic without Tor, and turning off Cover Traffic or prompt rewriting",
      "Telling providers you use Cloak, and integrations that can identify you",
    ],
  },
  privateCloud: {
    title: "Cloud allowed",
    summary:
      "Allows models on this PC plus NEAR, Venice, Boundless, and zkAPI, and Connected Apps on any route. Each provider has its own privacy protections and way to pay.",
    allowed: [
      "This PC plus NEAR, Venice, Boundless, and zkAPI, each with its own protections",
      "Connected Apps on every route, local or cloud, with Cloak Firewall",
      "Tor for any provider, and checks that NEAR replies are signed",
    ],
    blocked: [
      "Nothing is blocked. Each provider still keeps its own privacy, proof, and spending rules.",
    ],
  },
};

export const FIREWALL_PRESET_META: Record<
  FirewallPreset,
  { title: string; summary: string; bullets: string[] }
> = {
  standard: {
    title: "Standard",
    summary:
      "Blocks secrets, replaces personal details, and caps daily spend. Local AI and NEAR stay fast.",
    bullets: [
      "Secrets blocked, with an alert banner",
      "Personal details and private words replaced, daily spend cap on",
      "Local AI and NEAR go direct, Boundless and Venice over Tor",
    ],
  },
  strict: {
    title: "Strict",
    summary: "Sends every cloud request over Tor and blocks NEAR replies that aren't signed.",
    bullets: [
      "Everything in Standard",
      "NEAR, Boundless and Venice over Tor",
      "NEAR replies without a valid signature blocked",
    ],
  },
  paranoid: {
    title: "Paranoid",
    summary:
      "Limits cloud access to zkAPI only, with Tor, Cover traffic and Clipboard Secret Guard on.",
    bullets: [
      "Everything in Strict",
      "Cloud access limited to zkAPI only",
      "Cover traffic and Clipboard Secret Guard on",
    ],
  },
};

export const DOOR_ROUTE_META: Record<DoorRoute, { label: string; shortLabel: string }> = {
  local: { label: "Local AI", shortLabel: "On this PC" },
  near: { label: "NEAR TEE", shortLabel: "NEAR" },
  venice: { label: "Direct Venice", shortLabel: "Venice" },
  tempo: { label: "Boundless Tempo", shortLabel: "Boundless" },
  surplus: { label: "Surplus", shortLabel: "Surplus" },
  zkapi: { label: "zkAPI", shortLabel: "zkAPI" },
};

export function routeAllowedInProfile(
  route: DoorRoute,
  profile: SecurityProfile
): boolean {
  if (route === "local") return true;
  if (route === "zkapi") return profile === "anonCloud" || profile === "privateCloud";
  return profile === "privateCloud";
}

/** Whether a chat message to `route` is reworded on this PC before it leaves: zkAPI, Venice, Boundless, and Surplus (`DoorRoute::rewords`). */
export function routeRewords(route: DoorRoute): boolean {
  return route === "zkapi" || route === "venice" || route === "tempo" || route === "surplus";
}

/** Prompt rewriting can't be turned off, nor a message sent as written: the zkAPI only profile (`enforcesPromptRewriting`). */
export function enforcesPromptRewriting(profile: SecurityProfile): boolean {
  return profile === "anonCloud";
}

export function formatMicroUsd(microUsd: number): string {
  if (!Number.isFinite(microUsd)) return "$0.00";
  const sign = microUsd < 0 ? "-" : "";
  const abs = Math.abs(microUsd);
  const dollars = abs / 1_000_000;
  if (dollars === 0) return "$0.00";
  if (dollars < 0.0001) return `${sign}<$0.0001`;
  if (dollars < 0.01) return `${sign}$${dollars.toFixed(4)}`;
  return `${sign}$${dollars.toFixed(2)}`;
}

/** Whole dollars and up to six decimals as USDC millionths, in whole-number math. */
function microsFromDigits(whole: string, fraction: string): number | null {
  if (!/^\d+$/.test(whole) || !/^\d{0,6}$/.test(fraction)) return null;
  const micros = BigInt(whole) * 1_000_000n + BigInt(fraction.padEnd(6, "0"));
  return micros <= BigInt(Number.MAX_SAFE_INTEGER) ? Number(micros) : null;
}

export function parseUsdToMicro(raw: string): number | null {
  const match = /^(\d+)(?:\.(\d{1,6}))?$/.exec(raw.trim().replace(/^\$/, ""));
  return match ? microsFromDigits(match[1], match[2] ?? "") : null;
}

/** An Arc or Circle Gateway amount as the Mac reads one (`ArcUSDC.parseUSD`): "$1,250.5" and ".5" read; zero reads too. */
export function parseArcUsd(raw: string): number | null {
  let text = raw.trim();
  if (text.startsWith("$")) text = text.slice(1);
  text = text.replaceAll(",", "");
  const parts = text.split(".");
  if (!text || parts.length > 2) return null;
  return microsFromDigits(parts[0] || "0", parts[1] ?? "");
}

/** A Venice top-up as the Mac reads one (`Amount(dollars:)`): whole dollars first, above zero. */
export function parseTopUpUsd(raw: string): number | null {
  let text = raw.trim();
  if (text.startsWith("$")) text = text.slice(1);
  const parts = text.split(".");
  if (parts.length > 2) return null;
  const micros = microsFromDigits(parts[0], parts[1] ?? "");
  return micros !== null && micros > 0 ? micros : null;
}

/** USDC millionths as the Mac writes Arc amounts (`ArcUSDC.formattedUSD`): every digit, at least two decimals. */
export function exactUsd(micros: number): string {
  if (!Number.isFinite(micros)) return "$0.00";
  const safe = Math.max(0, Math.trunc(micros));
  const fraction = String(safe % 1_000_000).padStart(6, "0").replace(/0{1,4}$/, "");
  return `$${Math.floor(safe / 1_000_000)}.${fraction}`;
}

/** Dollars to the cent, as the Mac writes Venice amounts (`.currency(code: "USD")`). */
export function dollarsToCents(dollars: number): string {
  if (!Number.isFinite(dollars)) return "$0.00";
  if (dollars > 0 && dollars < 0.01) return "<$0.01";
  if (dollars < 0 && dollars > -0.01) return "-<$0.01";
  return dollars.toLocaleString("en-US", { style: "currency", currency: "USD" });
}

const WEI_PER_ETH = 10n ** 18n;

/** Wei as ETH to six decimals, rounded half to even, or up for an amount still needed (`Ether.text`). */
export function ethText(wei: string, up = false): string | null {
  if (!/^\d+$/.test(wei)) return null;
  const unit = 10n ** 12n;
  const value = BigInt(wei);
  let micro = value / unit;
  const rest = value % unit;
  if (up ? rest > 0n : rest * 2n > unit || (rest * 2n === unit && micro % 2n === 1n)) micro += 1n;
  if (value > 0n && micro === 0n) return "<0.000001 ETH";
  const whole = (micro / 1_000_000n).toLocaleString("en-US");
  const fraction = (micro % 1_000_000n).toString().padStart(6, "0").replace(/0+$/, "");
  return `${whole}${fraction ? `.${fraction}` : ""} ETH`;
}

export function ethTextGwei(gwei: number): string {
  if (!Number.isFinite(gwei) || gwei < 0) return "0 ETH";
  return ethText((BigInt(Math.trunc(gwei)) * 1_000_000_000n).toString()) as string;
}

/** Wei in full as ETH, as an amount box takes it (`Ether.exact`). */
export function ethExact(wei: string): string | null {
  if (!/^\d+$/.test(wei)) return null;
  const value = BigInt(wei);
  const fraction = (value % WEI_PER_ETH).toString().padStart(18, "0").replace(/0+$/, "");
  return `${value / WEI_PER_ETH}${fraction ? `.${fraction}` : ""}`;
}

/** ETH as typed, "0.01" or ".5", as wei; null unless above zero with at most 18 decimals (`Ether.wei`). */
export function weiFromEth(typed: string): string | null {
  const match = /^(\d*)(?:\.(\d{0,18}))?$/.exec(typed.trim());
  if (!match) return null;
  const digits = `${match[1]}${(match[2] ?? "").padEnd(18, "0")}`.replace(/^0+/, "");
  return digits || null;
}

/** A zkAPI deposit as the Mac reads one (`Amount.dollars`), in millionths of a dollar: above zero, at most $1,000,000. */
export function parseDepositDollars(text: string): { micros: number | null; over50: boolean } {
  const match = /^(\d+)(?:\.(\d{0,6}))?$/.exec(text.trim().replaceAll("$", ""));
  const micros = match ? microsFromDigits(match[1], match[2] ?? "") : null;
  return {
    micros: micros !== null && micros > 0 && micros <= 1_000_000_000_000 ? micros : null,
    over50: match !== null && (micros === null || micros > 50_000_000),
  };
}

/** How near the deposit's expiry is, by the wall clock (`Payer.band`): due once past, near within ten days. */
export function zkapiBand(expiryTs: number, nowMs: number): "far" | "near" | "due" {
  const left = expiryTs * 1000 - nowMs;
  if (left <= 0) return "due";
  return left <= 10 * 24 * 3600 * 1000 ? "near" : "far";
}

/** Why a zkAPI quote's button is certain to fail now, from the chain at the latest block read (`Payer.confirmBlock`). */
export function zkapiConfirmBlock(status: ZkApiWalletStatusDto, route: ZkApiRoute, quote: ZkApiQuote): string | null {
  const chain = status.wallet.view.chain;
  if (!chain || !/^\d+$/.test(chain.balanceWei)) return null;
  const balance = BigInt(chain.balanceWei);
  if (route !== "return" && chain.paused) return "Paused by operator";
  if (route === "withdrawal") {
    return /^\d+$/.test(quote.requiredFeeWei) && balance < BigInt(quote.requiredFeeWei)
      ? "Not enough ETH for the fee"
      : null;
  }
  if (!/^\d+$/.test(quote.requiredTotalWei)) return null;
  const total = BigInt(quote.requiredTotalWei);
  return balance < total ? `Not enough ETH: ${ethText((total - balance).toString(), true)} more needed` : null;
}

/** What `wei` comes to in dollars at a deposit quote's own rate (`PayQuote.dollars`). */
export function zkapiQuoteDollars(quote: ZkApiQuote, wei: string): number | null {
  if (quote.inputMicroUsd === null || !/^\d+$/.test(quote.principalWei) || !/^\d+$/.test(wei)) return null;
  const principal = BigInt(quote.principalWei);
  if (principal === 0n) return null;
  return Number((BigInt(quote.inputMicroUsd) * BigInt(wei) * 1_000n) / principal) / 1e9;
}

export function formatMicroUsdInput(microUsd: number): string {
  return (microUsd / 1_000_000).toFixed(2);
}

export function formatRelativeTime(iso: string): string {
  const parsed = Date.parse(iso);
  if (!Number.isFinite(parsed)) return "Unknown";
  const diffSec = Math.floor((Date.now() - parsed) / 1000);
  if (diffSec < 60) return "just now";
  if (diffSec < 3600) return `${Math.floor(diffSec / 60)}m ago`;
  if (diffSec < 86400) return `${Math.floor(diffSec / 3600)}h ago`;
  return `${Math.floor(diffSec / 86400)}d ago`;
}

// ---------------------------------------------------------------------------
// Trust & Proofs (`windows/src-tauri/src/trust_proofs.rs`)
// ---------------------------------------------------------------------------

/** How NEAR signed one reply, as a receipt records it. */
export interface ReceiptSignature {
  kind: "provider_tee" | "gateway" | "unverified";
  verified: boolean;
  signingAlgo?: string;
  signingAddress?: string;
  requestHash?: string;
  responseHash?: string;
  chatId?: string;
}

export interface CloudUsageReceipt {
  fundingKind: "wallet_payment" | "account_credit" | (string & {});
  costSource: "reported" | "estimated" | "unknown" | (string & {});
  status: "settled" | "estimated" | "unresolved" | (string & {});
  promptTokens?: number | null;
  completionTokens?: number | null;
  totalTokens?: number | null;
  computeValueMicroUSD?: number | null;
  diemCreditsMicroUSD?: number | null;
  usdCreditsMicroUSD?: number | null;
  ethSpentGwei?: number | null;
  railLabel?: string | null;
  note?: string | null;
}

/** One cloud turn's receipt, with the keys the Mac app writes. */
export interface CloudReceipt {
  receiptID: string;
  sentAt: string;
  providerName: string;
  modelName: string;
  destination: string;
  transport: string;
  rewrittenLocally: boolean;
  replacementCount: number;
  replacedKinds: string[];
  restoredPlaceholderCount: number;
  outgoingTextSHA256: string;
  priorTurnCount: number;
  spendingMethod: string;
  spendingDetail: string;
  degradedNotice?: string;
  nearSignature?: ReceiptSignature;
  usage?: CloudUsageReceipt;
}

/** The NEAR hardware check that passed in this session. */
export interface HardwareCheck {
  checkedAt: string;
  modelServers: number;
  gpus: number;
  tlsProtocol: string | null;
  tlsCipherSuite: string | null;
  tlsKeyExchange: string | null;
  postQuantum: boolean;
  viaTor: boolean;
}

export interface HardwareTrust {
  allowsNear: boolean;
  model: string;
  nearTor: boolean;
  torRunning: boolean;
  helperInstalled: boolean;
  requireSignature: boolean;
  freshness: ProofFreshness;
  check: HardwareCheck | null;
  /** Why the last check stopped, until one passes. */
  checkStop: string | null;
  /** This run's NEAR sessions, newest first, at most 12. */
  sessions: CryptoSession[];
}

/** One NEAR connection's TLS, as the Mac's `NearMode.CryptoSessionEntry` shows it. */
export interface CryptoSession {
  recordedAt: string;
  viaTor: boolean;
  tlsProtocol: string;
  tlsKeyExchange: string;
}

export type SignatureStatus = "signed" | "unsigned" | "altered" | "untrusted" | "unverified";

export interface CodeSignature {
  status: SignatureStatus;
  detail: string;
  signer: string | null;
  thumbprint: string | null;
}

export interface VerificationCommand {
  label: string;
  command: string;
}

export interface ReleaseTrust {
  version: string;
  binarySha256: string | null;
  signature: CodeSignature;
  updateKeyId: string | null;
  commands: VerificationCommand[];
}

export type ExpiryTrust =
  | { state: "off" }
  | { state: "notRunning" }
  | { state: "noDeposit" }
  | { state: "deposit"; expiresAt: string }
  | { state: "unreadable"; reason: string };

export type ExpiryScheduleStatus = "scheduled" | "cleared" | "refused" | "failed" | "unverified";

export interface ExpiryReminderDto {
  tag: "10d" | "7d" | "5d" | "2d" | "1d";
  fireAt: string;
  title: string;
}

export interface VeniceKeyExpiryCareDto {
  expiresAt: string;
  status: ExpiryScheduleStatus;
  detail: string;
  reminders: ExpiryReminderDto[];
}

export interface ExpiryCareDto {
  status: ExpiryScheduleStatus;
  scheduledCount: number;
  expectedCount: number;
  detail: string;
  autoWithdrawBeforeExpiry: boolean;
  reminders: ExpiryReminderDto[];
  veniceKeyExpiry?: VeniceKeyExpiryCareDto;
}

export interface TrustProofsSnapshotDto {
  profile: SecurityProfile;
  hardware: HardwareTrust;
  release: ReleaseTrust;
  expiry: ExpiryTrust;
  expiryCare: ExpiryCareDto;
  /** Newest first. */
  receipts: CloudReceipt[];
}

export interface ExportTrustBundleResultDto {
  fileName: string;
  bundleSha256: string;
  entryCount: number;
}

export type VerifyReceiptBundleResultDto = { fileName: string; usageSummary?: string } & (
  | { outcome: "intact"; entryCount: number; release: string; bundleSha256: string }
  | { outcome: "altered" | "unsupported" | "unreadable" | "tooLarge" }
);

export interface ExpiryTestAlertResultDto {
  ok: boolean;
  message: string;
}

// ---------------------------------------------------------------------------
// macOS 0.7.1 Parity DTOs (Surplus Intelligence, Cost Estimates, Tray Glance,
// Private Inbox, Portable AI Profile, Knowledge History, Secret Firewall Demo,
// Unified Activity, Personal Permission Center & Floating Permission HUD)
// ---------------------------------------------------------------------------

export type SurplusPrivacyLevel = "none" | "seller_private" | "zero_retention" | "confidential";
export type SurplusRouteObjective = "price" | "latency" | "reliability" | "cache";
export type SurplusPaymentScheme = "exact" | "upto";

export interface VeniceTopUpGuard {
  amountMicroUsd: number;
  beforeUsdcMicroUsd: number | null;
  beforeCreditMicroUsd: number | null;
  startedAtUnix: number;
}

export interface SurplusPaymentGuard {
  address: string | null;
  beforeUsdcMicroUsd: number | null;
  amountMicroUsd: number;
  expiresAtUnix: number;
  checkedUnchanged: boolean;
  scheme?: string | null;
  nonce?: string | null;
}

export interface SurplusTurnReceipt {
  requestedModel: string | null;
  actualModel: string | null;
  provider: string | null;
  providerFamily: string | null;
  requestId: string | null;
  marketplaceAttempts: number | null;
  routingDecisionMs: number | null;
  buyerCostMicroUsd: number | null;
  listCostMicroUsd: number | null;
  costUsd: string | null;
  discountPct: number | null;
  paymentScheme: SurplusPaymentScheme | null;
  adaptedParams: string | null;
  modelMismatch: boolean;
}

export interface SurplusCatalogModel {
  id: string;
  displayName: string;
  providerFamily: string;
  listInputUsdPerMtok: number | null;
  listOutputUsdPerMtok: number | null;
  surplusInputUsdPerMtok: number | null;
  surplusOutputUsdPerMtok: number | null;
  discountPct: number | null;
  zdrSupported: boolean;
  minPrivacy: string | null;
  contextLength: number | null;
}

export interface SurplusUpstreamProvider {
  id: string;
  name: string;
  trusted: boolean;
  zdr: boolean;
  privacyLevel: string | null;
}

export interface SurplusProviderCatalog {
  zdrRoutingAvailable: boolean;
  minPrivacyAvailable: boolean;
  providers: SurplusUpstreamProvider[];
}

export interface SurplusPermit2Status {
  address: string;
  usdcBalanceMicroUsd: number;
  ethBalanceWei: string;
  allowanceMicroUsd: number;
  approved: boolean;
}

export interface SurplusRouteProbeResult {
  ok: boolean;
  model: string;
  latencyMs: number;
  receipt: SurplusTurnReceipt | null;
  summary: string;
}

export interface SurplusSettingsPatchDto {
  privacyLevel?: SurplusPrivacyLevel;
  requireZdr?: boolean;
  trustedOnly?: boolean;
  routeObjective?: SurplusRouteObjective;
  minDiscountPct?: number | null;
  providerPin?: string | null;
  maxTurnMicroUSD?: number;
  preferPermit2Upto?: boolean;
}

export interface CloudCostEstimate {
  route: DoorRoute;
  model: string;
  approxInputTokens: number;
  typicalReplyMinTokens: number;
  typicalReplyMaxTokens: number;
  lowMicroUSD: number | null;
  highMicroUSD: number | null;
  fundingSourceLabel: string;
  availableCapacityNote: string | null;
  isCapacityWarning: boolean;
  displayRange: string;
}

export interface CloudCreditGlance {
  kind: "zkapiExpiry" | "veniceDiem" | "veniceKey" | "ready" | string;
  tone: "green" | "amber" | "red" | "neutral";
  headline: string;
  detail: string;
  actionLabel: string | null;
}

export interface CloudActivityExportDto {
  filename: string;
  mimeType: string;
  content: string;
}

export type PrivateInboxSource =
  | "note"
  | "clipboard"
  | "file"
  | "pdf"
  | "image_ocr"
  | "audio_transcript";
export type PrivateInboxStatus = "inbox" | "triaged" | "archived";

export interface PrivateInboxItem {
  id: string;
  title: string;
  content: string;
  source: PrivateInboxSource;
  sourceLabel: string | null;
  status: PrivateInboxStatus;
  promotedTo: string[];
  createdAt: string;
  updatedAt: string;
}

export type AiProfileCategory =
  | "about_me"
  | "how_i_work"
  | "my_projects"
  | "what_ive_learned"
  | "my_instructions";
export type AiProfileEntryStatus = "approved" | "pending";

export const AI_PROFILE_CATEGORIES: Array<{
  id: AiProfileCategory;
  title: string;
  hint: string;
}> = [
  { id: "about_me", title: "About Me", hint: "Role, background, and domain expertise." },
  { id: "how_i_work", title: "How I Work", hint: "Communication style, tools, and formatting preferences." },
  { id: "my_projects", title: "My Projects", hint: "Active workstreams, repos, and long-term goals." },
  { id: "what_ive_learned", title: "What I've Learned", hint: "Notes, principles, and reusable references." },
  { id: "my_instructions", title: "My Instructions", hint: "Standing rules for Local AI responses." },
];

export interface AiProfileEntry {
  id: string;
  category: AiProfileCategory;
  text: string;
  status: AiProfileEntryStatus;
  source: string;
  createdAt: string;
  updatedAt: string;
}

export interface AiProfileData {
  enabledCategories: AiProfileCategory[];
  entries: AiProfileEntry[];
}

export type KnowledgeSnapshotKind = "memory" | "profile" | "inbox" | "projects" | "combined";

export interface KnowledgeSnapshotMeta {
  id: string;
  kind: KnowledgeSnapshotKind;
  label: string;
  sha256: string;
  byteLen: number;
  createdAt: string;
}

export interface SecretFirewallDemoResult {
  secretBlocked: boolean;
  bytesSent: number;
  detectedSecretKinds: string[];
  samplePiiInput: string;
  maskedPiiOutput: string;
  restoredPiiOutput: string;
  piiRoundtripExact: boolean;
  shieldedEntityCount: number;
  summary: string;
}

export interface UnifiedActivityEntryDto {
  id: string;
  timestamp: string;
  source: "door" | "permission" | "spend" | string;
  actor: string;
  status: string;
  title: string;
  detail: string;
  costText?: string | null;
}

export type ContextPermissionScope =
  | "read_library_files"
  | "read_ai_profile"
  | "read_memory"
  | "read_projects"
  | "write_drafts"
  | "read_financial_info"
  | "external_publication";

export type PermissionDuration = "once" | "one_hour" | "until_revoked";

export interface PermissionGrant {
  id: string;
  appId: string;
  appName: string;
  scope: ContextPermissionScope;
  duration: PermissionDuration;
  grantedAt: string;
  expiresAt: string | null;
  remainingUses: number | null;
  allowedProfileCategories: AiProfileCategory[];
  allowedOutputFolder?: string | null;
  inferenceBudgetMicroUsd?: number | null;
  inferenceSpentMicroUsd?: number;
}

export interface PermissionAuditEntry {
  id: string;
  timestamp: string;
  appId: string;
  appName: string;
  scope: ContextPermissionScope;
  decision: "allowed" | "denied" | "hard_blocked" | "timed_out" | "revoked" | string;
  detail: string;
}

export interface ContextPermissionPrompt {
  promptId: string;
  appId: string;
  appName: string;
  scope: ContextPermissionScope;
  scopeTitle: string;
  detail: string;
  timeoutSeconds: number;
}

export interface ContextPermissionDecision {
  allowed: boolean;
  duration: PermissionDuration | null;
  allowedProfileCategories: AiProfileCategory[];
}

// ---------------------------------------------------------------------------
// Optional Regents Account (Privy QR / Browser PKCE Device Link — v1)
// ---------------------------------------------------------------------------

export interface LinkedPrivyWallet {
  chainType: string;
  address: string;
  walletClientType: string;
  readOnly: boolean;
}

export interface LinkedRegentsDevice {
  deviceId: string;
  platform: string;
  label: string;
  boxPubKeyB64Url: string;
  lastSeenAtUnix: number;
}

export interface RegentsAccountSummary {
  privyUserId: string;
  handle: string | null;
  displayName: string | null;
  linkedWallets: LinkedPrivyWallet[];
  linkedDevices: LinkedRegentsDevice[];
}

export interface RegentsAccountStatusDto {
  connected: boolean;
  suspendedByProfile: boolean;
  allowedInCurrentProfile: boolean;
  profileNotice: string | null;
  deviceId: string | null;
  account: RegentsAccountSummary | null;
  sessionExpiresAtUnix: number | null;
}

export interface PendingDeviceLinkDto {
  linkId: string;
  shortCode: string;
  qrUrl: string;
  pollIntervalSeconds: number;
  expiresAtUnix: number;
  requestedScopes: string[];
}

export type DeviceLinkPollOutcomeDto =
  | { state: "pending"; expiresAtUnix: number }
  | { state: "approved"; deviceId: string; account: RegentsAccountSummary }
  | { state: "denied" }
  | { state: "expired" }
  | { state: "consumed" };

export interface RegentsAccountPollResultDto {
  poll: DeviceLinkPollOutcomeDto;
  status: RegentsAccountStatusDto;
}

// ---------------------------------------------------------------------------
// Regents iOS 3.0 Companion (`cloak-handoff` v2 — shared Windows + Linux)
// ---------------------------------------------------------------------------

export interface PhoneRemoteApprovalDto {
  id: string;
  kind: string;
  title: string;
  summary: string;
  amountMicroUsd: number;
  formattedAmount: string;
  sourceRail: string;
  destinationRail: string;
  reason: string;
  status: "pending" | "approved" | "rejected" | "expired" | "cancelled" | string;
  createdAt: string;
  expiresAt: string;
}

export interface PhoneTransferDto {
  id: string;
  threadId: string;
  title: string;
  messageCount: number;
  preview: string;
}

export interface PhoneCompanionStatusDto {
  available: boolean;
  deviceName: string;
  detectedLanOrigin: string | null;
  savedTailscaleOrigin: string | null;
  fingerprint: string;
  pairedDeviceName: string | null;
  pendingDeviceName: string | null;
  requestId: string | null;
  inviting: boolean;
  hasGuardianBundle: boolean;
  outboxCount: number;
  inbox: PhoneTransferDto[];
  approvals: PhoneRemoteApprovalDto[];
  problem: string | null;
}

export interface PhonePairingInviteDto {
  url: string;
  invite: string;
  lanOrigin: string | null;
  tailscaleOrigin: string | null;
  fingerprint: string;
  expiresAt: string;
}
