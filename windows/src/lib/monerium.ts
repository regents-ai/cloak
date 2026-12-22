export type MoneriumEnvironment = "sandbox" | "production";
export type MoneriumChain = "gnosis" | "base" | "ethereum" | "polygon";
export type MoneriumAccountKind =
  | "selfCustodyEoa"
  | "safeV141"
  | "privateFundsBridge";
export type MoneriumRecipientKind = "company" | "individual";
export type MoneriumOrderKind = "issue" | "redeem";
export type MoneriumOrderState = "placed" | "pending" | "processed" | "rejected";
export type MoneriumOrderPhase =
  | "prepared"
  | "submitting"
  | "submitted"
  | "processed"
  | "reconciling"
  | "failed"
  | "cancelled";
export type MoneriumProposalStatus =
  | "pendingOwnerApproval"
  | "approved"
  | "dismissed"
  | "expired"
  | "stale";
export type MoneriumRiskSeverity = "info" | "caution" | "critical";

export interface MoneriumEgressDecisionDto {
  allowed: boolean;
  useTor: boolean;
  environment: MoneriumEnvironment;
  productionOptInRequired: boolean;
  code: string;
  reason?: string | null;
  privacyNotice: string;
}

export interface MoneriumSessionStatusDto {
  environment: MoneriumEnvironment;
  connected: boolean;
  hasPendingOauth: boolean;
  clientId: string;
  expiresAtUnix?: number | null;
  userId?: string | null;
  email?: string | null;
  name?: string | null;
  defaultProfile?: string | null;
  profileState?: string | null;
}

export interface MoneriumIbanDto {
  iban: string;
  bic: string;
  address: string;
  chain: string;
  profile: string;
  state: string;
  name: string;
  emailNotifications: boolean;
}

export interface MoneriumBalanceDto {
  chain: MoneriumChain;
  address: string;
  currency: string;
  amount: string;
  amountCents: number;
}

export interface MoneriumCounterpartDto {
  identifier: { standard: string; iban: string };
  details: { name: string };
}

export interface MoneriumOrderDto {
  id: string;
  profile: string;
  kind: MoneriumOrderKind;
  state: MoneriumOrderState;
  amount: string;
  currency: string;
  chain: string;
  address: string;
  counterpart?: MoneriumCounterpartDto | null;
  memo?: string | null;
  txHash?: string | null;
  placedAt: string;
  updatedAt: string;
}

export interface MoneriumClearSignFieldDto {
  label: string;
  value: string;
  monospaced: boolean;
}

export interface MoneriumRiskFlagDto {
  code: string;
  severity: MoneriumRiskSeverity;
  title: string;
  detail: string;
}

export interface MoneriumClearSignPreviewDto {
  schema: string;
  protocol: string;
  action: string;
  summary: string;
  environment: MoneriumEnvironment;
  chain: MoneriumChain;
  chainId: number;
  accountKind: MoneriumAccountKind;
  sourceAddress: string;
  eureContract?: string | null;
  recipientName: string;
  recipientIbanNormalized: string;
  recipientIbanDisplay: string;
  amountEurFormatted: string;
  amountEurDecimal: string;
  amountCents: number;
  amountAtomic18: string;
  memo?: string | null;
  placeOrderMessage: string;
  placeOrderMessageSha256: string;
  eip191DigestHex: string;
  clearSignDigestSha256: string;
  requiresProductionOptIn: boolean;
  requiresRiskAck: boolean;
  fields: MoneriumClearSignFieldDto[];
  risks: MoneriumRiskFlagDto[];
}

export interface MoneriumApprovalBindingDto {
  schemaVersion: number;
  approvalId: string;
  operationKind: string;
  stage: string;
  destination: string;
  artifactOrArgsSha256: string;
  maxCostMicroUsd: number;
  currency: string;
  expiresAtRfc3339: string;
  policyEpoch: number;
  postureHash: string;
  challengeNonce: string;
  approvingPrincipalId: string;
  approvingDeviceId: string;
}

