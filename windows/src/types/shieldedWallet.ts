// Shared TypeScript DTOs matching `shielded_wallet.rs` and `wallet/engine/src/protocol.rs` (`camelCase` JSON).
export type ShieldedWalletNetwork = "ethereum" | "arbitrum" | "polygon" | "base" | "arc" | "tempo" | "sepolia" | "testChain";
export type ShieldedChainId = 1 | 42161 | 137 | 8453 | 4217 | 5042 | 11155111 | 31337;
export type ShieldedBridgeRail = "cow" | "across" | "cctp" | "direct";
export type TransportMode = "offline" | "tor" | "torRequiredUnavailable" | "directDegraded";
export type ShieldedActionKind = "deposit" | "send" | "withdraw";
export type Phase2DataStatus = "available" | "empty" | "unavailable";
export type NoteLockState = "spendable" | "poiStandby" | "inFlightBroadcast" | "unconfirmedBlock";
export type PrivateAiFundingTarget = "zkapiEth" | "veniceBaseUsdc" | "boundlessTempoUsdce";

type Phase2Res<T> = { status: Phase2DataStatus; reason: string | null } & T;
type StatusRes<T> = { status: string; reason: string | null } & T;

export interface ShieldedWalletDevStatusDto {
  enabled: boolean; devToggleAvailable: boolean; gateSource: string; sidecarPresent: boolean; sidecarVerified: boolean;
  sidecarMessage: string | null; transportMode: TransportMode; torSocksAddr: string | null;
}
export interface ShieldedPrivateBalanceDto { token: string; symbol: string; decimals: number; available: string; pending: string; }
export interface ShieldedPublicBalanceDto { token: string | null; symbol: string; decimals: number; amount: string; }
export interface ShieldedSnapshotDto { block: number; private: ShieldedPrivateBalanceDto[]; public: ShieldedPublicBalanceDto[]; }
export interface ShieldedArtifactsSummaryDto { ready: boolean; cachedCircuits: string[]; missingCircuits: string[]; }
export interface ShieldedOpenedDto {
  walletID: string; privateAddress: string; publicAddress: string | null; canSend: boolean; snapshot: ShieldedSnapshotDto | null;
  syncedCheckpointBlock?: number | null; poiPosture?: string | null; artifacts?: ShieldedArtifactsSummaryDto | null;
}
export interface ShieldedWalletStatusDto {
  devEnabled: boolean; hasWallet: boolean; network: ShieldedWalletNetwork; transportMode: TransportMode; torSocksAddr: string | null;
  isOpen: boolean; opened: ShieldedOpenedDto | null; snapshot: ShieldedSnapshotDto | null; savedAt: string | null;
  sidecarPresent: boolean; sidecarVerified: boolean; sidecarMessage: string | null;
  locked?: boolean; lockReason?: string | null;
}
export type ShieldedAction =
  | { kind: "deposit"; token: string | null; amount: string }
  | { kind: "send" | "withdraw"; token: string | null; amount: string; to: string };
export interface ShieldedGasDto { gasLimit: string; maxFeePerGas: string; maxPriorityFeePerGas: string; }
export interface ShieldedCryptoPostureDto { accountAuthorization: string; applicationProofAndWrapper: string; privacyRailSpendAuth: string; noteEncryption: string; recoveryAndUpgradeAuthority: string; }
export interface NetworkPrivacyInventoryDto { tlsResumptionDisabled: boolean; zeroWitnessEgressGuard: boolean; isolatedTorRequestClasses: string[]; }
export interface LeanPcsWhirRequestDto { numVariables: number; syntheticSeedTag?: number; witnessClassification?: "synthetic_test_fixture" | "real_wallet_note"; }
export interface LeanPcsWhirTelemetryDto {
  profileId: string; hidingMode: string; isZeroKnowledge: boolean; numVariables: number; committedWords: number;
  claimWireBytes: number; claimHashHex: string; commitTimeUs: number; openTimeUs: number; verifyTimeUs: number;
  streamElements: number; merkleBatchCount: number; verifiedByUpstreamWhir: boolean; peakRssBytes: number; warning: string;
}
export type LeanPcsWhirResponseDto = StatusRes<{ result: LeanPcsWhirTelemetryDto | null }>;
export interface ShieldedQuoteDto { action: ShieldedAction; protocolFee: string; arrives: string; networkFee: string; transactions: ShieldedGasDto[]; }
export interface ShieldedQuoteHandleDto { quoteId: string; quote: ShieldedQuoteDto; }
export interface ShieldedSentDto { transactions: string[]; snapshot: ShieldedSnapshotDto; }
export type ShieldedProgressEventDto =
  | { kind: "block"; block: number; target: number }
  | { kind: "step"; step: string }
  | { kind: "artifact"; circuit: string; done: number; total: number }
  | { kind: "locked"; reason: string };
