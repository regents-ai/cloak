/**
 * Tauri v2 IPC wrapper + realistic BrowserMock fallback for Cloak's dev-gated
 * Windows Shielded Wallet workspace (`cloak-wallet` engine).
 */

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { save } from "@tauri-apps/plugin-dialog";
import { isTauriRuntime } from "./ipc";
import type {
  ActivityHistoryResponseDto,
  NotesAndUtxosResponseDto,
  PoolStatsResponseDto,
  ShieldedAction,
  ShieldedProgressEventDto,
  ShieldedQuoteHandleDto,
  ShieldedSentDto,
  ShieldedWalletDevStatusDto,
  ShieldedWalletNetwork,
  ShieldedWalletStatusDto,
  ShieldedActivityEntryDto,
  TransportMode,
} from "../types/shieldedWallet";
import { buildActivityCsv, buildActivityReceiptJson } from "./shieldedWallet";

const BROWSER_DEV_FLAG_KEY = "cloak.shieldedWalletDevEnabled";
const MOCK_PHRASE =
  "abandon ability able about above absent absorb abstract absurd abuse access accident";

class BrowserMockShieldedWallet {
  private devEnabled: boolean;
  private hasWallet = true;
  private isOpen = true;
  private network: ShieldedWalletNetwork = "ethereum";
  private transportMode: TransportMode = "tor";
  private canSend = true;
  private block = 26559011;
  private pendingQuotes = new Map<string, ShieldedAction>();
  private progressListeners = new Set<(evt: ShieldedProgressEventDto) => void>();
  private clipboardTimer: number | null = null;
  private activity: ShieldedActivityEntryDto[] = [
    {
      id: "act-1",
      timestamp: new Date(Date.now() - 95 * 60 * 1000).toISOString(),
      kind: "deposit",
      token: "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48",
      symbol: "USDC",
      decimals: 6,
      amountUnits: "500000000",
      feeUnits: "1250000",
      counterparty: "0x742d35Cc6634C0532925a3b844Bc454e4438f44e",
      txHash: "0x91af4c28e501b9247dc9f813ab6074e29100a21c845d0122",
      blockNumber: 26558890,
      status: "poi_standby",
      memo: "Monthly operating reserve",
    },
    {
      id: "act-2",
      timestamp: new Date(Date.now() - 28 * 60 * 60 * 1000).toISOString(),
      kind: "send",
      token: "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48",
      symbol: "USDC",
      decimals: 6,
      amountUnits: "100000000",
      feeUnits: "0",
      counterparty: "0zk1qy8a94c2e18bf50d34982f1900ac8821f0e39b412c7e",
      txHash: "0x3c1089be7a440d2f11a9e772441bc055ef8931a7cc901122",
      blockNumber: 26554112,
      status: "confirmed",
      memo: "=HYPERLINK(\"https://example.invalid\",\"invoice\")",
    },
    {
      id: "act-3",
      timestamp: new Date(Date.now() - 72 * 60 * 60 * 1000).toISOString(),
      kind: "withdraw",
      token: "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48",
      symbol: "USDC",
      decimals: 6,
      amountUnits: "100000000",
      feeUnits: "250000",
      counterparty: "0x742d35Cc6634C0532925a3b844Bc454e4438f44e",
      txHash: "0x7b98f03e2a11c488f500192b49cc8810aa76351290ff4411",
      blockNumber: 26546020,
      status: "confirmed",
      memo: null,
    },
  ];

  constructor() {
    let initial = false;
    if (typeof window !== "undefined") {
      const qs = new URLSearchParams(window.location.search).get("shieldedWalletDev");
      const stored = window.localStorage.getItem(BROWSER_DEV_FLAG_KEY);
      if (qs === "1" || qs === "true") initial = true;
      else if (stored !== null) initial = stored === "1";
      else {
        const metaEnv = (import.meta as { env?: Record<string, string | undefined> }).env;
        initial = Boolean(metaEnv?.VITE_CLOAK_SHIELDED_WALLET_DEV);
      }
    }
    this.devEnabled = initial;
  }

  private emitProgress(evt: ShieldedProgressEventDto) {
    for (const cb of this.progressListeners) cb(evt);
  }

