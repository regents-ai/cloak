// Shared TypeScript DTOs matching `shielded_wallet.rs` and `wallet/engine/src/protocol.rs` (`camelCase` JSON).
import type { SecretBackingDto } from "./cloak";
export type ShieldedWalletNetwork = "ethereum" | "arbitrum" | "polygon" | "base" | "arc" | "tempo" | "sepolia" | "testChain";
export type ShieldedChainId = 1 | 42161 | 137 | 8453 | 4217 | 5042 | 11155111 | 31337;
export type ShieldedBridgeRail = "cow" | "across" | "cctp" | "direct";
export type TransportMode = "offline" | "tor" | "torRequiredUnavailable" | "directDegraded";
export type ShieldedActionKind = "deposit" | "send" | "withdraw";
export type NoteLockState = "spendable" | "poiStandby" | "inFlightBroadcast" | "unconfirmedBlock";
export type PrivateAiFundingTarget = "zkapiEth" | "veniceBaseUsdc" | "boundlessTempoUsdce";
export type PrivacyPoolsOpKind = "deposit" | "private_transfer" | "relayed_withdraw" | "ragequit_public_exit";

type Phase2Res<T> = { status: "available" | "empty" | "unavailable"; reason: string | null } & T;
type StatusRes<T> = { status: string; reason: string | null } & T;
type OracleRef = { feedAddress: string; pairLabel: string; referenceRateDecimal: string; updatedAtUnix: number; heartbeatSeconds: number };
type RejItem = { code: string; message: string };
type HwCustody = { vendor: string; model: string; transport: string; firmwareVersion: string; appVersion: string | null; accountIndex: number; derivationPath: string; deviceAddress: string; disclosureSummary: string };

