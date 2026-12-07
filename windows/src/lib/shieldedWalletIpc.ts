import { save } from "@tauri-apps/plugin-dialog";
import { isTauriRuntime, onEvent, rpc } from "./rpc";
import type {
  ActivityHistoryResponseDto,
  EphemeralVaultsResponseDto,
  HardwareDeriveRequestDto,
  HardwareDeriveResultDto,
  HardwareDevicesResponseDto,
  LeanPcsWhirRequestDto,
  LeanPcsWhirResponseDto,
  NotesAndUtxosResponseDto,
  PoolStatsResponseDto,
  PrivacyAuditResponseDto,
  PrivateAiFundExecuteRequestDto,
  PrivateAiFundExecuteResponseDto,
  PrivateAiFundQuoteRequestDto,
  PrivateAiFundQuoteResponseDto,
  PrivateSwapExecuteRequestDto,
  PrivateSwapExecuteResponseDto,
  PrivateSwapQuoteRequestDto,
  PrivateSwapQuoteResponseDto,
  ShieldedAction,
  ShieldedActivityEntryDto,
  ShieldedProgressEventDto,
  ShieldedQuoteHandleDto,
  ShieldedSentDto,
  ShieldedWalletDevStatusDto,
  ShieldedWalletNetwork,
  ShieldedWalletStatusDto,
  SupportedChainsResponseDto,
  SweepEphemeralRequestDto,
  SweepEphemeralResponseDto,
} from "../types/shieldedWallet";
import { buildActivityCsv, buildActivityReceiptJson } from "./shieldedWallet";

export const shieldedWalletIpc = {
  devStatus: (): Promise<ShieldedWalletDevStatusDto> => rpc("shielded_wallet_dev_status"),
  setDevEnabled: (enabled: boolean): Promise<ShieldedWalletDevStatusDto> => rpc("shielded_wallet_set_dev_enabled", { enabled }),
  status: (): Promise<ShieldedWalletStatusDto> => rpc("shielded_wallet_status"),
  setNetwork: (network: ShieldedWalletNetwork): Promise<ShieldedWalletStatusDto> => rpc("shielded_wallet_set_network", { network }),
  newPhrase: (): Promise<string> => rpc("shielded_wallet_new_phrase"),
  create: (phrase: string): Promise<ShieldedWalletStatusDto> => rpc("shielded_wallet_create", { phrase }),
  importSecret: (kind: "phrase" | "viewingKey", secretValue: string): Promise<ShieldedWalletStatusDto> =>
    rpc("shielded_wallet_import", { kind, secretValue }),
  open: (): Promise<ShieldedWalletStatusDto> => rpc("shielded_wallet_open"),
  close: (): Promise<ShieldedWalletStatusDto> => rpc("shielded_wallet_close"),
  sync: (): Promise<ShieldedWalletStatusDto> => rpc("shielded_wallet_sync"),
  quote: (action: ShieldedAction): Promise<ShieldedQuoteHandleDto> => rpc("shielded_wallet_quote", { action }),
  send: (quoteId: string): Promise<ShieldedSentDto> => rpc("shielded_wallet_send", { quoteId }),
  faucet: (): Promise<ShieldedWalletStatusDto> => rpc("shielded_wallet_faucet"),
  revealPhrase: (): Promise<string> => rpc("shielded_wallet_reveal_phrase"),
  forget: (): Promise<ShieldedWalletStatusDto> => rpc("shielded_wallet_forget"),
  poolStats: (): Promise<PoolStatsResponseDto> => rpc("shielded_wallet_pool_stats"),
  notesAndUtxos: (): Promise<NotesAndUtxosResponseDto> => rpc("shielded_wallet_notes_and_utxos"),
  activityHistory: (): Promise<ActivityHistoryResponseDto> => rpc("shielded_wallet_activity_history"),
  supportedChains: (): Promise<SupportedChainsResponseDto> => rpc("shielded_wallet_supported_chains"),
  privateSwapQuote: (request: PrivateSwapQuoteRequestDto): Promise<PrivateSwapQuoteResponseDto> =>
    rpc("shielded_wallet_private_swap_quote", { request }),
  privateSwapExecute: (request: PrivateSwapExecuteRequestDto): Promise<PrivateSwapExecuteResponseDto> =>
    rpc("shielded_wallet_private_swap_execute", { request }),
  fundAiQuote: (request: PrivateAiFundQuoteRequestDto): Promise<PrivateAiFundQuoteResponseDto> =>
    rpc("shielded_wallet_fund_ai_quote", { request }),
  fundAiExecute: (request: PrivateAiFundExecuteRequestDto): Promise<PrivateAiFundExecuteResponseDto> =>
    rpc("shielded_wallet_fund_ai_execute", { request }),
  hardwareDevices: (accountIndex = 0): Promise<HardwareDevicesResponseDto> =>
    rpc("shielded_wallet_hardware_devices", { accountIndex }),
  hardwareDerive: (request: HardwareDeriveRequestDto): Promise<HardwareDeriveResultDto> =>
    rpc("shielded_wallet_hardware_derive", { request }),
  ephemeralVaults: (): Promise<EphemeralVaultsResponseDto> => rpc("shielded_wallet_ephemeral_vaults"),
  sweepEphemeral: (request: SweepEphemeralRequestDto): Promise<SweepEphemeralResponseDto> =>
    rpc("shielded_wallet_sweep_ephemeral", { request }),
  privacyAudit: (): Promise<PrivacyAuditResponseDto> => rpc("shielded_wallet_privacy_audit"),
  leanPcsProveWhir: (request: LeanPcsWhirRequestDto): Promise<LeanPcsWhirResponseDto> =>
    rpc("shielded_wallet_lean_pcs_prove_whir", { request }, () => ({
      status: "unavailable",
      reason: "Upstream leanPCS WHIR proving requires the native cloak-wallet desktop binary.",
      result: null,
    })),
  copySecret: (text: string, sensitive = true): Promise<number> => rpc("shielded_wallet_copy_secret", { text, sensitive }),
  clearClipboard: (): Promise<boolean> => rpc("shielded_wallet_clear_clipboard", undefined, () => true),
  async exportActivity(
    format: "csv" | "json",
    includeUnredacted: boolean,
    entries: ShieldedActivityEntryDto[]
  ): Promise<string | null> {
    const ext = format === "csv" ? "csv" : "json";
    const defaultName = `cloak-shielded-activity-${includeUnredacted ? "unredacted" : "redacted"}.${ext}`;
    if (!isTauriRuntime()) {
      const content =
        format === "csv" ? buildActivityCsv(entries, includeUnredacted) : buildActivityReceiptJson(entries, includeUnredacted);
      const blob = new Blob([content], { type: format === "csv" ? "text/csv;charset=utf-8" : "application/json;charset=utf-8" });
      const url = URL.createObjectURL(blob);
      const link = document.createElement("a");
      link.href = url;
      link.download = defaultName;
      document.body.appendChild(link);
      link.click();
      link.remove();
      URL.revokeObjectURL(url);
      return defaultName;
    }
    const dest = await save({
      defaultPath: defaultName,
      filters: [{ name: format === "csv" ? "CSV spreadsheet" : "JSON receipt", extensions: [ext] }],
    });
    return dest ? rpc<string>("shielded_wallet_export_activity", { path: dest, format, includeUnredacted, entries }) : null;
  },
  onProgress: (cb: (evt: ShieldedProgressEventDto) => void): Promise<() => void> =>
    onEvent("cloak://shielded-wallet-progress", cb),
};