  devStatus(): ShieldedWalletDevStatusDto {
    return {
      enabled: this.devEnabled,
      devToggleAvailable: true,
      gateSource: "browser-dev-preview",
      sidecarPresent: true,
      sidecarVerified: true,
      sidecarMessage: null,
      transportMode: this.transportMode,
      torSocksAddr: this.transportMode === "tor" ? "127.0.0.1:9050" : null,
    };
  }

  setDevEnabled(enabled: boolean): ShieldedWalletDevStatusDto {
    this.devEnabled = enabled;
    if (typeof window !== "undefined") {
      window.localStorage.setItem(BROWSER_DEV_FLAG_KEY, enabled ? "1" : "0");
    }
    return this.devStatus();
  }

  status(): ShieldedWalletStatusDto {
    const snapshot = this.hasWallet
      ? {
          block: this.block,
          private: [
            {
              token: "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48",
              symbol: "USDC",
              decimals: 6,
              available: "1250000000",
              pending: "500000000",
            },
            {
              token: "0xC02aaA39b223FE8D0A0e5C4F27eAD9083C756Cc2",
              symbol: "WETH",
              decimals: 18,
              available: "450000000000000000",
              pending: "0",
            },
          ],
          public: this.canSend
            ? [
                {
                  token: null,
                  symbol: "ETH",
                  decimals: 18,
                  amount: "820000000000000000",
                },
                {
                  token: "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48",
                  symbol: "USDC",
                  decimals: 6,
                  amount: "640000000",
                },
              ]
            : [],
        }
      : null;

    return {
      devEnabled: this.devEnabled,
      hasWallet: this.hasWallet,
      network: this.network,
      transportMode: this.transportMode,
      torSocksAddr: this.transportMode === "tor" ? "127.0.0.1:9050" : null,
      isOpen: this.hasWallet && this.isOpen,
      opened:
        this.hasWallet && this.isOpen
          ? {
              walletID: "wlt-preview-01",
              privateAddress:
                "0zk1qy9f8c2a4d71e5082a9b1407c3e6812d9a44f7c108e29b31654a90cd",
              publicAddress: this.canSend
                ? "0x742d35Cc6634C0532925a3b844Bc454e4438f44e"
                : null,
              canSend: this.canSend,
              snapshot,
            }
          : null,
      snapshot,
      savedAt: new Date(Date.now() - 4 * 60 * 1000).toISOString(),
      sidecarPresent: true,
      sidecarVerified: true,
      sidecarMessage: null,
    };
  }

  setNetwork(network: ShieldedWalletNetwork): ShieldedWalletStatusDto {
    this.network = network;
    return this.status();
  }

  newPhrase(): string {
    return MOCK_PHRASE;
  }

  create(): ShieldedWalletStatusDto {
    this.hasWallet = true;
    this.isOpen = true;
    this.canSend = true;
    return this.status();
  }

  importSecret(kind: "phrase" | "viewingKey"): ShieldedWalletStatusDto {
    this.hasWallet = true;
    this.isOpen = true;
    this.canSend = kind === "phrase";
    return this.status();
  }

  open(): ShieldedWalletStatusDto {
    this.isOpen = true;
    return this.status();
  }

  close(): ShieldedWalletStatusDto {
    this.isOpen = false;
    return this.status();
  }

  async sync(): Promise<ShieldedWalletStatusDto> {
    const start = this.block;
    const target = start + 12;
    this.emitProgress({ kind: "block", block: start + 6, target });
    await new Promise((r) => setTimeout(r, 120));
    this.block = target;
    this.emitProgress({ kind: "block", block: target, target });
    return this.status();
  }

  quote(action: ShieldedAction): ShieldedQuoteHandleDto {
    const amount = BigInt(action.amount);
    const protocolFee = action.kind === "send" ? 0n : (amount * 25n) / 10000n;
    const arrives = action.kind === "send" ? amount : amount - protocolFee;
    const quoteId = `q-${Date.now()}`;
    this.pendingQuotes.set(quoteId, action);
    return {
      quoteId,
      quote: {
        action,
        protocolFee: protocolFee.toString(),
        arrives: arrives.toString(),
        networkFee: "1850000000000000",
        transactions: [
          {
            gasLimit: "210000",
            maxFeePerGas: "8800000000",
            maxPriorityFeePerGas: "1000000000",
          },
        ],
      },
    };
  }

