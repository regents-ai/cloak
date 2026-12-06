/**
 * Shared TypeScript DTOs matching `windows/src-tauri/src/shielded_wallet.rs`
 * and `wallet/engine/src/protocol.rs` verbatim (`camelCase` JSON).
 */

export type ShieldedWalletNetwork =
  | "ethereum"
  | "arbitrum"
  | "polygon"
  | "base"
  | "arc"
  | "tempo"
  | "sepolia"
  | "testChain";

export type ShieldedChainId =
  | 1
  | 42161
  | 137
  | 8453
  | 4217
  | 5042
  | 11155111
  | 31337;

export type ShieldedBridgeRail = "cow" | "across" | "cctp" | "direct";

export type TransportMode =
  | "offline"
  | "tor"
  | "torRequiredUnavailable"
  | "directDegraded";

export interface ShieldedWalletDevStatusDto {
  enabled: boolean;
  devToggleAvailable: boolean;
  gateSource: string;
  sidecarPresent: boolean;
  sidecarVerified: boolean;
  sidecarMessage: string | null;
  transportMode: TransportMode;
  torSocksAddr: string | null;
}

export interface ShieldedPrivateBalanceDto {
  token: string;
  symbol: string;
  decimals: number;
  available: string;
  pending: string;
}

export interface ShieldedPublicBalanceDto {
  token: string | null;
  symbol: string;
  decimals: number;
  amount: string;
}

export interface ShieldedSnapshotDto {
  block: number;
  private: ShieldedPrivateBalanceDto[];
  public: ShieldedPublicBalanceDto[];
}

export interface ShieldedOpenedDto {
  walletID: string;
  privateAddress: string;
  publicAddress: string | null;
  canSend: boolean;
  snapshot: ShieldedSnapshotDto | null;
}

export interface ShieldedWalletStatusDto {
  devEnabled: boolean;
  hasWallet: boolean;
  network: ShieldedWalletNetwork;
  transportMode: TransportMode;
  torSocksAddr: string | null;
  isOpen: boolean;
  opened: ShieldedOpenedDto | null;
  snapshot: ShieldedSnapshotDto | null;
  savedAt: string | null;
  sidecarPresent: boolean;
  sidecarVerified: boolean;
  sidecarMessage: string | null;
}

export type ShieldedActionKind = "deposit" | "send" | "withdraw";

export type ShieldedAction =
  | { kind: "deposit"; token: string | null; amount: string }
  | { kind: "send"; token: string | null; amount: string; to: string }
  | { kind: "withdraw"; token: string | null; amount: string; to: string };

export interface ShieldedGasDto {
  gasLimit: string;
  maxFeePerGas: string;
  maxPriorityFeePerGas: string;
}

export interface ShieldedCryptoPostureDto {
  accountAuthorization: string;
  applicationProofAndWrapper: string;
  privacyRailSpendAuth: string;
  noteEncryption: string;
  recoveryAndUpgradeAuthority: string;
}

export interface NetworkPrivacyInventoryDto {
  tlsResumptionDisabled: boolean;
  zeroWitnessEgressGuard: boolean;
  isolatedTorRequestClasses: string[];
}

export interface LeanPcsWhirRequestDto {
  numVariables: number;
  syntheticSeedTag?: number;
  witnessClassification?: "synthetic_test_fixture" | "real_wallet_note";
}

export interface LeanPcsWhirTelemetryDto {
  profileId: string;
  hidingMode: string;
  isZeroKnowledge: boolean;
  numVariables: number;
  committedWords: number;
  claimWireBytes: number;
  claimHashHex: string;
  commitTimeUs: number;
  openTimeUs: number;
  verifyTimeUs: number;
  streamElements: number;
  merkleBatchCount: number;
  verifiedByUpstreamWhir: boolean;
  peakRssBytes: number;
  warning: string;
}

export interface LeanPcsWhirResponseDto {
  status: string;
  reason: string | null;
  result: LeanPcsWhirTelemetryDto | null;
}

