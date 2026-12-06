/**
 * Shared TypeScript DTOs matching `windows/src-tauri/src/shielded_wallet.rs`
 * and `wallet/engine/src/protocol.rs` verbatim (`camelCase` JSON).
 */

export type ShieldedWalletNetwork = "ethereum" | "sepolia" | "testChain";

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
