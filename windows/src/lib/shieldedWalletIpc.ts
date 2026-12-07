import { save } from "@tauri-apps/plugin-dialog";
import { isTauriRuntime, onEvent, rpc } from "./rpc";
import type * as SW from "../types/shieldedWallet";
import { buildActivityCsv, buildActivityReceiptJson } from "./shieldedWallet";
import { triggerTextDownload } from "./parityIpc";

export const shieldedWalletIpc = {
  devStatus: (): Promise<SW.ShieldedWalletDevStatusDto> => rpc("shielded_wallet_dev_status"),
  setDevEnabled: (enabled: boolean): Promise<SW.ShieldedWalletDevStatusDto> => rpc("shielded_wallet_set_dev_enabled", { enabled }),
  status: (): Promise<SW.ShieldedWalletStatusDto> => rpc("shielded_wallet_status"),
  setNetwork: (network: SW.ShieldedWalletNetwork): Promise<SW.ShieldedWalletStatusDto> => rpc("shielded_wallet_set_network", { network }),
  newPhrase: (): Promise<string> => rpc("shielded_wallet_new_phrase"),
  create: (phrase: string): Promise<SW.ShieldedWalletStatusDto> => rpc("shielded_wallet_create", { phrase }),
  importSecret: (kind: "phrase" | "viewingKey", secretValue: string): Promise<SW.ShieldedWalletStatusDto> => rpc("shielded_wallet_import", { kind, secretValue }),
  open: (): Promise<SW.ShieldedWalletStatusDto> => rpc("shielded_wallet_open"),
  close: (): Promise<SW.ShieldedWalletStatusDto> => rpc("shielded_wallet_close"),
  sync: (): Promise<SW.ShieldedWalletStatusDto> => rpc("shielded_wallet_sync"),
  quote: (action: SW.ShieldedAction): Promise<SW.ShieldedQuoteHandleDto> => rpc("shielded_wallet_quote", { action }),
  send: (quoteId: string): Promise<SW.ShieldedSentDto> => rpc("shielded_wallet_send", { quoteId }),
  faucet: (): Promise<SW.ShieldedWalletStatusDto> => rpc("shielded_wallet_faucet"),
  revealPhrase: (): Promise<string> => rpc("shielded_wallet_reveal_phrase"),
  forget: (): Promise<SW.ShieldedWalletStatusDto> => rpc("shielded_wallet_forget"),
  poolStats: (): Promise<SW.PoolStatsResponseDto> => rpc("shielded_wallet_pool_stats"),
  notesAndUtxos: (): Promise<SW.NotesAndUtxosResponseDto> => rpc("shielded_wallet_notes_and_utxos"),
  activityHistory: (): Promise<SW.ActivityHistoryResponseDto> => rpc("shielded_wallet_activity_history"),
  supportedChains: (): Promise<SW.SupportedChainsResponseDto> => rpc("shielded_wallet_supported_chains"),
  privateSwapQuote: (request: SW.PrivateSwapQuoteRequestDto): Promise<SW.PrivateSwapQuoteResponseDto> => rpc("shielded_wallet_private_swap_quote", { request }),
  privateSwapExecute: (request: SW.PrivateSwapExecuteRequestDto): Promise<SW.PrivateSwapExecuteResponseDto> => rpc("shielded_wallet_private_swap_execute", { request }),
  fundAiQuote: (request: SW.PrivateAiFundQuoteRequestDto): Promise<SW.PrivateAiFundQuoteResponseDto> => rpc("shielded_wallet_fund_ai_quote", { request }),
  fundAiExecute: (request: SW.PrivateAiFundExecuteRequestDto): Promise<SW.PrivateAiFundExecuteResponseDto> => rpc("shielded_wallet_fund_ai_execute", { request }),
  hardwareDevices: (accountIndex = 0): Promise<SW.HardwareDevicesResponseDto> => rpc("shielded_wallet_hardware_devices", { accountIndex }),
  hardwareDerive: (request: SW.HardwareDeriveRequestDto): Promise<SW.HardwareDeriveResultDto> => rpc("shielded_wallet_hardware_derive", { request }),
  ephemeralVaults: (): Promise<SW.EphemeralVaultsResponseDto> => rpc("shielded_wallet_ephemeral_vaults"),
  sweepEphemeral: (request: SW.SweepEphemeralRequestDto): Promise<SW.SweepEphemeralResponseDto> => rpc("shielded_wallet_sweep_ephemeral", { request }),
  privacyAudit: (): Promise<SW.PrivacyAuditResponseDto> => rpc("shielded_wallet_privacy_audit"),
  leanPcsProveWhir: (request: SW.LeanPcsWhirRequestDto): Promise<SW.LeanPcsWhirResponseDto> =>
    rpc("shielded_wallet_lean_pcs_prove_whir", { request }, () => ({
      status: "unavailable", reason: "Upstream leanPCS WHIR proving requires the native cloak-wallet desktop binary.", result: null,
    })),
  copySecret: (text: string, sensitive = true): Promise<number> => rpc("shielded_wallet_copy_secret", { text, sensitive }),
  clearClipboard: (): Promise<boolean> => rpc("shielded_wallet_clear_clipboard", undefined, () => true),
  async exportActivity(format: "csv" | "json", includeUnredacted: boolean, entries: SW.ShieldedActivityEntryDto[]): Promise<string | null> {
    const ext = format === "csv" ? "csv" : "json";
    const filename = `cloak-shielded-activity-${includeUnredacted ? "unredacted" : "redacted"}.${ext}`;
    if (!isTauriRuntime()) {
      const content = format === "csv" ? buildActivityCsv(entries, includeUnredacted) : buildActivityReceiptJson(entries, includeUnredacted);
      triggerTextDownload({ filename, mimeType: format === "csv" ? "text/csv;charset=utf-8" : "application/json;charset=utf-8", content });
      return filename;
    }
    const dest = await save({ defaultPath: filename, filters: [{ name: format === "csv" ? "CSV spreadsheet" : "JSON receipt", extensions: [ext] }] });
    return dest ? rpc<string>("shielded_wallet_export_activity", { path: dest, format, includeUnredacted, entries }) : null;
  },
  onProgress: (cb: (evt: SW.ShieldedProgressEventDto) => void): Promise<() => void> => onEvent("cloak://shielded-wallet-progress", cb),
};