  async send(quoteId: string): Promise<ShieldedSentDto> {
    const action = this.pendingQuotes.get(quoteId);
    if (!action) throw new Error("This quote expired or was already sent. Review again.");
    this.pendingQuotes.delete(quoteId);
    this.emitProgress({ kind: "step", step: "proving" });
    await new Promise((r) => setTimeout(r, 100));
    this.emitProgress({ kind: "step", step: "sending" });
    await new Promise((r) => setTimeout(r, 80));
    this.emitProgress({ kind: "step", step: "confirming" });
    await new Promise((r) => setTimeout(r, 80));
    this.block += 1;
    const txHash = `0x${Date.now().toString(16)}a84c9201f74b2288e3`;
    this.activity.unshift({
      id: `act-${Date.now()}`,
      timestamp: new Date().toISOString(),
      kind: action.kind,
      token: action.token,
      symbol: action.token === null ? "ETH" : "USDC",
      decimals: action.token === null ? 18 : 6,
      amountUnits: action.amount,
      feeUnits: action.kind === "send" ? "0" : "250000",
      counterparty: "to" in action ? action.to : null,
      txHash,
      blockNumber: this.block,
      status: action.kind === "deposit" ? "poi_standby" : "confirmed",
      memo: null,
    });
    const snap = this.status().snapshot!;
    return { transactions: [txHash], snapshot: snap };
  }

  revealPhrase(): string {
    if (!this.canSend) {
      throw new Error(
        "This wallet was added with a viewing key, so it has no recovery phrase."
      );
    }
    return MOCK_PHRASE;
  }

  forget(): ShieldedWalletStatusDto {
    this.hasWallet = false;
    this.isOpen = false;
    return this.status();
  }

  poolStats(): PoolStatsResponseDto {
    return {
      status: "available",
      reason: null,
      network: this.network,
      asOfBlock: this.block - 18,
      updatedAt: new Date(Date.now() - 42 * 60 * 1000).toISOString(),
      isStale: true,
      staleReason: "Indexer snapshot is 42 minutes behind head block; sync to refresh.",
      totalShieldedEvents: 2146,
      disclaimer:
        "Event counts reflect shielded pool activity in each amount bucket, not distinct depositors. One participant or relayer can produce multiple events.",
      buckets: [
        {
          token: "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48",
          symbol: "USDC",
          label: "100 USDC",
          amountUnits: "100000000",
          decimals: 6,
          depositCount: 412,
          withdrawCount: 389,
          recent24hCount: 19,
        },
        {
          token: "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48",
          symbol: "USDC",
          label: "500 USDC",
          amountUnits: "500000000",
          decimals: 6,
          depositCount: 288,
          withdrawCount: 264,
          recent24hCount: 12,
        },
        {
          token: "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48",
          symbol: "USDC",
          label: "1,000 USDC",
          amountUnits: "1000000000",
          decimals: 6,
          depositCount: 341,
          withdrawCount: 318,
          recent24hCount: 14,
        },
        {
          token: null,
          symbol: "ETH",
          label: "0.1 ETH",
          amountUnits: "100000000000000000",
          decimals: 18,
          depositCount: 74,
          withdrawCount: 60,
          recent24hCount: 4,
        },
      ],
    };
  }