export interface ShieldedQuoteDto {
  action: ShieldedAction;
  protocolFee: string;
  arrives: string;
  networkFee: string;
  transactions: ShieldedGasDto[];
}

export interface ShieldedQuoteHandleDto {
  quoteId: string;
  quote: ShieldedQuoteDto;
}

export interface ShieldedSentDto {
  transactions: string[];
  snapshot: ShieldedSnapshotDto;
}

export type ShieldedProgressEventDto =
  | { kind: "block"; block: number; target: number }
  | { kind: "step"; step: string };

export type Phase2DataStatus = "available" | "empty" | "unavailable";

export interface PoolBucketDto {
  token: string | null;
  symbol: string;
  label: string;
  amountUnits: string;
  decimals: number;
  depositCount: number;
  withdrawCount: number;
  recent24hCount: number;
}

export interface PoolStatsResponseDto {
  status: Phase2DataStatus;
  reason: string | null;
  network: string;
  asOfBlock: number | null;
  updatedAt: string | null;
  isStale: boolean;
  staleReason: string | null;
  buckets: PoolBucketDto[];
  totalShieldedEvents: number;
  disclaimer: string;
}

export type NoteLockState =
  | "spendable"
  | "poiStandby"
  | "inFlightBroadcast"
  | "unconfirmedBlock";

export interface ShieldedNoteDto {
  id: string;
  token: string;
  symbol: string;
  decimals: number;
  amountUnits: string;
  lockState: NoteLockState;
  lockReason: string;
  unlocksAt: string | null;
  blockNumber: number | null;
  commitmentShort: string | null;
  txHash: string | null;
}

export interface NotesAndUtxosResponseDto {
  status: Phase2DataStatus;
  reason: string | null;
  asOfBlock: number | null;
  notes: ShieldedNoteDto[];
}

export interface ShieldedActivityEntryDto {
  id: string;
  timestamp: string;
  kind: string;
  token: string | null;
  symbol: string;
  decimals: number;
  amountUnits: string;
  feeUnits: string | null;
  counterparty: string | null;
  txHash: string | null;
  blockNumber: number | null;
  status: string;
  memo: string | null;
}

export interface ActivityHistoryResponseDto {
  status: Phase2DataStatus;
  reason: string | null;
  entries: ShieldedActivityEntryDto[];
}

// ---------------------------------------------------------------------------
// Phase 3B: Multi-Chain Catalog, Verified Private Swaps & Fund Private AI
// ---------------------------------------------------------------------------

export interface SupportedChainInfoDto {
  chainId: ShieldedChainId;
  name: string;
  nativeSymbol: string;
  isTestnet: boolean;
  hasNativeRailgunPool: boolean;
  availableRails: ShieldedBridgeRail[];
  supportedTokens: string[];
  enabled: boolean;
}

export interface SupportedChainsResponseDto {
  status: Phase2DataStatus;
  reason: string | null;
  chains: SupportedChainInfoDto[];
  isFallbackCatalog: boolean;
}

export interface ChainlinkOracleReferenceDto {
  feedAddress: string;
  pairLabel: string;
  referenceRateDecimal: string;
  updatedAtUnix: number;
  heartbeatSeconds: number;
  roundId: string | null;
}

export interface Phase3RejectionItemDto {
  code: string;
  message: string;
}

export interface PrivateSwapQuoteRequestDto {
  sourceChainId: ShieldedChainId;
  destinationChainId: ShieldedChainId;
  sellTokenSymbol: string;
  sellTokenAddress: string | null;
  buyTokenSymbol: string;
  buyTokenAddress: string | null;
  sellAmountDecimal: string;
  maxSlippageBps: number;
  preferredRail: ShieldedBridgeRail | null;
  recipientAddress: string | null;
}

