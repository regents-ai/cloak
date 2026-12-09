import { save } from "@tauri-apps/plugin-dialog";
import { isTauriRuntime, onEvent, rpc } from "./rpc";
import type * as SW from "../types/shieldedWallet";
import { buildActivityCsv, buildActivityReceiptJson } from "./shieldedWallet";
import { triggerTextDownload } from "./ipc";

const sw = <T>(op: string, payload?: unknown, fallback?: () => T): Promise<T> =>
  rpc("shielded_wallet_call", payload === undefined ? { op } : { op, payload }, fallback);

export const shieldedWalletIpc = {
  devStatus: (): Promise<SW.ShieldedWalletDevStatusDto> => rpc("shielded_wallet_dev_status"),
  setDevEnabled: (enabled: boolean): Promise<SW.ShieldedWalletDevStatusDto> => rpc("shielded_wallet_set_dev_enabled", { enabled }),
  status: (): Promise<SW.ShieldedWalletStatusDto> => sw("status"),
  setNetwork: (network: SW.ShieldedWalletNetwork): Promise<SW.ShieldedWalletStatusDto> => sw("setNetwork", { network }),
  newPhrase: (): Promise<string> => sw("newPhrase"),
  create: (phrase: string): Promise<SW.ShieldedWalletStatusDto> => sw("create", { phrase }),
  importSecret: (kind: "phrase" | "viewingKey", secretValue: string): Promise<SW.ShieldedWalletStatusDto> => sw("import", { kind, secretValue }),
  open: (): Promise<SW.ShieldedWalletStatusDto> => sw("open"),
  unlock: (): Promise<SW.ShieldedWalletStatusDto> => sw("unlock"),
  close: (): Promise<SW.ShieldedWalletStatusDto> => sw("close"),
  sync: (): Promise<SW.ShieldedWalletStatusDto> => sw("sync"),
  quote: (action: SW.ShieldedAction): Promise<SW.ShieldedQuoteHandleDto> => sw("quote", { action }),
  send: (quoteId: string): Promise<SW.ShieldedSentDto> => sw("send", { quoteId }),
  faucet: (): Promise<SW.ShieldedWalletStatusDto> => sw("faucet"),
  revealPhrase: (): Promise<string> => sw("revealPhrase"),
  forget: (): Promise<SW.ShieldedWalletStatusDto> => sw("forget"),
  poolStats: (protocol?: "railgun" | "privacy_pools_v2"): Promise<SW.PoolStatsResponseDto> => sw("poolStats", protocol ? { protocol } : undefined),
  prewarmArtifacts: (): Promise<{ ready: boolean; cachedCircuits?: string[]; missingCircuits?: string[] }> => sw("prewarmArtifacts"),
  stealthAddress: (): Promise<SW.StealthAddressInfoDto> => sw("stealthAddress"),
  bn254Advisory: (): Promise<SW.Bn254AdvisoryDto & { status?: string; advisory?: null }> => sw("bn254Advisory"),
  privacyPoolsState: (): Promise<SW.PrivacyPoolsLiveStateDto> => sw("privacyPoolsState"),
  privacyPoolsPrewarm: (circuits?: string[]): Promise<SW.PrivacyPoolsLiveStateDto> => sw("privacyPoolsPrewarm", circuits ? { circuits } : {}),
  privacyPoolsSync: (): Promise<SW.PrivacyPoolsLiveStateDto> => sw("privacyPoolsSync"),
  privacyPoolsPrepare: (request: SW.PrivacyPoolsPrepareRequestDto): Promise<SW.PrivacyPoolsPreparedPlanDto> => sw("privacyPoolsPrepare", request),
  privacyPoolsExecute: (request: SW.PrivacyPoolsExecuteRequestDto): Promise<SW.PrivacyPoolsExecutedReplyDto> => sw("privacyPoolsExecute", request),
  privacyPoolsReconcile: (opId?: string): Promise<SW.PrivacyPoolsLiveStateDto> => sw("privacyPoolsReconcile", opId ? { opId } : {}),
  notesAndUtxos: (): Promise<SW.NotesAndUtxosResponseDto> => sw("notesAndUtxos"),
  activityHistory: (): Promise<SW.ActivityHistoryResponseDto> => sw("activityHistory"),
  supportedChains: (): Promise<SW.SupportedChainsResponseDto> => sw("supportedChains"),
  privateSwapQuote: (request: SW.PrivateSwapQuoteRequestDto): Promise<SW.PrivateSwapQuoteResponseDto> => sw("privateSwapQuote", request),
  privateSwapExecute: (request: SW.PrivateSwapExecuteRequestDto): Promise<SW.PrivateSwapExecuteResponseDto> => sw("privateSwapExecute", request),
  fundAiQuote: (request: SW.PrivateAiFundQuoteRequestDto): Promise<SW.PrivateAiFundQuoteResponseDto> => sw("fundAiQuote", request),
  fundAiExecute: (request: SW.PrivateAiFundExecuteRequestDto): Promise<SW.PrivateAiFundExecuteResponseDto> => sw("fundAiExecute", request),
  hardwareDevices: (accountIndex = 0): Promise<SW.HardwareDevicesResponseDto> => sw("hardwareDevices", { accountIndex }),
  hardwareDerive: (request: SW.HardwareDeriveRequestDto): Promise<SW.HardwareDeriveResultDto> => sw("hardwareDerive", request),
  ephemeralVaults: (): Promise<SW.EphemeralVaultsResponseDto> => sw("ephemeralVaults"),
  sweepEphemeral: (request: SW.SweepEphemeralRequestDto): Promise<SW.SweepEphemeralResponseDto> => sw("sweepEphemeral", request),
  privacyAudit: (): Promise<SW.PrivacyAuditResponseDto> => sw("privacyAudit"),
  leanPcsProveWhir: (request: SW.LeanPcsWhirRequestDto): Promise<SW.LeanPcsWhirResponseDto> =>
    sw("leanPcsProveWhir", request, () => ({ status: "unavailable", reason: "Upstream leanPCS WHIR proving requires the native cloak-wallet desktop binary.", result: null })),
  copySecret: (text: string, sensitive = true): Promise<number> => sw("copySecret", { text, sensitive }),
  clearClipboard: (): Promise<boolean> => sw("clearClipboard", undefined, () => true),
  async exportActivity(format: "csv" | "json", includeUnredacted: boolean, entries: SW.ShieldedActivityEntryDto[]): Promise<string | null> {
    const filename = `cloak-shielded-activity-${includeUnredacted ? "unredacted" : "redacted"}.${format}`;
    if (!isTauriRuntime()) {
      const content = format === "csv" ? buildActivityCsv(entries, includeUnredacted) : buildActivityReceiptJson(entries, includeUnredacted);
      triggerTextDownload({ filename, mimeType: format === "csv" ? "text/csv;charset=utf-8" : "application/json;charset=utf-8", content });
      return filename;
    }
    const dest = await save({ defaultPath: filename, filters: [{ name: format === "csv" ? "CSV spreadsheet" : "JSON receipt", extensions: [format] }] });
    return dest ? sw<string>("exportActivity", { path: dest, format, includeUnredacted, entries }) : null;
  },
  onProgress: (cb: (evt: SW.ShieldedProgressEventDto) => void): Promise<() => void> => onEvent("cloak://shielded-wallet-progress", cb),
};