export interface PoolTreeStatDto { treeNumber: number; depositCount: number; fillPercent: number; isCurrent: boolean; }
export interface PoolSizeRangeBucketDto { minDecimal: string; maxDecimal: string; depositCount: number; exitCount: number; byTree?: Record<string, number>; }
export interface PoolExactAmountStatDto { amountDecimal: string; depositCount: number; depositCount30d: number; exitCount: number; exitCount30d: number; depositsByTree?: Record<string, number>; }
export interface PoolTokenStatsDto {
  tokenSymbol: string; poolBalanceDecimal: string; deposits24h: number; deposits30d: number; exits24h: number; exits30d: number;
  totalDeposits: number; totalExits: number; trees: PoolTreeStatDto[]; sizeRanges: PoolSizeRangeBucketDto[]; exactAmounts: PoolExactAmountStatDto[];
}
export interface PoolBucketDto {
  token: string | null; symbol: string; label: string; amountUnits: string; decimals: number;
  depositCount: number; withdrawCount: number; recent24hCount: number;
}
export type PoolStatsResponseDto = Phase2Res<{
  network: string; asOfBlock: number | null; updatedAt: string | null; isStale: boolean; staleReason: string | null;
  buckets: PoolBucketDto[]; totalShieldedEvents: number; disclaimer: string;
  protocol?: string | null; tokenStats?: PoolTokenStatsDto[] | null; aspApprovedLeafCount?: number | null;
}>;
export interface ShieldedNoteDto {
  id: string; token: string; symbol: string; decimals: number; amountUnits: string; lockState: NoteLockState;
  lockReason: string; unlocksAt: string | null; blockNumber: number | null; commitmentShort: string | null; txHash: string | null;
}
export type NotesAndUtxosResponseDto = Phase2Res<{ asOfBlock: number | null; notes: ShieldedNoteDto[] }>;
export interface ShieldedActivityEntryDto {
  id: string; timestamp: string; kind: string; token: string | null; symbol: string; decimals: number; amountUnits: string;
  feeUnits: string | null; counterparty: string | null; txHash: string | null; blockNumber: number | null; status: string; memo: string | null;
}
export type ActivityHistoryResponseDto = Phase2Res<{ entries: ShieldedActivityEntryDto[] }>;
export interface SupportedChainInfoDto {
  chainId: ShieldedChainId; name: string; nativeSymbol: string; isTestnet: boolean; hasNativeRailgunPool: boolean;
  availableRails: ShieldedBridgeRail[]; supportedTokens: string[]; enabled: boolean;
}
export type SupportedChainsResponseDto = Phase2Res<{ chains: SupportedChainInfoDto[]; isFallbackCatalog: boolean }>;
export interface ChainlinkOracleReferenceDto { feedAddress: string; pairLabel: string; referenceRateDecimal: string; updatedAtUnix: number; heartbeatSeconds: number; roundId: string | null; }
export interface Phase3RejectionItemDto { code: string; message: string; }
export interface PrivateSwapQuoteRequestDto {
  sourceChainId: ShieldedChainId; destinationChainId: ShieldedChainId; sellTokenSymbol: string; sellTokenAddress: string | null;
  buyTokenSymbol: string; buyTokenAddress: string | null; sellAmountDecimal: string; maxSlippageBps: number;
  preferredRail: ShieldedBridgeRail | null; recipientAddress: string | null;
}
export interface PrivateSwapQuoteDto {
  quoteId: string; rail: ShieldedBridgeRail; sourceChainId: ShieldedChainId; destinationChainId: ShieldedChainId;
  sellTokenSymbol: string; sellTokenAddress: string | null; buyTokenSymbol: string; buyTokenAddress: string | null;
  sellAmountDecimal: string; expectedBuyAmountDecimal: string; minBuyAmountDecimal: string; feeDecimal: string;
  slippageBps: number; priceImpactBps: number; chainlinkOracle: ChainlinkOracleReferenceDto; isolatedTorCircuitId: string | null;
  routerAddress: string | null; recipientAddress: string | null; expiresAtUnix: number; exactQuoteSha256: string;
}
export interface PrivateSwapVerificationDto { approved: boolean; reasons: Phase3RejectionItemDto[]; verifiedQuoteSha256: string | null; oracleDeviationBps: number | null; }
export type PrivateSwapQuoteResponseDto = Phase2Res<{ quote: PrivateSwapQuoteDto | null; verification: PrivateSwapVerificationDto | null }>;
export interface PrivateSwapExecuteRequestDto { quoteId: string; exactQuoteSha256: string; isolatedTorCircuitId: string | null; }
export interface PrivateSwapExecuteResponseDto {
  quoteId: string; exactQuoteSha256: string; txHash: string; status: string; submittedAtUnix: number;
  destinationDepositAddress?: string | null; activationTxHash?: string | null; activationStatus?: string | null;
}
export interface PrivateAiFundQuoteRequestDto {
  target: PrivateAiFundingTarget; sourceChainId: ShieldedChainId; sourceTokenSymbol: string; sourceTokenAddress: string | null;
  sourceAmountDecimal: string; maxSlippageBps: number; requireIsolatedTorCircuit: boolean; destinationDepositAddress?: string | null;
}
export interface PrivateAiFundQuoteDto {
  quoteId: string; target: PrivateAiFundingTarget; sourceChainId: ShieldedChainId; destinationChainId: ShieldedChainId;
  sourceTokenSymbol: string; sourceTokenAddress: string | null; sourceAmountDecimal: string; destinationTokenSymbol: string;
  freshEphemeralAddress: string; addressIndex: number; isolatedTorCircuitId: string; routeSummary: string;
  estimatedAiCreditsUsd: string; minReceivedDecimal: string; feeDecimal: string; chainlinkReferenceRateDecimal: string;
  chainlinkOracle: ChainlinkOracleReferenceDto; expiresAtUnix: number; exactQuoteSha256: string;
  privacyGuarantees: string[]; residualRisks: string[]; destinationDepositAddress?: string | null;
}
export interface PrivateAiFundVerificationDto { approved: boolean; reasons: Phase3RejectionItemDto[]; verifiedQuoteSha256: string | null; normalizedEphemeralAddress: string | null; }
export type PrivateAiFundQuoteResponseDto = Phase2Res<{ quote: PrivateAiFundQuoteDto | null; verification: PrivateAiFundVerificationDto | null }>;
export interface PrivateAiFundExecuteRequestDto { quoteId: string; exactQuoteSha256: string; freshEphemeralAddress: string; isolatedTorCircuitId: string; }
export interface PrivateAiFundExecuteResponseDto extends PrivateSwapExecuteResponseDto { freshEphemeralAddress: string; }
export interface HardwareMinimumVersionsDto {
  ledgerEthereumApp: string; ledgerNanoSPlus: string; ledgerNanoX: string; ledgerStax: string; ledgerFlex: string;
  trezorOne: string; trezorModelT: string; trezorSafe3: string; trezorSafe5: string;
}
export interface HardwareDeviceDto {
  deviceId: string; vendor: string; model: string; transport: string; firmwareVersion: string | null;
  appVersion: string | null; versionAllowed: boolean; blockReason: string | null;
}
export interface HardwareCustodyMetadataDto {
  custodyModel: string; vendor: string; model: string; transport: string; firmwareVersion: string; appVersion: string | null;
  accountIndex: number; derivationPath: string; deviceAddress: string; derivedAtUnix: number; disclosureSummary: string;
}
export type HardwareDevicesResponseDto = StatusRes<{
  engineSupported: boolean; usbOnly: boolean; bluetoothBlocked: boolean; custodyModel: string; challengeMessage: string;
  derivationPath: string; minimumVersions: HardwareMinimumVersionsDto; devices: HardwareDeviceDto[];
  disclosureSummary: string; activeCustody: HardwareCustodyMetadataDto | null;
}>;
export interface HardwareDeriveRequestDto {
  vendor: string; model: string; transport: string; firmwareVersion: string; appVersion: string | null;
  accountIndex: number; deviceAddress: string; signatureHex: string; disclosureAcknowledged: boolean;
}
export interface HardwareDeriveResultDto { walletId: string; privateAddress: string; publicAddress: string; custody: HardwareCustodyMetadataDto; }
export interface EphemeralVaultStatusDto {
  addressIndex: number; ephemeralAddress: string; target: string; destinationChainId: number; tokenSymbol: string;
  fundedAmountDecimal: string; liveUsdcDecimal: string; liveEthDecimal: string; fundingTxHash: string;
  destinationDepositAddress: string | null; activationTxHash: string | null; activationStatus: string | null;
  createdAtUnix: number; status: "funded" | "activated" | "swept" | string; sweepTxHash: string | null;
}
export type EphemeralVaultsResponseDto = StatusRes<{ vaults: EphemeralVaultStatusDto[] }>;
export interface SweepEphemeralRequestDto { addressIndex: number; destinationPrivateAddress?: string | null; }
export interface SweepEphemeralResponseDto {
  addressIndex: number; ephemeralAddress: string; sweptTokenSymbol: string; sweptAmountDecimal: string;
  destinationPrivateAddress: string; txHash: string; status: string;
}
export interface PrivacyAuditReportDto {
  chainId: number; auditedAtUnix: number; stateFileEncryptedV2: boolean; statePermissionsOctal: string; opaqueStateFilename: boolean;
  artifactsVerifiedCount: number; artifactsTotalPinned: number; tamperedArtifactPaths: string[]; rpcQuorumCount: number;
  rpcQuorumAgreed: boolean; chainlinkLive: boolean; ethUsdPrice: string | null; usdcUsdPrice: string | null;
  oracleAgeSeconds: number | null; poiPosture: string; tlsResumptionDisabled: boolean; ephemeralVaultCount: number;
  ephemeralReuseCount: number; mainEoaCollisionCount: number; consumedQuoteCount: number;
  cryptoPosture?: ShieldedCryptoPostureDto | null; networkPrivacyInventory?: NetworkPrivacyInventoryDto | null;
}
export type PrivacyAuditResponseDto = StatusRes<{ report: PrivacyAuditReportDto | null }>;