export interface PrivateSwapQuoteDto {
  quoteId: string;
  rail: ShieldedBridgeRail;
  sourceChainId: ShieldedChainId;
  destinationChainId: ShieldedChainId;
  sellTokenSymbol: string;
  sellTokenAddress: string | null;
  buyTokenSymbol: string;
  buyTokenAddress: string | null;
  sellAmountDecimal: string;
  expectedBuyAmountDecimal: string;
  minBuyAmountDecimal: string;
  feeDecimal: string;
  slippageBps: number;
  priceImpactBps: number;
  chainlinkOracle: ChainlinkOracleReferenceDto;
  isolatedTorCircuitId: string | null;
  routerAddress: string | null;
  recipientAddress: string | null;
  expiresAtUnix: number;
  exactQuoteSha256: string;
}

export interface PrivateSwapVerificationDto {
  approved: boolean;
  reasons: Phase3RejectionItemDto[];
  verifiedQuoteSha256: string | null;
  oracleDeviationBps: number | null;
}

export interface PrivateSwapQuoteResponseDto {
  status: Phase2DataStatus;
  reason: string | null;
  quote: PrivateSwapQuoteDto | null;
  verification: PrivateSwapVerificationDto | null;
}

export interface PrivateSwapExecuteRequestDto {
  quoteId: string;
  exactQuoteSha256: string;
  isolatedTorCircuitId: string | null;
}

export interface PrivateSwapExecuteResponseDto {
  quoteId: string;
  exactQuoteSha256: string;
  txHash: string;
  status: string;
  submittedAtUnix: number;
  destinationDepositAddress?: string | null;
  activationTxHash?: string | null;
  activationStatus?: string | null;
}

// ---------------------------------------------------------------------------
// Phase 4C: USB-Only Hardware-Derived Custody, Ephemeral Sweep & Privacy Audit
// ---------------------------------------------------------------------------

export interface HardwareMinimumVersionsDto {
  ledgerEthereumApp: string;
  ledgerNanoSPlus: string;
  ledgerNanoX: string;
  ledgerStax: string;
  ledgerFlex: string;
  trezorOne: string;
  trezorModelT: string;
  trezorSafe3: string;
  trezorSafe5: string;
}

export interface HardwareDeviceDto {
  deviceId: string;
  vendor: string;
  model: string;
  transport: string;
  firmwareVersion: string | null;
  appVersion: string | null;
  versionAllowed: boolean;
  blockReason: string | null;
}

export interface HardwareCustodyMetadataDto {
  custodyModel: string;
  vendor: string;
  model: string;
  transport: string;
  firmwareVersion: string;
  appVersion: string | null;
  accountIndex: number;
  derivationPath: string;
  deviceAddress: string;
  derivedAtUnix: number;
  disclosureSummary: string;
}

export interface HardwareDevicesResponseDto {
  status: string;
  reason: string | null;
  engineSupported: boolean;
  usbOnly: boolean;
  bluetoothBlocked: boolean;
  custodyModel: string;
  challengeMessage: string;
  derivationPath: string;
  minimumVersions: HardwareMinimumVersionsDto;
  devices: HardwareDeviceDto[];
  disclosureSummary: string;
  activeCustody: HardwareCustodyMetadataDto | null;
}

export interface HardwareDeriveRequestDto {
  vendor: string;
  model: string;
  transport: string;
  firmwareVersion: string;
  appVersion: string | null;
  accountIndex: number;
  deviceAddress: string;
  signatureHex: string;
  disclosureAcknowledged: boolean;
}

export interface HardwareDeriveResultDto {
  walletId: string;
  privateAddress: string;
  publicAddress: string;
  custody: HardwareCustodyMetadataDto;
}

export interface EphemeralVaultStatusDto {
  addressIndex: number;
  ephemeralAddress: string;
  target: string;
  destinationChainId: number;
  tokenSymbol: string;
  fundedAmountDecimal: string;
  liveUsdcDecimal: string;
  liveEthDecimal: string;
  fundingTxHash: string;
  destinationDepositAddress: string | null;
  activationTxHash: string | null;
  activationStatus: string | null;
  createdAtUnix: number;
  status: "funded" | "activated" | "swept" | string;
  sweepTxHash: string | null;
}

export interface EphemeralVaultsResponseDto {
  status: string;
  reason: string | null;
  vaults: EphemeralVaultStatusDto[];
}