  notesAndUtxos(): NotesAndUtxosResponseDto {
    return {
      status: "available",
      reason: null,
      asOfBlock: this.block,
      notes: [
        {
          id: "note-1",
          token: "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48",
          symbol: "USDC",
          decimals: 6,
          amountUnits: "750000000",
          lockState: "spendable",
          lockReason: "Private Proof of Innocence verified; note is spendable now.",
          unlocksAt: null,
          blockNumber: 26552104,
          commitmentShort: "0x8a4c..e211",
          txHash: null,
        },
        {
          id: "note-2",
          token: "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48",
          symbol: "USDC",
          decimals: 6,
          amountUnits: "500000000",
          lockState: "spendable",
          lockReason: "Private Proof of Innocence verified; note is spendable now.",
          unlocksAt: null,
          blockNumber: 26554920,
          commitmentShort: "0x2f90..77ab",
          txHash: null,
        },
        {
          id: "note-3",
          token: "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48",
          symbol: "USDC",
          decimals: 6,
          amountUnits: "350000000",
          lockState: "poiStandby",
          lockReason: "Waiting for the 1-hour Private Proof of Innocence standby window.",
          unlocksAt: new Date(Date.now() + 24 * 60 * 1000).toISOString(),
          blockNumber: 26558890,
          commitmentShort: "0x55d1..09ce",
          txHash: "0x91af4c28e501b9247dc9f813ab6074e29100a21c845d0122",
        },
        {
          id: "note-4",
          token: "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48",
          symbol: "USDC",
          decimals: 6,
          amountUnits: "100000000",
          lockState: "inFlightBroadcast",
          lockReason: "Reserved by an in-flight shielded broadcast awaiting inclusion.",
          unlocksAt: null,
          blockNumber: null,
          commitmentShort: "0x11c8..4b30",
          txHash: "0x42e091b7c223009a",
        },
        {
          id: "note-5",
          token: "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48",
          symbol: "USDC",
          decimals: 6,
          amountUnits: "50000000",
          lockState: "unconfirmedBlock",
          lockReason: "Awaiting final block confirmation before POI eligibility starts.",
          unlocksAt: null,
          blockNumber: this.block,
          commitmentShort: "0x9e02..f419",
          txHash: "0x67ad18f402bb190e",
        },
      ],
    };
  }

  activityHistory(): ActivityHistoryResponseDto {
    return {
      status: "available",
      reason: null,
      entries: [...this.activity],
    };
  }

  async copySecret(text: string): Promise<number> {
    if (typeof navigator !== "undefined" && navigator.clipboard?.writeText) {
      await navigator.clipboard.writeText(text).catch(() => {});
    }
    if (this.clipboardTimer !== null && typeof window !== "undefined") {
      window.clearTimeout(this.clipboardTimer);
    }
    if (typeof window !== "undefined") {
      this.clipboardTimer = window.setTimeout(() => {
        this.clipboardTimer = null;
      }, 30_000);
    }
    return 30;
  }

  onProgress(cb: (evt: ShieldedProgressEventDto) => void): () => void {
    this.progressListeners.add(cb);
    return () => this.progressListeners.delete(cb);
  }
}

const mock = new BrowserMockShieldedWallet();