export interface ShieldedSnapshotDto {
  block: number;
  private: Array<{ token: string; symbol: string; decimals: number; available: string; pending: string }>;
  public: Array<{ token: string | null; symbol: string; decimals: number; amount: string }>;
}
export interface ShieldedOpenedDto {
  privateAddress: string; publicAddress: string | null; canSend: boolean; snapshot: ShieldedSnapshotDto | null;
  syncedCheckpointBlock?: number | null; poiPosture?: string | null;
  artifacts?: { ready: boolean; cachedCircuits: string[]; missingCircuits: string[] } | null;
}
export interface ShieldedWalletStatusDto {
  hasWallet: boolean; network: ShieldedWalletNetwork; transportMode: TransportMode;
  isOpen: boolean; opened: ShieldedOpenedDto | null; snapshot: ShieldedSnapshotDto | null;
  savedAt: string | null; sidecarVerified: boolean; sidecarMessage: string | null;
  locked?: boolean; lockReason?: string | null;
  secretBacking?: SecretBackingDto | null;
}
export type ShieldedAction = { kind: "deposit"; token: string | null; amount: string } | { kind: "send" | "withdraw"; token: string | null; amount: string; to: string };
export interface LeanPcsWhirRequestDto { numVariables: number; syntheticSeedTag?: number; witnessClassification?: "synthetic_test_fixture" | "real_wallet_note"; }
export type LeanPcsWhirResponseDto = StatusRes<{
  result: { isZeroKnowledge: boolean; numVariables: number; committedWords: number; claimWireBytes: number; commitTimeUs: number; openTimeUs: number; verifyTimeUs: number; verifiedByUpstreamWhir: boolean; peakRssBytes: number; warning: string } | null;
}>;
export type ShieldedBroadcastMode = "self_eoa" | "public_broadcaster" | "relay_adapt_7702";
export interface ShieldedBroadcasterSpecDto { url: string; railgunAddress: string; feeToken: string; feeAmount: string; maxFeeCap: string; }
export interface ShieldedRelayAdapt7702SpecDto { contract: string; builderRpc: string; maxCoinbaseTip: string; }
export interface ShieldedBroadcastOptionsDto {
  mode: ShieldedBroadcastMode;
  broadcaster?: ShieldedBroadcasterSpecDto;
  relayAdapt7702?: ShieldedRelayAdapt7702SpecDto;
}
export interface ShieldedQuoteHandleDto { quoteId: string; quote: { action: ShieldedAction; protocolFee: string; arrives: string; networkFee: string; transactions: unknown[] }; }
export interface ShieldedSentDto { transactions: string[]; snapshot: ShieldedSnapshotDto; }
export type ShieldedProgressEventDto = { kind: "block"; block: number; target: number } | { kind: "step"; step: string } | { kind: "artifact"; circuit: string; done: number; total: number } | { kind: "locked"; reason: string };
export interface PoolTokenStatsDto {
  tokenSymbol: string; poolBalanceDecimal: string; deposits24h: number; deposits30d: number; exits24h: number; exits30d: number; totalDeposits: number; totalExits: number;
  trees: Array<{ treeNumber: number; depositCount: number; fillPercent: number; isCurrent: boolean }>;
  sizeRanges: Array<{ minDecimal: string; maxDecimal: string; depositCount: number; exitCount: number }>;
  exactAmounts: Array<{ amountDecimal: string; depositCount: number; depositCount30d: number; exitCount: number; exitCount30d: number }>;
}
export interface PoolBucketDto { token: string | null; symbol: string; label: string; amountUnits: string; decimals: number; depositCount: number; withdrawCount: number; recent24hCount: number; }
export type PoolStatsResponseDto = Phase2Res<{
  network: string; asOfBlock: number | null; updatedAt: string | null; isStale: boolean; staleReason: string | null;
  buckets: PoolBucketDto[]; totalShieldedEvents: number; disclaimer: string; protocol?: string | null; tokenStats?: PoolTokenStatsDto[] | null; aspApprovedLeafCount?: number | null;
}>;
export interface ShieldedNoteDto { id: string; token: string; symbol: string; decimals: number; amountUnits: string; lockState: NoteLockState; lockReason: string; unlocksAt: string | null; blockNumber: number | null; commitmentShort: string | null; txHash: string | null; }
export type NotesAndUtxosResponseDto = Phase2Res<{ asOfBlock: number | null; notes: ShieldedNoteDto[] }>;
export interface ShieldedActivityEntryDto { id: string; timestamp: string; kind: string; token: string | null; symbol: string; decimals: number; amountUnits: string; feeUnits: string | null; counterparty: string | null; txHash: string | null; blockNumber: number | null; status: string; memo: string | null; }
export type ActivityHistoryResponseDto = Phase2Res<{ entries: ShieldedActivityEntryDto[] }>;
export interface SupportedChainInfoDto { chainId: ShieldedChainId; name: string; nativeSymbol: string; isTestnet: boolean; hasNativeRailgunPool: boolean; availableRails: ShieldedBridgeRail[]; supportedTokens: string[]; enabled: boolean; }
export type SupportedChainsResponseDto = Phase2Res<{ chains: SupportedChainInfoDto[]; isFallbackCatalog: boolean }>;
export interface PrivateSwapQuoteRequestDto { sourceChainId: ShieldedChainId; destinationChainId: ShieldedChainId; sellTokenSymbol: string; sellTokenAddress: string | null; buyTokenSymbol: string; buyTokenAddress: string | null; sellAmountDecimal: string; maxSlippageBps: number; preferredRail: ShieldedBridgeRail | null; recipientAddress: string | null; }
export type PrivateSwapQuoteResponseDto = Phase2Res<{
  quote: { quoteId: string; rail: ShieldedBridgeRail; sourceChainId: ShieldedChainId; destinationChainId: ShieldedChainId; sellTokenSymbol: string; sellTokenAddress: string | null; buyTokenSymbol: string; buyTokenAddress: string | null; sellAmountDecimal: string; expectedBuyAmountDecimal: string; minBuyAmountDecimal: string; feeDecimal: string; slippageBps: number; priceImpactBps: number; chainlinkOracle: OracleRef; isolatedTorCircuitId: string | null; recipientAddress: string | null; expiresAtUnix: number; exactQuoteSha256: string } | null;
  verification: { approved: boolean; reasons: RejItem[]; oracleDeviationBps: number | null } | null;
}>;
export interface PrivateSwapExecuteRequestDto { quoteId: string; exactQuoteSha256: string; isolatedTorCircuitId: string | null; }
export interface PrivateSwapExecuteResponseDto { quoteId: string; exactQuoteSha256: string; txHash: string; status: string; destinationDepositAddress?: string | null; activationTxHash?: string | null; }
export interface PrivateAiFundQuoteRequestDto { target: PrivateAiFundingTarget; sourceChainId: ShieldedChainId; sourceTokenSymbol: string; sourceTokenAddress: string | null; sourceAmountDecimal: string; maxSlippageBps: number; requireIsolatedTorCircuit: boolean; destinationDepositAddress?: string | null; }
export type PrivateAiFundQuoteResponseDto = Phase2Res<{
  quote: { quoteId: string; target: PrivateAiFundingTarget; sourceChainId: ShieldedChainId; destinationChainId: ShieldedChainId; sourceTokenSymbol: string; sourceTokenAddress: string | null; sourceAmountDecimal: string; destinationTokenSymbol: string; freshEphemeralAddress: string; addressIndex: number; isolatedTorCircuitId: string; routeSummary: string; estimatedAiCreditsUsd: string; minReceivedDecimal: string; feeDecimal: string; chainlinkReferenceRateDecimal: string; chainlinkOracle: OracleRef; expiresAtUnix: number; exactQuoteSha256: string; privacyGuarantees: string[]; residualRisks: string[]; destinationDepositAddress?: string | null } | null;
  verification: { approved: boolean; reasons: RejItem[] } | null;
}>;
export interface PrivateAiFundExecuteRequestDto { quoteId: string; exactQuoteSha256: string; freshEphemeralAddress: string; isolatedTorCircuitId: string; }
export interface PrivateAiFundExecuteResponseDto extends PrivateSwapExecuteResponseDto { freshEphemeralAddress: string; }
export interface HardwareDeviceDto {
  deviceId: string;
  vendor: string;
  model: string;
  transport: string;
  firmwareVersion: string | null;
  appVersion: string | null;
  versionAllowed: boolean;
  versionVerified?: boolean;
  blockReason: string | null;
  deviceAddress?: string | null;
}
export type HardwareDevicesResponseDto = StatusRes<{
  engineSupported: boolean; usbOnly: boolean; bluetoothBlocked: boolean; custodyModel: string; challengeMessage: string; derivationPath: string;
  minimumVersions: Record<"ledgerEthereumApp" | "ledgerNanoSPlus" | "ledgerNanoX" | "ledgerStax" | "ledgerFlex" | "trezorOne" | "trezorModelT" | "trezorSafe3" | "trezorSafe5", string>;
  devices: HardwareDeviceDto[]; disclosureSummary: string; activeCustody: HwCustody | null;
}>;
export interface HardwareDeriveRequestDto { vendor: string; model: string; transport: string; firmwareVersion: string; appVersion: string | null; accountIndex: number; deviceAddress: string; signatureHex: string; disclosureAcknowledged: boolean; }
export interface HardwareDeriveResultDto { walletId: string; privateAddress: string; publicAddress: string; custody: HwCustody; }
export interface EphemeralVaultStatusDto { addressIndex: number; ephemeralAddress: string; target: string; destinationChainId: number; tokenSymbol: string; fundedAmountDecimal: string; liveUsdcDecimal: string; liveEthDecimal: string; liveWethDecimal?: string | null; polledChainId?: number | null; balanceReadFailed?: boolean; canSweepOnActiveNetwork?: boolean | null; sweepBlockedReason?: string | null; destinationDepositAddress: string | null; activationTxHash: string | null; status: "funded" | "activated" | "swept" | string; sweepTxHash: string | null; }
export type EphemeralVaultsResponseDto = StatusRes<{ vaults: EphemeralVaultStatusDto[] }>;
export interface SweepEphemeralRequestDto { addressIndex: number; destinationPrivateAddress?: string | null; }
export interface SweepEphemeralResponseDto { addressIndex: number; ephemeralAddress: string; sweptTokenSymbol: string; sweptAmountDecimal: string; destinationPrivateAddress: string; destinationProtocol?: string | null; txHash: string; status: string; settlementStatus?: string | null; }
export interface PrivacyAuditReportDto {
  chainId: number; auditedAtUnix: number; stateFileEncryptedV2: boolean; statePermissionsOctal: string; opaqueStateFilename: boolean;
  artifactsVerifiedCount: number; artifactsTotalPinned: number; tamperedArtifactPaths: string[]; rpcQuorumCount: number;
  rpcQuorumAgreed: boolean; chainlinkLive: boolean; ethUsdPrice: string | null; usdcUsdPrice: string | null;
  oracleAgeSeconds: number | null; poiPosture: string; poiSynced?: boolean | null; tlsResumptionDisabled: boolean; ephemeralVaultCount: number;
  ephemeralReuseCount: number; mainEoaCollisionCount: number; consumedQuoteCount: number;
  syncCacheInstalled?: boolean | null; syncCacheFinalizedBlock?: number | null; eip7702CollisionGuardEnabled?: boolean | null; rawTailCallsBlocked?: boolean | null;
  cryptoPosture?: Record<"accountAuthorization" | "applicationProofAndWrapper" | "privacyRailSpendAuth" | "noteEncryption" | "recoveryAndUpgradeAuthority", string> | null;
  networkPrivacyInventory?: { tlsResumptionDisabled: boolean; isolatedTorRequestClasses: string[] } | null;
}
export type PrivacyAuditResponseDto = StatusRes<{ report: PrivacyAuditReportDto | null }>;
export interface StealthAddressInfoDto { chainId?: number; stealthMetaAddressUri?: string | null; status?: string; reason?: string | null; }
export interface Bn254AdvisoryDto { title: string; summary: string; guidance: string; migrationStatus: string; }
export interface PrivacyPoolsRouteDto { kind: "directPoolAsset" | "yieldShareWrapped" | string; symbol?: string; external_symbol?: string; externalSymbol?: string; share_symbol?: string; shareSymbol?: string; decimals?: number; }
export interface PrivacyPoolsLiveStateDto {
  supportedOnChain: boolean; chainId?: number; chainName?: string; workerAvailable?: boolean; workerHint?: string;
  artifactsReady?: boolean; cachedCircuits?: string[]; missingCircuits?: string[]; syncedBlock?: number;
  verifierCodehashVerified?: boolean; relayerProcessorVerified?: boolean; perTxTorIsolated?: boolean;
  routes?: PrivacyPoolsRouteDto[];
  notes?: Array<{ commitmentPrefix: string; commitment: string; label: string; assetSymbol: string; amountDecimal: string; status: "asp_screening_pending" | "asp_approved_spendable" | "in_flight" | "spent" | "ragequit_exited" | string; spendable: boolean; ragequitEligible: boolean; depositTxHash?: string | null }>;
  inFlightOps?: Array<{ opId: string; kind: PrivacyPoolsOpKind; status: string; txHash?: string | null }>;
  spendableByAsset?: Record<string, string>; pendingByAsset?: Record<string, string>;
  aspLeafCount?: number;
  lastVerifiedAspRoot?: string;
  keystoreRegistered?: boolean;
  viewingPublicKey?: string | null;
  treesLoadedInMemory?: boolean;
  maxSpendableNoteByAsset?: Record<string, string>;
  nextAction?: string | null;
  poolStats?: PoolStatsResponseDto | null;
  status?: string;
  reason?: string | null;
}
export interface PrivacyPoolsPrepareRequestDto { kind: PrivacyPoolsOpKind; assetSymbol: string; amountDecimal: string; recipient?: string | null; noteCommitment?: string | null; preferYieldRoute?: boolean; }
export interface PrivacyPoolsPreparedPlanDto { opId: string; chainId: number; kind: PrivacyPoolsOpKind; assetSymbol: string; routeLabel: string; amountDecimal: string; recipient?: string | null; feeDecimal: string; feeSymbol: string; expiresAtUnix: number; planSha256: string; privacyImpactSummary: string; torCircuitScope: string; requiresRagequitAck: boolean; }
export interface PrivacyPoolsExecuteRequestDto { opId: string; planSha256: string; explicitRagequitAck?: boolean; }
export interface PrivacyPoolsExecutedReplyDto { opId: string; txHash: string; status: string; torCircuitScope: string; state: PrivacyPoolsLiveStateDto; }