export interface SweepEphemeralRequestDto {
  addressIndex: number;
  destinationPrivateAddress?: string | null;
}

export interface SweepEphemeralResponseDto {
  addressIndex: number;
  ephemeralAddress: string;
  sweptTokenSymbol: string;
  sweptAmountDecimal: string;
  destinationPrivateAddress: string;
  txHash: string;
  status: string;
}

export interface PrivacyAuditReportDto {
  chainId: number;
  auditedAtUnix: number;
  stateFileEncryptedV2: boolean;
  statePermissionsOctal: string;
  opaqueStateFilename: boolean;
  artifactsVerifiedCount: number;
  artifactsTotalPinned: number;
  tamperedArtifactPaths: string[];
  rpcQuorumCount: number;
  rpcQuorumAgreed: boolean;
  chainlinkLive: boolean;
  ethUsdPrice: string | null;
  usdcUsdPrice: string | null;
  oracleAgeSeconds: number | null;
  poiPosture: string;
  tlsResumptionDisabled: boolean;
  ephemeralVaultCount: number;
  ephemeralReuseCount: number;
  mainEoaCollisionCount: number;
  consumedQuoteCount: number;
  cryptoPosture?: ShieldedCryptoPostureDto | null;
  networkPrivacyInventory?: NetworkPrivacyInventoryDto | null;
}

export interface PrivacyAuditResponseDto {
  status: string;
  reason: string | null;
  report: PrivacyAuditReportDto | null;
}

export type PrivateAiFundingTarget =
  | "zkapiEth"
  | "veniceBaseUsdc"
  | "boundlessTempoUsdce";

export interface PrivateAiFundQuoteRequestDto {
  target: PrivateAiFundingTarget;
  sourceChainId: ShieldedChainId;
  sourceTokenSymbol: string;
  sourceTokenAddress: string | null;
  sourceAmountDecimal: string;
  maxSlippageBps: number;
  requireIsolatedTorCircuit: boolean;
  destinationDepositAddress?: string | null;
}

export interface PrivateAiFundQuoteDto {
  quoteId: string;
  target: PrivateAiFundingTarget;
  sourceChainId: ShieldedChainId;
  destinationChainId: ShieldedChainId;
  sourceTokenSymbol: string;
  sourceTokenAddress: string | null;
  sourceAmountDecimal: string;
  destinationTokenSymbol: string;
  freshEphemeralAddress: string;
  addressIndex: number;
  isolatedTorCircuitId: string;
  routeSummary: string;
  estimatedAiCreditsUsd: string;
  minReceivedDecimal: string;
  feeDecimal: string;
  chainlinkReferenceRateDecimal: string;
  chainlinkOracle: ChainlinkOracleReferenceDto;
  expiresAtUnix: number;
  exactQuoteSha256: string;
  privacyGuarantees: string[];
  residualRisks: string[];
  destinationDepositAddress?: string | null;
}

export interface PrivateAiFundVerificationDto {
  approved: boolean;
  reasons: Phase3RejectionItemDto[];
  verifiedQuoteSha256: string | null;
  normalizedEphemeralAddress: string | null;
}

export interface PrivateAiFundQuoteResponseDto {
  status: Phase2DataStatus;
  reason: string | null;
  quote: PrivateAiFundQuoteDto | null;
  verification: PrivateAiFundVerificationDto | null;
}

export interface PrivateAiFundExecuteRequestDto {
  quoteId: string;
  exactQuoteSha256: string;
  freshEphemeralAddress: string;
  isolatedTorCircuitId: string;
}

export interface PrivateAiFundExecuteResponseDto {
  quoteId: string;
  exactQuoteSha256: string;
  freshEphemeralAddress: string;
  txHash: string;
  status: string;
  submittedAtUnix: number;
  destinationDepositAddress?: string | null;
  activationTxHash?: string | null;
  activationStatus?: string | null;
}

// ---------------------------------------------------------------------------
// Phase 4C: USB-Only Hardware-Derived Custody, Ephemeral Sweep & Privacy Audit
// ---------------------------------------------------------------------------