export interface MoneriumOrderIntentDto {
  intentId: string;
  idempotencyKey: string;
  environment: MoneriumEnvironment;
  chain: MoneriumChain;
  accountKind: MoneriumAccountKind;
  sourceAddress: string;
  recipientName: string;
  recipientKind?: MoneriumRecipientKind;
  recipientCountry?: string | null;
  recipientIban: string;
  amountCents: number;
  memo?: string | null;
  phase: MoneriumOrderPhase;
  preview: MoneriumClearSignPreviewDto;
  approvalBinding: MoneriumApprovalBindingDto;
  sourceDraftId?: string | null;
  moneriumOrderId?: string | null;
  errorMessage?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface MoneriumOrderDraftDto {
  draftId: string;
  environment: MoneriumEnvironment;
  chain: MoneriumChain;
  accountKind: MoneriumAccountKind;
  sourceAddress: string;
  recipientName: string;
  recipientKind?: MoneriumRecipientKind;
  recipientCountry?: string | null;
  recipientIban: string;
  amountCents: number;
  memo?: string | null;
  rationale: string;
  proposedBy: string;
  status: MoneriumProposalStatus;
  policyEpoch: number;
  preview: MoneriumClearSignPreviewDto;
  createdAt: string;
  expiresAt: string;
}

export interface MoneriumJournalDto {
  schemaVersion: number;
  ibans: MoneriumIbanDto[];
  balances: MoneriumBalanceDto[];
  orders: MoneriumOrderDto[];
  intents: MoneriumOrderIntentDto[];
  drafts: MoneriumOrderDraftDto[];
  knownIbans: string[];
  lastSyncedAt?: string | null;
}

export interface MoneriumDailySpendSummaryDto {
  environment: MoneriumEnvironment;
  utcDay: string;
  usedCents: number;
  limitCents: number;
  remainingCents: number;
  usedFormatted: string;
  limitFormatted: string;
  remainingFormatted: string;
}

export interface MoneriumChainInfoDto {
  chain: MoneriumChain;
  wireChain: string;
  displayName: string;
  chainId: number;
  eureContract?: string | null;
}

export interface MoneriumStatusDto {
  environment: MoneriumEnvironment;
  apiBase: string;
  apiVersionHeader: string;
  configuredClientId?: string | null;
  clientIdSource?: string | null;
  useTor?: boolean;
  activeWalletAddress?: string | null;
  egress: MoneriumEgressDecisionDto;
  session: MoneriumSessionStatusDto;
  journal: MoneriumJournalDto;
  dailySpend: MoneriumDailySpendSummaryDto;
  supportedChains: MoneriumChainInfoDto[];
  productionUnlocked: boolean;
  ownerAuthMode: string;
  ownerAuthLabel: string;
  lastOauthError?: string | null;
}

export interface MoneriumOAuthStartDto {
  environment: MoneriumEnvironment;
  authUrl: string;
  state: string;
  redirectUri: string;
  expiresAtUnix: number;
}

export interface MoneriumSiweChallengeDto {
  environment: MoneriumEnvironment;
  chain: MoneriumChain;
  chainId: number;
  address: string;
  domain: string;
  uri: string;
  nonce: string;
  issuedAt: string;
  expiresAt: string;
  siweMessage: string;
  siweEip191DigestHex: string;
  ownershipMessage: string;
  ownershipEip191DigestHex: string;
}

export interface MoneriumPreparedOrderDto {
  intent: MoneriumOrderIntentDto;
  dailySpend: MoneriumDailySpendSummaryDto;
}

export const MONERIUM_CHAIN_OPTIONS: Array<{
  value: MoneriumChain;
  label: string;
}> = [
  { value: "gnosis", label: "Gnosis" },
  { value: "base", label: "Base" },
  { value: "ethereum", label: "Ethereum" },
  { value: "polygon", label: "Polygon" },
];

export const MONERIUM_ACCOUNT_OPTIONS: Array<{
  value: MoneriumAccountKind;
  label: string;
}> = [
  { value: "selfCustodyEoa", label: "Self-Custody EOA" },
  { value: "safeV141", label: "Safe v1.4.1" },
  { value: "privateFundsBridge", label: "Private Funds Bridge" },
];

const IBAN_LENGTHS: Record<string, number> = {
  AT: 20, BE: 16, CH: 21, DE: 22, DK: 18, EE: 20, ES: 24,
  FI: 18, FR: 27, GB: 22, IE: 22, IS: 26, IT: 27, LI: 21,
  LT: 20, LU: 20, LV: 21, NL: 18, NO: 15, PL: 28, PT: 25, SE: 24,
};

export function normalizeIban(raw: string): string {
  return raw.replace(/[\s-]+/g, "").toUpperCase();
}

export function validateAndNormalizeIban(raw: string): string | null {
  const compact = normalizeIban(raw);
  if (compact.length < 15 || compact.length > 34) return null;
  if (!/^[A-Z]{2}[0-9]{2}[A-Z0-9]+$/.test(compact)) return null;
  const expected = IBAN_LENGTHS[compact.slice(0, 2)];
  if (expected !== undefined && compact.length !== expected) return null;
  const rearranged = compact.slice(4) + compact.slice(0, 4);
  let rem = 0;
  for (let i = 0; i < rearranged.length; i += 1) {
    const code = rearranged.charCodeAt(i);
    if (code >= 48 && code <= 57) {
      rem = (rem * 10 + (code - 48)) % 97;
    } else {
      const val = code - 65 + 10;
      rem = (rem * 10 + Math.floor(val / 10)) % 97;
      rem = (rem * 10 + (val % 10)) % 97;
    }
  }
  return rem === 1 ? compact : null;
}

export function formatIbanDisplay(raw: string): string {
  const compact = normalizeIban(raw);
  const groups: string[] = [];
  for (let i = 0; i < compact.length; i += 4) {
    groups.push(compact.slice(i, i + 4));
  }
  return groups.join(" ");
}

const MAX_EUR_WHOLE = 10_000_000;

export function parseEurToCents(raw: string): number | null {
  let s = raw.trim();
  if (s.startsWith("€")) {
    s = s.slice(1).trim();
  }
  if (!s || s.startsWith("+") || s.startsWith("-")) return null;
  const parts = s.split(".");
  if (parts.length > 2) return null;
  const wholeRaw = parts[0] ?? "";
  const fracRaw = parts[1] ?? "";
  if (!/^\d+$/.test(wholeRaw)) return null;
  if (parts.length === 2 && (!fracRaw || fracRaw.length > 2 || !/^\d+$/.test(fracRaw))) {
    return null;
  }
  const whole = Number.parseInt(wholeRaw, 10);
  if (!Number.isSafeInteger(whole) || whole > MAX_EUR_WHOLE) return null;
  const frac = fracRaw.length === 0
    ? 0
    : fracRaw.length === 1
      ? Number.parseInt(fracRaw, 10) * 10
      : Number.parseInt(fracRaw, 10);
  const total = whole * 100 + frac;
  return total > 0 ? total : null;
}

export function formatEurCents(cents: number): string {
  const safe = Number.isFinite(cents) && cents > 0 ? Math.trunc(cents) : 0;
  const whole = Math.floor(safe / 100);
  const frac = safe % 100;
  return `€${whole.toLocaleString("en-US")}.${String(frac).padStart(2, "0")}`;
}

export const MONERIUM_RECIPIENT_KIND_OPTIONS: Array<{
  value: MoneriumRecipientKind;
  label: string;
}> = [
  { value: "company", label: "Company" },
  { value: "individual", label: "Individual" },
];

export function validateCounterpartDetails(
  kind: MoneriumRecipientKind,
  recipientName: string,
  countryOverride: string,
  normalizedIban: string,
): string | null {
  const clean = recipientName.trim();
  if (!clean || clean.length > 140) return "Recipient name must be 1–140 characters.";
  const cc = countryOverride.trim().toUpperCase();
  if (cc && !/^[A-Z]{2}$/.test(cc)) {
    return "Recipient country must be a 2-letter ISO code (e.g. DE, FR, IS).";
  }
  if (!cc && !/^[A-Z]{2}/.test(normalizedIban)) {
    return "Enter a 2-letter ISO recipient country code.";
  }
  if (kind === "individual" && clean.split(/\s+/).filter(Boolean).length < 2) {
    return "Individual recipients require first and last name (or choose Company).";
  }
  return null;
}

export interface MoneriumReviewGateInput {
  environment: MoneriumEnvironment;
  productionOptedIn: boolean;
  requiresRiskAck: boolean;
  riskAcknowledged: boolean;
  signatureHex: string;
  useCloakWallet?: boolean;
}

export interface MoneriumReviewGateResult {
  canAuthorize: boolean;
  blockingReason: string | null;
}

export function evaluateMoneriumReviewGate(
  input: MoneriumReviewGateInput,
): MoneriumReviewGateResult {
  if (input.environment === "production" && !input.productionOptedIn) {
    return {
      canAuthorize: false,
      blockingReason:
        "Enable Production safety opt-in before authorizing a live EUR transfer.",
    };
  }
  if (input.requiresRiskAck && !input.riskAcknowledged) {
    return {
      canAuthorize: false,
      blockingReason:
        "Review and acknowledge the clear-signing risk notices first.",
    };
  }
  if (input.useCloakWallet) {
    return { canAuthorize: true, blockingReason: null };
  }
  const sig = input.signatureHex.trim();
  if (!/^0x[0-9a-fA-F]{128,132}$/.test(sig)) {
    return {
      canAuthorize: false,
      blockingReason:
        "Enter a valid 65-byte EIP-191 / EIP-1271 hex signature (0x…).",
    };
  }
  return { canAuthorize: true, blockingReason: null };
}

export interface MoneriumVersionToken {
  generation: number;
  revision: number;
}

export class MoneriumAsyncGuard {
  private generation = 1;
  private revision = 0;