export type ClearSignRiskSeverity = "info" | "warning" | "high" | "critical";
export interface ClearSignRiskFlagDto { severity: ClearSignRiskSeverity; code: string; title: string; detail: string; }
export interface ClearSignUnsignedTxDto {
  chainId: number; nonce: number; maxPriorityFeePerGasWei: string; maxFeePerGasWei: string;
  gasLimit: number; to: string; valueWei: string; dataHex: string; from?: string | null; ensName?: string | null;
}
export interface ClearSignDecodedIntentDto {
  protocol: string; action: string; summary: string; selectorHex: string; target: string;
  targetLabel?: string | null; spenderOrRecipient?: string | null; tokenSymbol?: string | null;
  amountRaw?: string | null; amountFormatted?: string | null; verifiedDescriptor: boolean;
  blindCalldataWarning: boolean; subcalls?: ClearSignDecodedIntentDto[];
}
export interface ClearSignHumanIntentDto {
  actionSummary: string; chainId: number; recipientDisplay: string; assetSymbol: string;
  amountDecimal: string; maxNetworkFeeWei: string; protocolProfileId: string;
}
export interface ClearSignReviewBindingDto {
  chainId: number; txSigningHashHex: string; txFieldsDigestHex: string;
  localClearSigningDigestHex: string; humanIntent: ClearSignHumanIntentDto;
  requiresExplicitRiskAck?: boolean;
}
export interface ClearSignSimulationReportDto {
  status: string; routedViaTor: boolean; recipientIsContract?: boolean | null;
  ensResolvedAddress?: string | null; revertReason?: string | null;
  tokenBalanceRaw?: string | null; currentAllowanceRaw?: string | null; outflowSummary: string;
}
type ClearSignReviewCore = {
  decoded: ClearSignDecodedIntentDto; risks: ClearSignRiskFlagDto[];
  binding: ClearSignReviewBindingDto; requiresExplicitRiskAck: boolean;
};
type TxBroadcastResultCore = {
  status: "confirmed" | "reverted" | "submitted"; chainId: number; txHash: string;
  routedViaTor: boolean; actionSummary: string;
};
export interface ClearSignPreviewResponseDto extends ClearSignReviewCore {
  simulation?: ClearSignSimulationReportDto | null;
}
export interface WalletAllowanceEntryDto {
  chainId: number; token: string; tokenSymbol: string; tokenDecimals: number;
  spender: string; spenderLabel: string; allowanceRaw: string; allowanceFormatted: string;
  isUnlimited: boolean; ownerBalanceRaw?: string | null;
}
export interface WalletAllowanceScanResponseDto { chainId: number; owner: string; routedViaTor: boolean; allowances: WalletAllowanceEntryDto[]; }
export interface WalletAllowanceRevokeBuildResponseDto { tx: ClearSignUnsignedTxDto; preview: ClearSignPreviewResponseDto; }
export interface Eip1559SignAndBroadcastRequestDto {
  tx: ClearSignUnsignedTxDto; binding: ClearSignReviewBindingDto; allowMainnet: boolean;
  riskAcknowledged: boolean; hardwareSignatureHex?: string | null; hardwareSignerAddress?: string | null;
}
export interface Eip1559SignAndBroadcastResponseDto extends TxBroadcastResultCore {
  signerAddress: string; signerMode: string; reviewBindingDigestHex: string;
}
export interface SafeTxInputDto {
  chainId: number; safeAddress: string; to: string; valueWei: string; dataHex: string; operation: number;
  safeTxGas: string; baseGas: string; gasPrice: string; gasToken: string; refundReceiver: string; nonce: number;
}
export interface SafePolicyDecisionDto {
  allowedWithinDailyCap: boolean; requiresOwnerQuorum: boolean; blocked: boolean;
  signerTier: string; reason?: string | null;
}
export interface SafeTxPreviewResponseDto extends ClearSignReviewCore {
  domainSeparatorHex: string; structHashHex: string; safeTxHashHex: string;
  policyDecision?: SafePolicyDecisionDto | null;
}
export interface SafeStateResponseDto {
  chainId: number; safeAddress: string; nonce: number; threshold: number; owners: string[]; routedViaTor: boolean;
}
export interface SafeTxExecuteResponseDto extends TxBroadcastResultCore {
  safeAddress: string; safeTxHashHex: string; nonce: number; signers: string[];
}
export interface DefiStateFieldDto { label: string; value: string; }
export interface DefiReadStateResponseDto {
  module: string; chainId: number; owner: string; routedViaTor: boolean; summary: string; fields: DefiStateFieldDto[];
}
export interface DefiBuildPlanResponseDto {
  module: string; action: string; executionMode: "eoa" | "safe_vault"; atomicBatch: boolean;
  tx?: ClearSignUnsignedTxDto | null; clearSignPreview?: ClearSignPreviewResponseDto | null;
  safeTx?: SafeTxInputDto | null; safePreview?: SafeTxPreviewResponseDto | null;
  orderHashHex?: string | null; notes: string[];
}
export interface HardwareSignTxResponseDto {
  vendor: string;
  model: string;
  transport: string;
  derivationPath: string;
  signingKind: string;
  signingHashHex: string;
  reviewBindingDigestHex: string;
  hidPacketsHex: string[];
  signatureVerified: boolean;
  verifiedSigner?: string | null;
  signatureHex?: string | null;
  disclosureSummary: string;
}
export interface AgentWalletProposalDto {
  proposalId: string;
  kind: "erc20_revoke" | "safe_exec" | "evm_call" | string;
  chainId: number;
  targetAddress: string;
  spenderAddress?: string | null;
  safeAddress?: string | null;
  safeNonce?: number | null;
  safeOperation?: number | null;
  valueWei?: string | null;
  calldataHex?: string | null;
  summary?: string | null;
  callerLabel?: string | null;
  createdAt?: string | null;
}
