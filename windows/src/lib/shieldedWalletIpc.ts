import { save } from "@tauri-apps/plugin-dialog";
import type * as SW from "../types/shieldedWallet";
import { triggerTextDownload } from "./ipc";
import { bind0With, bind1With, isTauriRuntime, onEvent, r0, r1, rpc } from "./rpc";
import { buildActivityCsv, buildActivityReceiptJson } from "./shieldedWallet";

const sw = <T>(op: string, payload?: unknown, fallback?: () => T): Promise<T> => rpc("shielded_wallet_call", payload === undefined ? { op } : { op, payload }, fallback);
const bind0 = <M extends Record<string, unknown>>(s: M) => bind0With(s, (op) => sw(op));
const bind1 = <M extends Record<string, [unknown, unknown]>>(s: M) => bind1With(s, (op, k, v) => sw(op, k ? { [k]: v } : v));

export const shieldedWalletIpc = {
  ...bind0({
    status: r0<SW.ShieldedWalletStatusDto>(), newPhrase: r0<string>(), open: r0<SW.ShieldedWalletStatusDto>(), unlock: r0<SW.ShieldedWalletStatusDto>(), close: r0<SW.ShieldedWalletStatusDto>(), sync: r0<SW.ShieldedWalletStatusDto>(), faucet: r0<SW.ShieldedWalletStatusDto>(),
    revealPhrase: r0<string>(), exportViewingKey: r0<{ viewingKey: string }>(), forget: r0<SW.ShieldedWalletStatusDto>(), prewarmArtifacts: r0<{ ready: boolean; cachedCircuits?: string[]; missingCircuits?: string[] }>(), stealthAddress: r0<SW.StealthAddressInfoDto>(),
    bn254Advisory: r0<SW.Bn254AdvisoryDto & { status?: string; advisory?: null }>(), privacyPoolsState: r0<SW.PrivacyPoolsLiveStateDto>(), privacyPoolsSync: r0<SW.PrivacyPoolsLiveStateDto>(),
    notesAndUtxos: r0<SW.NotesAndUtxosResponseDto>(), activityHistory: r0<SW.ActivityHistoryResponseDto>(), supportedChains: r0<SW.SupportedChainsResponseDto>(), ephemeralVaults: r0<SW.EphemeralVaultsResponseDto>(), privacyAudit: r0<SW.PrivacyAuditResponseDto>(),
  }),
  ...bind1({
    setNetwork: r1<SW.ShieldedWalletNetwork, SW.ShieldedWalletStatusDto>("network"), create: r1<string, SW.ShieldedWalletStatusDto>("phrase"), send: r1<string, SW.ShieldedSentDto>("quoteId"),
    privacyPoolsPrepare: r1<SW.PrivacyPoolsPrepareRequestDto, SW.PrivacyPoolsPreparedPlanDto>(), privacyPoolsExecute: r1<SW.PrivacyPoolsExecuteRequestDto, SW.PrivacyPoolsExecutedReplyDto>(),
    privateSwapQuote: r1<SW.PrivateSwapQuoteRequestDto, SW.PrivateSwapQuoteResponseDto>(), privateSwapExecute: r1<SW.PrivateSwapExecuteRequestDto, SW.PrivateSwapExecuteResponseDto>(),
    fundAiQuote: r1<SW.PrivateAiFundQuoteRequestDto, SW.PrivateAiFundQuoteResponseDto>(), fundAiExecute: r1<SW.PrivateAiFundExecuteRequestDto, SW.PrivateAiFundExecuteResponseDto>(),
    hardwareDerive: r1<SW.HardwareDeriveRequestDto, SW.HardwareDeriveResultDto>(), sweepEphemeral: r1<SW.SweepEphemeralRequestDto, SW.SweepEphemeralResponseDto>(),
    allowanceScan: r1<Record<string, unknown>, SW.WalletAllowanceScanResponseDto>(),
    clearSignPreview: r1<Record<string, unknown>, SW.ClearSignPreviewResponseDto>(),
    allowanceRevokeBuild: r1<Record<string, unknown>, SW.WalletAllowanceRevokeBuildResponseDto>(),
    allowanceRevokeBroadcast: r1<SW.Eip1559SignAndBroadcastRequestDto, SW.Eip1559SignAndBroadcastResponseDto>(),
    eip1559SignAndBroadcast: r1<SW.Eip1559SignAndBroadcastRequestDto, SW.Eip1559SignAndBroadcastResponseDto>(),
    safeTxPreview: r1<Record<string, unknown>, SW.SafeTxPreviewResponseDto>(),
    safeState: r1<{ safeAddress: string }, SW.SafeStateResponseDto>(),
    safeTxExecute: r1<Record<string, unknown>, SW.SafeTxExecuteResponseDto>(),
    hardwareSignTx: r1<Record<string, unknown>, SW.HardwareSignTxResponseDto>(),
    agentWalletProposalUpdate: r1<{ proposalId: string; status: "dismissed" | "executed" }, { updated: boolean }>(),
    defiReadState: r1<Record<string, unknown>, SW.DefiReadStateResponseDto>(),
    defiBuildPlan: r1<Record<string, unknown>, SW.DefiBuildPlanResponseDto>(),
  }),
  agentWalletProposals: (): Promise<{ proposals: SW.AgentWalletProposalDto[] }> => sw("agentWalletProposals"),
  quote: (action: SW.ShieldedAction, broadcast?: SW.ShieldedBroadcastOptionsDto): Promise<SW.ShieldedQuoteHandleDto> => sw("quote", broadcast ? { action, broadcast } : { action }),
  importSecret: (kind: "phrase" | "viewingKey", secretValue: string): Promise<SW.ShieldedWalletStatusDto> => sw("import", { kind, secretValue }),
  poolStats: (protocol?: "railgun" | "privacy_pools_v2"): Promise<SW.PoolStatsResponseDto> => sw("poolStats", protocol ? { protocol } : undefined),
  privacyPoolsPrewarm: (circuits?: string[]): Promise<SW.PrivacyPoolsLiveStateDto> => sw("privacyPoolsPrewarm", circuits ? { circuits } : {}),
  privacyPoolsReconcile: (opId?: string): Promise<SW.PrivacyPoolsLiveStateDto> => sw("privacyPoolsReconcile", opId ? { opId } : {}),
  allocateEphemeralRecipient: (purpose = "withdraw", destinationLabel?: string, chainId?: number): Promise<{ addressIndex: number; address: string; purpose: string }> => sw("allocateEphemeralRecipient", { purpose, destinationLabel, ...(chainId ? { chainId } : {}) }),
  resolveEns: (name: string): Promise<{ name: string; address?: string | null; routedViaIsolatedTor?: boolean }> => sw("resolveEns", { name }),
  hardwareDevices: (accountIndex = 0): Promise<SW.HardwareDevicesResponseDto> => sw("hardwareDevices", { accountIndex }),
  leanPcsProveWhir: (request: SW.LeanPcsWhirRequestDto): Promise<SW.LeanPcsWhirResponseDto> => sw("leanPcsProveWhir", request, () => ({ status: "unavailable", reason: "Upstream leanPCS WHIR proving requires the native cloak-wallet desktop binary.", result: null })),
  copySecret: (text: string, sensitive = true): Promise<number> => sw("copySecret", { text, sensitive }),
  clearClipboard: (): Promise<boolean> => sw("clearClipboard", undefined, () => true),
  async exportActivity(format: "csv" | "json", includeUnredacted: boolean, entries: SW.ShieldedActivityEntryDto[]): Promise<string | null> {
    const filename = `cloak-shielded-activity-${includeUnredacted ? "unredacted" : "redacted"}.${format}`;
    if (!isTauriRuntime()) {
      triggerTextDownload({ filename, mimeType: `${format === "csv" ? "text/csv" : "application/json"};charset=utf-8`, content: (format === "csv" ? buildActivityCsv : buildActivityReceiptJson)(entries, includeUnredacted) });
      return filename;
    }
    const dest = await save({ defaultPath: filename, filters: [{ name: format === "csv" ? "CSV spreadsheet" : "JSON receipt", extensions: [format] }] });
    return dest ? sw<string>("exportActivity", { path: dest, format, includeUnredacted, entries }) : null;
  },
  onProgress: (cb: (evt: SW.ShieldedProgressEventDto) => void): Promise<() => void> => onEvent("cloak://shielded-wallet-progress", cb),
};