export interface StealthAddressInfoDto {
  schemaVersion?: string; chainId?: number; schemeId?: number; stealthMetaAddressUri?: string | null;
  spendingPubkeyHex?: string; viewingPubkeyHex?: string; stealthStartBlock?: number;
  announcerAddress?: string; registryAddress?: string; atomicAnnounceEnforced?: boolean; status?: string; reason?: string | null;
}
export interface Bn254AdvisoryDto {
  advisoryDate: string; affectedProtocols: string[]; title: string; summary: string; guidance: string; migrationStatus: string; referenceUrl: string;
}
export type PrivacyPoolsOpKind = "deposit" | "private_transfer" | "relayed_withdraw" | "ragequit_public_exit";
export type PrivacyPoolsNoteStatus = "asp_screening_pending" | "asp_approved_spendable" | "in_flight" | "spent" | "ragequit_exited" | string;
export interface PrivacyPoolsRouteDto {
  kind: "directPoolAsset" | "yieldShareWrapped" | string;
  symbol?: string; external_symbol?: string; externalSymbol?: string; share_symbol?: string; shareSymbol?: string;
  decimals?: number; external_decimals?: number; externalDecimals?: number;
  vetting_fee_bps?: number; vettingFeeBps?: number;
  min_amount_raw?: string; minAmountRaw?: string; min_share_amount_raw?: string; minShareAmountRaw?: string;
}
export interface PrivacyPoolsNoteDto {
  commitmentPrefix: string; commitment: string; label: string; assetSymbol: string; amountDecimal: string;
  status: PrivacyPoolsNoteStatus; spendable: boolean; ragequitEligible: boolean;
  depositTxHash?: string | null; createdAtUnix: number;
}
export interface PrivacyPoolsRecoveryRowDto { opId: string; kind: PrivacyPoolsOpKind; status: string; txHash?: string | null; createdAtUnix: number; }
export interface PrivacyPoolsLiveStateDto {
  supportedOnChain: boolean; chainId?: number; chainName?: string; workerAvailable?: boolean; workerHint?: string;
  artifactsReady?: boolean; cachedCircuits?: string[]; missingCircuits?: string[]; syncedBlock?: number;
  lastVerifiedAspRoot?: string; verifierCodehashVerified?: boolean; relayerProcessorVerified?: boolean;
  perTxTorIsolated?: boolean; routes?: PrivacyPoolsRouteDto[]; notes?: PrivacyPoolsNoteDto[];
  inFlightOps?: PrivacyPoolsRecoveryRowDto[]; spendableByAsset?: Record<string, string>; pendingByAsset?: Record<string, string>;
  aspLeafCount?: number; poolStats?: PoolStatsResponseDto | null; status?: string; reason?: string | null;
}
export interface PrivacyPoolsPrepareRequestDto {
  kind: PrivacyPoolsOpKind; assetSymbol: string; amountDecimal: string;
  recipient?: string | null; noteCommitment?: string | null; preferYieldRoute?: boolean;
}
export interface PrivacyPoolsPreparedPlanDto {
  opId: string; chainId: number; kind: PrivacyPoolsOpKind; assetSymbol: string; routeLabel: string; amountDecimal: string;
  recipient?: string | null; processorAddress: string; feeDecimal: string; feeSymbol: string;
  expiresAtUnix: number; planSha256: string; privacyImpactSummary: string; torCircuitScope: string; requiresRagequitAck: boolean;
}
export interface PrivacyPoolsExecuteRequestDto { opId: string; planSha256: string; explicitRagequitAck?: boolean; }
export interface PrivacyPoolsExecutedReplyDto { opId: string; txHash: string; status: string; torCircuitScope: string; state: PrivacyPoolsLiveStateDto; }