export const shieldedWalletIpc = {
  async devStatus(): Promise<ShieldedWalletDevStatusDto> {
    if (!isTauriRuntime()) return mock.devStatus();
    return invoke<ShieldedWalletDevStatusDto>("shielded_wallet_dev_status");
  },

  async setDevEnabled(enabled: boolean): Promise<ShieldedWalletDevStatusDto> {
    if (!isTauriRuntime()) return mock.setDevEnabled(enabled);
    return invoke<ShieldedWalletDevStatusDto>("shielded_wallet_set_dev_enabled", { enabled });
  },

  async status(): Promise<ShieldedWalletStatusDto> {
    if (!isTauriRuntime()) return mock.status();
    return invoke<ShieldedWalletStatusDto>("shielded_wallet_status");
  },

  async setNetwork(network: ShieldedWalletNetwork): Promise<ShieldedWalletStatusDto> {
    if (!isTauriRuntime()) return mock.setNetwork(network);
    return invoke<ShieldedWalletStatusDto>("shielded_wallet_set_network", { network });
  },

  async newPhrase(): Promise<string> {
    if (!isTauriRuntime()) return mock.newPhrase();
    return invoke<string>("shielded_wallet_new_phrase");
  },

  async create(phrase: string): Promise<ShieldedWalletStatusDto> {
    if (!isTauriRuntime()) return mock.create();
    return invoke<ShieldedWalletStatusDto>("shielded_wallet_create", { phrase });
  },

  async importSecret(
    kind: "phrase" | "viewingKey",
    secretValue: string
  ): Promise<ShieldedWalletStatusDto> {
    if (!isTauriRuntime()) return mock.importSecret(kind);
    return invoke<ShieldedWalletStatusDto>("shielded_wallet_import", {
      kind,
      secretValue,
    });
  },

  async open(): Promise<ShieldedWalletStatusDto> {
    if (!isTauriRuntime()) return mock.open();
    return invoke<ShieldedWalletStatusDto>("shielded_wallet_open");
  },

  async close(): Promise<ShieldedWalletStatusDto> {
    if (!isTauriRuntime()) return mock.close();
    return invoke<ShieldedWalletStatusDto>("shielded_wallet_close");
  },

  async sync(): Promise<ShieldedWalletStatusDto> {
    if (!isTauriRuntime()) return mock.sync();
    return invoke<ShieldedWalletStatusDto>("shielded_wallet_sync");
  },

  async quote(action: ShieldedAction): Promise<ShieldedQuoteHandleDto> {
    if (!isTauriRuntime()) return mock.quote(action);
    return invoke<ShieldedQuoteHandleDto>("shielded_wallet_quote", { action });
  },

  async send(quoteId: string): Promise<ShieldedSentDto> {
    if (!isTauriRuntime()) return mock.send(quoteId);
    return invoke<ShieldedSentDto>("shielded_wallet_send", { quoteId });
  },

  async faucet(): Promise<ShieldedWalletStatusDto> {
    if (!isTauriRuntime()) return mock.sync();
    return invoke<ShieldedWalletStatusDto>("shielded_wallet_faucet");
  },

  async revealPhrase(): Promise<string> {
    if (!isTauriRuntime()) return mock.revealPhrase();
    return invoke<string>("shielded_wallet_reveal_phrase");
  },

  async forget(): Promise<ShieldedWalletStatusDto> {
    if (!isTauriRuntime()) return mock.forget();
    return invoke<ShieldedWalletStatusDto>("shielded_wallet_forget");
  },

  async poolStats(): Promise<PoolStatsResponseDto> {
    if (!isTauriRuntime()) return mock.poolStats();
    return invoke<PoolStatsResponseDto>("shielded_wallet_pool_stats");
  },

  async notesAndUtxos(): Promise<NotesAndUtxosResponseDto> {
    if (!isTauriRuntime()) return mock.notesAndUtxos();
    return invoke<NotesAndUtxosResponseDto>("shielded_wallet_notes_and_utxos");
  },

  async activityHistory(): Promise<ActivityHistoryResponseDto> {
    if (!isTauriRuntime()) return mock.activityHistory();
    return invoke<ActivityHistoryResponseDto>("shielded_wallet_activity_history");
  },

  async copySecret(text: string, sensitive = true): Promise<number> {
    if (!isTauriRuntime()) return mock.copySecret(text);
    return invoke<number>("shielded_wallet_copy_secret", { text, sensitive });
  },

  async clearClipboard(): Promise<boolean> {
    if (!isTauriRuntime()) return true;
    return invoke<boolean>("shielded_wallet_clear_clipboard");
  },

  async exportActivity(
    format: "csv" | "json",
    includeUnredacted: boolean,
    entries: ShieldedActivityEntryDto[]
  ): Promise<string | null> {
    const ext = format === "csv" ? "csv" : "json";
    const defaultName = `cloak-shielded-activity-${includeUnredacted ? "unredacted" : "redacted"}.${ext}`;
    if (!isTauriRuntime()) {
      const content =
        format === "csv"
          ? buildActivityCsv(entries, includeUnredacted)
          : buildActivityReceiptJson(entries, includeUnredacted);
      const blob = new Blob([content], {
        type: format === "csv" ? "text/csv;charset=utf-8" : "application/json;charset=utf-8",
      });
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
      filters: [
        {
          name: format === "csv" ? "CSV spreadsheet" : "JSON receipt",
          extensions: [ext],
        },
      ],
    });
    if (!dest) return null;
    return invoke<string>("shielded_wallet_export_activity", {
      path: dest,
      format,
      includeUnredacted,
      entries,
    });
  },

  async onProgress(
    cb: (evt: ShieldedProgressEventDto) => void
  ): Promise<() => void> {
    if (!isTauriRuntime()) return mock.onProgress(cb);
    return listen<ShieldedProgressEventDto>("cloak://shielded-wallet-progress", (e) =>
      cb(e.payload)
    );
  },
};