export interface HardwareMinimumVersionsDto {
  ledgerEthereumApp: string;
  ledgerNanoSPlus: string;
  ledgerNanoX: string;
  ledgerStax: string;
  ledgerFlex: string;
  trezorOne: string;
  trezorModelT: string;
  trezorSafe3: string;
  trezorSafe5: string;
}

export interface HardwareDeviceDto {
  deviceId: string;
  vendor: string;
  model: string;
  transport: string;
  firmwareVersion: string | null;
  appVersion: string | null;
  versionAllowed: boolean;
  blockReason: string | null;
}

export interface HardwareCustodyMetadataDto {
  custodyModel: string;
  vendor: string;
  model: string;
  transport: string;
  firmwareVersion: string;
  appVersion: string | null;
  accountIndex: number;
  derivationPath: string;
  deviceAddress: string;
  derivedAtUnix: number;
  disclosureSummary: string;
}

export interface HardwareDevicesResponseDto {
  status: string;
  reason: string | null;
  engineSupported: boolean;
  usbOnly: boolean;
  bluetoothBlocked: boolean;
  custodyModel: string;
  challengeMessage: string;
  derivationPath: string;
  minimumVersions: HardwareMinimumVersionsDto;
  devices: HardwareDeviceDto[];
  disclosureSummary: string;
  activeCustody: HardwareCustodyMetadataDto | null;
}

export interface HardwareDeriveRequestDto {
  vendor: string;
  model: string;
  transport: string;
  firmwareVersion: string;
  appVersion: string | null;
  accountIndex: number;
  deviceAddress: string;
  signatureHex: string;
  disclosureAcknowledged: boolean;
}

export interface HardwareDeriveResultDto {
  walletId: string;
  privateAddress: string;
  publicAddress: string;
  custody: HardwareCustodyMetadataDto;
}

export interface EphemeralVaultStatusDto {
  addressIndex: number;
  ephemeralAddress: string;
  target: string;
  destinationChainId: number;
  tokenSymbol: string;
  fundedAmountDecimal: string;
  liveUsdcDecimal: string;
  liveEthDecimal: string;
  fundingTxHash: string;
  destinationDepositAddress: string | null;
  activationTxHash: string | null;
  activationStatus: string | null;
  createdAtUnix: number;
  status: "funded" | "activated" | "swept" | string;
  sweepTxHash: string | null;
}

export interface EphemeralVaultsResponseDto {
  status: string;
  reason: string | null;
  vaults: EphemeralVaultStatusDto[];
}

export interface SweepEphemeralRequestDto {
  addressIndex: number;
  destinationPrivateAddress?: string | null;
}

export interface SweepEphemeralResponseDto {
  addressIndex: number;
  ephemeralAddress: string;
  sweptTokenSymbol: string;
  sweptAmountDecimal: string;
  destinationPrivateAddress: string;
  txHash: string;
  status: string;
}

export interface PrivacyAuditReportDto {
  chainId: number;
  auditedAtUnix: number;
  stateFileEncryptedV2: boolean;
  statePermissionsOctal: string;
  opaqueStateFilename: boolean;
  artifactsVerifiedCount: number;
  artifactsTotalPinned: number;
  tamperedArtifactPaths: string[];
  rpcQuorumCount: number;
  rpcQuorumAgreed: boolean;
  chainlinkLive: boolean;
  ethUsdPrice: string | null;
  usdcUsdPrice: string | null;
  oracleAgeSeconds: number | null;
  poiPosture: string;
  tlsResumptionDisabled: boolean;
  ephemeralVaultCount: number;
  ephemeralReuseCount: number;
  mainEoaCollisionCount: number;
  consumedQuoteCount: number;
  cryptoPosture?: ShieldedCryptoPostureDto | null;
  networkPrivacyInventory?: NetworkPrivacyInventoryDto | null;
}

export interface PrivacyAuditResponseDto {
  status: string;
  reason: string | null;
  report: PrivacyAuditReportDto | null;
}
