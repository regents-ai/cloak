import { save } from "@tauri-apps/plugin-dialog";
import type * as SW from "../types/shieldedWallet";
import { triggerTextDownload } from "./ipc";
import { isTauriRuntime, onEvent, rpc } from "./rpc";
import { buildActivityCsv, buildActivityReceiptJson } from "./shieldedWallet";

const sw = <T>(op: string, payload?: unknown, fallback?: () => T): Promise<T> => rpc("shielded_wallet_call", payload === undefined ? { op } : { op, payload }, fallback);
const t0 = <R>() => 0 as unknown as R;
const t1 = <A, R>(key?: string) => key as unknown as [A, R];
const bind0 = <M extends Record<string, unknown>>(s: M) => Object.fromEntries(Object.keys(s).map((op) => [op, () => sw(op)])) as { [K in keyof M]: () => Promise<M[K]> };
const bind1 = <M extends Record<string, [unknown, unknown]>>(s: M) => Object.fromEntries(Object.entries(s).map(([op, k]) => [op, (v: unknown) => sw(op, k ? { [k as unknown as string]: v } : v)])) as { [K in keyof M]: (arg: M[K][0]) => Promise<M[K][1]> };

export const shieldedWalletIpc = {
  ...bind0({
    status: t0<SW.ShieldedWalletStatusDto>(), newPhrase: t0<string>(), open: t0<SW.ShieldedWalletStatusDto>(), unlock: t0<SW.ShieldedWalletStatusDto>(), close: t0<SW.ShieldedWalletStatusDto>(), sync: t0<SW.ShieldedWalletStatusDto>(), faucet: t0<SW.ShieldedWalletStatusDto>(),
    revealPhrase: t0<string>(), forget: t0<SW.ShieldedWalletStatusDto>(), prewarmArtifacts: t0<{ ready: boolean; cachedCircuits?: string[]; missingCircuits?: string[] }>(), stealthAddress: t0<SW.StealthAddressInfoDto>(),
    bn254Advisory: t0<SW.Bn254AdvisoryDto & { status?: string; advisory?: null }>(), privacyPoolsState: t0<SW.PrivacyPoolsLiveStateDto>(), privacyPoolsSync: t0<SW.PrivacyPoolsLiveStateDto>(),
    notesAndUtxos: t0<SW.NotesAndUtxosResponseDto>(), activityHistory: t0<SW.ActivityHistoryResponseDto>(), supportedChains: t0<SW.SupportedChainsResponseDto>(), ephemeralVaults: t0<SW.EphemeralVaultsResponseDto>(), privacyAudit: t0<SW.PrivacyAuditResponseDto>(),
  }),
  ...bind1({
    setNetwork: t1<SW.ShieldedWalletNetwork, SW.ShieldedWalletStatusDto>("network"), create: t1<string, SW.ShieldedWalletStatusDto>("phrase"), send: t1<string, SW.ShieldedSentDto>("quoteId"),
    privacyPoolsPrepare: t1<SW.PrivacyPoolsPrepareRequestDto, SW.PrivacyPoolsPreparedPlanDto>(), privacyPoolsExecute: t1<SW.PrivacyPoolsExecuteRequestDto, SW.PrivacyPoolsExecutedReplyDto>(),
    privateSwapQuote: t1<SW.PrivateSwapQuoteRequestDto, SW.PrivateSwapQuoteResponseDto>(), privateSwapExecute: t1<SW.PrivateSwapExecuteRequestDto, SW.PrivateSwapExecuteResponseDto>(),
    fundAiQuote: t1<SW.PrivateAiFundQuoteRequestDto, SW.PrivateAiFundQuoteResponseDto>(), fundAiExecute: t1<SW.PrivateAiFundExecuteRequestDto, SW.PrivateAiFundExecuteResponseDto>(),
    hardwareDerive: t1<SW.HardwareDeriveRequestDto, SW.HardwareDeriveResultDto>(), sweepEphemeral: t1<SW.SweepEphemeralRequestDto, SW.SweepEphemeralResponseDto>(),
  }),
  quote: (action: SW.ShieldedAction, broadcast?: SW.ShieldedBroadcastOptionsDto): Promise<SW.ShieldedQuoteHandleDto> => sw("quote", broadcast ? { action, broadcast } : { action }),
  importSecret: (kind: "phrase" | "viewingKey", secretValue: string): Promise<SW.ShieldedWalletStatusDto> => sw("import", { kind, secretValue }),
  poolStats: (protocol?: "railgun" | "privacy_pools_v2"): Promise<SW.PoolStatsResponseDto> => sw("poolStats", protocol ? { protocol } : undefined),
  privacyPoolsPrewarm: (circuits?: string[]): Promise<SW.PrivacyPoolsLiveStateDto> => sw("privacyPoolsPrewarm", circuits ? { circuits } : {}),
  privacyPoolsReconcile: (opId?: string): Promise<SW.PrivacyPoolsLiveStateDto> => sw("privacyPoolsReconcile", opId ? { opId } : {}),
  allocateEphemeralRecipient: (purpose = "withdraw", destinationLabel?: string, chainId?: number): Promise<{ addressIndex: number; address: string; purpose: string }> => sw("allocateEphemeralRecipient", { purpose, destinationLabel, ...(chainId ? { chainId } : {}) }),
  privacyPoolsPhase2Plan: (req: Record<string, unknown>): Promise<Record<string, unknown>> => sw("privacyPoolsPhase2Plan", req),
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