  current(): MoneriumVersionToken {
    return { generation: this.generation, revision: this.revision };
  }

  bumpGeneration(): MoneriumVersionToken {
    this.generation += 1;
    this.revision = 0;
    return this.current();
  }

  bumpRevision(): MoneriumVersionToken {
    this.revision += 1;
    return this.current();
  }

  isExact(token: MoneriumVersionToken): boolean {
    return (
      token.generation === this.generation && token.revision === this.revision
    );
  }

  isSameGeneration(token: MoneriumVersionToken): boolean {
    return token.generation === this.generation;
  }
}

export interface VirtualWindowRange {
  startIndex: number;
  endIndex: number;
  topPaddingPx: number;
  bottomPaddingPx: number;
  totalHeightPx: number;
}

export function computeVirtualWindow(
  totalCount: number,
  rowHeightPx: number,
  viewportHeightPx: number,
  scrollTopPx: number,
  overscan = 4,
): VirtualWindowRange {
  const count = Math.max(0, Math.trunc(totalCount));
  const rowH = Math.max(1, rowHeightPx);
  const viewH = Math.max(rowH, viewportHeightPx);
  const top = Math.max(0, scrollTopPx);
  const totalHeightPx = count * rowH;
  if (count === 0) {
    return {
      startIndex: 0,
      endIndex: 0,
      topPaddingPx: 0,
      bottomPaddingPx: 0,
      totalHeightPx: 0,
    };
  }
  const visibleStart = Math.floor(top / rowH);
  const visibleCount = Math.ceil(viewH / rowH);
  const startIndex = Math.max(0, visibleStart - overscan);
  const endIndex = Math.min(count, visibleStart + visibleCount + overscan);
  return {
    startIndex,
    endIndex,
    topPaddingPx: startIndex * rowH,
    bottomPaddingPx: Math.max(0, (count - endIndex) * rowH),
    totalHeightPx,
  };
}
