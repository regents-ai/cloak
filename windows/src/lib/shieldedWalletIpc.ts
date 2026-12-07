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
  EphemeralVaultStatusDto,
  EphemeralVaultsResponseDto,
  HardwareCustodyMetadataDto,
  HardwareDeriveRequestDto,
  HardwareDeriveResultDto,
  HardwareDevicesResponseDto,
  NotesAndUtxosResponseDto,
  PoolStatsResponseDto,
  PrivacyAuditResponseDto,
  LeanPcsWhirRequestDto,
  LeanPcsWhirResponseDto,
  PrivateAiFundExecuteRequestDto,
  PrivateAiFundExecuteResponseDto,
  PrivateAiFundQuoteRequestDto,
  PrivateAiFundQuoteResponseDto,
  PrivateSwapExecuteRequestDto,
  PrivateSwapExecuteResponseDto,
  PrivateSwapQuoteRequestDto,
  PrivateSwapQuoteResponseDto,
  ShieldedAction,
  ShieldedProgressEventDto,
  ShieldedQuoteHandleDto,
  ShieldedSentDto,
  ShieldedWalletDevStatusDto,
  ShieldedWalletNetwork,
  ShieldedWalletStatusDto,
  ShieldedActivityEntryDto,
  SupportedChainsResponseDto,
  SweepEphemeralRequestDto,
  SweepEphemeralResponseDto,
  TransportMode,
} from "../types/shieldedWallet";
import { buildActivityCsv, buildActivityReceiptJson, chainDisplayName } from "./shieldedWallet";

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
  private ephemeralCounter = 1;
  private consumedPhase3Hashes = new Set<string>();
  private activeCustody: HardwareCustodyMetadataDto | null = null;
  private ephemeralVaultsList: EphemeralVaultStatusDto[] = [
    {
      addressIndex: 1,
      ephemeralAddress: "0x742d35Cc6634C0532925a3b844Bc454e44380001",
      target: "veniceBaseUsdc",
      destinationChainId: 8453,
      tokenSymbol: "USDC",
      fundedAmountDecimal: "25.00",
      liveUsdcDecimal: "12.40",
      liveEthDecimal: "0.0004",
      fundingTxHash: "0x91af4c28e501b9247dc9f813ab6074e29100a21c845d0122",
      destinationDepositAddress: null,
      activationTxHash: null,
      activationStatus: "funded_ephemeral_only",
      createdAtUnix: Math.floor(Date.now() / 1000) - 5400,
      status: "funded",
      sweepTxHash: null,
    },
    {
      addressIndex: 2,
      ephemeralAddress: "0x742d35Cc6634C0532925a3b844Bc454e44380002",
      target: "zkapiEth",
      destinationChainId: 1,
      tokenSymbol: "ETH",
      fundedAmountDecimal: "0.025",
      liveUsdcDecimal: "0",
      liveEthDecimal: "0.0021",
      fundingTxHash: "0x3c1089be7a440d2f11a9e772441bc055ef8931a7cc901122",
      destinationDepositAddress: "0x9008D19f58AAbD9eD0D60971565AA8510560ab41",
      activationTxHash: "0x7b98f03e2a11c488f500192b49cc8810aa76351290ff4411",
      activationStatus: "activated",
      createdAtUnix: Math.floor(Date.now() / 1000) - 86400,
      status: "activated",
      sweepTxHash: null,
    },
  ];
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
    this.activeCustody = null;
    return this.status();
  }

  hardwareDevices(accountIndex = 0): HardwareDevicesResponseDto {
    return {
      status: "available",
      reason: null,
      engineSupported: true,
      usbOnly: true,
      bluetoothBlocked: true,
      custodyModel: "hardware_derived_software",
      challengeMessage: `Cloak Shielded Wallet Key Derivation v1\nAccount: ${accountIndex}\nChain: RAILGUN 0zk\nOnly sign this message in Cloak to derive your shielded wallet viewing and spending keys.`,
      derivationPath: `m/44'/60'/0'/0/${accountIndex}`,
      minimumVersions: {
        ledgerEthereumApp: "1.11.0",
        ledgerNanoSPlus: "1.1.0",
        ledgerNanoX: "2.2.3",
        ledgerStax: "1.3.0",
        ledgerFlex: "1.1.0",
        trezorOne: "1.12.1",
        trezorModelT: "2.6.4",
        trezorSafe3: "2.7.0",
        trezorSafe5: "2.7.0",
      },
      devices: [
        {
          deviceId: "usb-ledger-nano-x-01",
          vendor: "ledger",
          model: "nano_x",
          transport: "usb_hid",
          firmwareVersion: "2.2.4",
          appVersion: "1.12.0",
          versionAllowed: true,
          blockReason: null,
        },
        {
          deviceId: "usb-trezor-safe-5-01",
          vendor: "trezor",
          model: "trezor_safe_5",
          transport: "usb_hid",
          firmwareVersion: "2.8.0",
          appVersion: null,
          versionAllowed: true,
          blockReason: null,
        },
        {
          deviceId: "ble-ledger-nano-x-02",
          vendor: "ledger",
          model: "nano_x",
          transport: "bluetooth",
          firmwareVersion: "2.2.4",
          appVersion: "1.12.0",
          versionAllowed: false,
          blockReason:
            "Refused bluetooth transport: Shielded Wallet hardware custody is USB-only (`usb_hid`). Bluetooth/BLE, wireless, NFC, and network bridges are disabled fail-closed.",
        },
        {
          deviceId: "usb-ledger-nano-s-eol",
          vendor: "ledger",
          model: "nano_s",
          transport: "usb_hid",
          firmwareVersion: "2.1.0",
          appVersion: "1.12.0",
          versionAllowed: false,
          blockReason:
            "Ledger Nano S is end-of-life and blocked fail-closed. Upgrade to Nano S Plus, Nano X (USB-only), Stax, or Flex.",
        },
        {
          deviceId: "usb-ledger-old-eth-app",
          vendor: "ledger",
          model: "nano_s_plus",
          transport: "usb_hid",
          firmwareVersion: "1.1.2",
          appVersion: "1.10.4",
          versionAllowed: false,
          blockReason:
            "Blocked unsafe Ledger Ethereum app v1.10.4. Minimum allowed Ethereum app version is v1.11.0; update in Ledger Live over USB.",
        },
      ],
      disclosureSummary:
        "Hardware-derived software custody: your Ledger or Trezor signs a one-time USB message to deterministically derive your RAILGUN 0zk wallet. Derived 0zk spending keys are stored encrypted on this device; this is NOT on-device 0zk signing.",
      activeCustody: this.activeCustody,
    };
  }

  hardwareDerive(request: HardwareDeriveRequestDto): HardwareDeriveResultDto {
    if (!request.disclosureAcknowledged) {
      throw new Error(
        "You must acknowledge the hardware-derived software custody disclosure before deriving keys."
      );
    }
    if (request.transport !== "usb_hid") {
      throw new Error(
        `Refused ${request.transport} transport: Shielded Wallet hardware custody is USB-only.`
      );
    }
    if (request.model === "nano_s") {
      throw new Error("Ledger Nano S is end-of-life and blocked fail-closed.");
    }
    const sigClean = request.signatureHex.trim().replace(/^0x/i, "");
    if (!/^[0-9a-fA-F]{130}$/.test(sigClean)) {
      throw new Error(
        "Hardware challenge signature must be a 65-byte hex string (130 hex characters)."
      );
    }
    const custody: HardwareCustodyMetadataDto = {
      custodyModel: "hardware_derived_software",
      vendor: request.vendor,
      model: request.model,
      transport: "usb_hid",
      firmwareVersion: request.firmwareVersion,
      appVersion: request.appVersion,
      accountIndex: request.accountIndex,
      derivationPath: `m/44'/60'/0'/0/${request.accountIndex}`,
      deviceAddress: request.deviceAddress,
      derivedAtUnix: Math.floor(Date.now() / 1000),
      disclosureSummary:
        "Hardware-derived software custody: your Ledger or Trezor signs a one-time USB message to deterministically derive your RAILGUN 0zk wallet. Derived 0zk spending keys are stored encrypted on this device; this is NOT on-device 0zk signing.",
    };
    this.hasWallet = true;
    this.isOpen = true;
    this.canSend = true;
    this.activeCustody = custody;
    return {
      walletId: "wlt-hw-preview-01",
      privateAddress:
        "0zk1qy9f8c2a4d71e5082a9b1407c3e6812d9a44f7c108e29b31654a90cd",
      publicAddress: request.deviceAddress,
      custody,
    };
  }

  ephemeralVaults(): EphemeralVaultsResponseDto {
    return {
      status: this.ephemeralVaultsList.length === 0 ? "empty" : "available",
      reason: null,
      vaults: [...this.ephemeralVaultsList],
    };
  }

  sweepEphemeral(request: SweepEphemeralRequestDto): SweepEphemeralResponseDto {
    const own0zk =
      "0zk1qy9f8c2a4d71e5082a9b1407c3e6812d9a44f7c108e29b31654a90cd";
    if (request.destinationPrivateAddress) {
      const dest = request.destinationPrivateAddress.trim();
      if (/^0x/i.test(dest)) {
        throw new Error(
          "Refusing to sweep ephemeral funds to a public 0x EOA address. Ephemeral vaults may only be swept back into your own 0zk shielded pool."
        );
      }
      if (dest !== own0zk) {
        throw new Error(
          "Refusing sweep destination that does not match your currently opened 0zk shielded address."
        );
      }
    }
    const idx = this.ephemeralVaultsList.findIndex(
      (v) => v.addressIndex === request.addressIndex
    );
    if (idx === -1) {
      throw new Error(`No ephemeral vault found for index #${request.addressIndex}.`);
    }
    const vault = this.ephemeralVaultsList[idx];
    if (vault.status === "swept") {
      throw new Error(`Ephemeral vault #${request.addressIndex} was already swept.`);
    }
    const txHash = `0x${"e9".repeat(32)}`;
    const sweptAmount =
      vault.tokenSymbol === "ETH" ? vault.liveEthDecimal : vault.liveUsdcDecimal;
    this.ephemeralVaultsList[idx] = {
      ...vault,
      liveUsdcDecimal: "0",
      liveEthDecimal: "0",
      status: "swept",
      sweepTxHash: txHash,
    };
    return {
      addressIndex: vault.addressIndex,
      ephemeralAddress: vault.ephemeralAddress,
      sweptTokenSymbol: vault.tokenSymbol,
      sweptAmountDecimal: sweptAmount,
      destinationPrivateAddress: own0zk,
      txHash,
      status: "swept",
    };
  }

  privacyAudit(): PrivacyAuditResponseDto {
    return {
      status: "available",
      reason: null,
      report: {
        chainId: this.network === "arbitrum" ? 42161 : this.network === "polygon" ? 137 : 1,
        auditedAtUnix: Math.floor(Date.now() / 1000),
        stateFileEncryptedV2: true,
        statePermissionsOctal: "0600",
        opaqueStateFilename: true,
        artifactsVerifiedCount: 6,
        artifactsTotalPinned: 6,
        tamperedArtifactPaths: [],
        rpcQuorumCount: 3,
        rpcQuorumAgreed: true,
        chainlinkLive: true,
        ethUsdPrice: "2504.25",
        usdcUsdPrice: "1.0001",
        oracleAgeSeconds: 38,
        poiPosture: "enforced",
        tlsResumptionDisabled: true,
        ephemeralVaultCount: this.ephemeralVaultsList.length,
        ephemeralReuseCount: 0,
        mainEoaCollisionCount: 0,
        consumedQuoteCount: this.consumedPhase3Hashes.size + 2,
      },
    };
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

  supportedChains(): SupportedChainsResponseDto {
    return {
      status: "available",
      reason: null,
      isFallbackCatalog: false,
      chains: [
        {
          chainId: 1,
          name: "Ethereum",
          nativeSymbol: "ETH",
          isTestnet: false,
          hasNativeRailgunPool: true,
          availableRails: ["direct", "cow", "across", "cctp"],
          supportedTokens: ["ETH", "WETH", "USDC", "DAI"],
          enabled: true,
        },
        {
          chainId: 42161,
          name: "Arbitrum",
          nativeSymbol: "ETH",
          isTestnet: false,
          hasNativeRailgunPool: true,
          availableRails: ["direct", "cow", "across", "cctp"],
          supportedTokens: ["ETH", "WETH", "USDC", "USDT"],
          enabled: true,
        },
        {
          chainId: 137,
          name: "Polygon",
          nativeSymbol: "POL",
          isTestnet: false,
          hasNativeRailgunPool: true,
          availableRails: ["direct", "across", "cctp"],
          supportedTokens: ["POL", "USDC", "WETH"],
          enabled: true,
        },
        {
          chainId: 8453,
          name: "Base",
          nativeSymbol: "ETH",
          isTestnet: false,
          hasNativeRailgunPool: false,
          availableRails: ["cow", "across", "cctp"],
          supportedTokens: ["ETH", "USDC"],
          enabled: true,
        },
        {
          chainId: 5042,
          name: "Arc",
          nativeSymbol: "USDC",
          isTestnet: false,
          hasNativeRailgunPool: false,
          availableRails: ["cctp", "across"],
          supportedTokens: ["USDC"],
          enabled: true,
        },
        {
          chainId: 4217,
          name: "Tempo",
          nativeSymbol: "USDC.e",
          isTestnet: false,
          hasNativeRailgunPool: false,
          availableRails: ["across"],
          supportedTokens: ["USDC.e"],
          enabled: true,
        },
        {
          chainId: 11155111,
          name: "Sepolia",
          nativeSymbol: "ETH",
          isTestnet: true,
          hasNativeRailgunPool: true,
          availableRails: ["direct", "cow"],
          supportedTokens: ["ETH", "WETH", "USDC"],
          enabled: true,
        },
      ],
    };
  }

  privateSwapQuote(request: PrivateSwapQuoteRequestDto): PrivateSwapQuoteResponseDto {
    const nowUnix = Math.floor(Date.now() / 1000);
    const sellNum = Number.parseFloat(request.sellAmountDecimal);
    const validNum = Number.isFinite(sellNum) && sellNum > 0;
    const isEthToUsdc =
      request.sellTokenSymbol.toUpperCase() === "ETH" &&
      request.buyTokenSymbol.toUpperCase() === "USDC";
    const isUsdcToEth =
      request.sellTokenSymbol.toUpperCase() === "USDC" &&
      request.buyTokenSymbol.toUpperCase() === "ETH";
    const rate = isEthToUsdc ? 2500 : isUsdcToEth ? 0.0004 : 1.0;
    const expected = validNum ? sellNum * rate * 0.9975 : 0;
    const slipFrac = Math.min(request.maxSlippageBps, 300) / 10000;
    const minBuy = expected * (1 - slipFrac);
    const fee = validNum ? sellNum * 0.0025 : 0;
    const rail =
      request.preferredRail ??
      (request.sourceChainId === request.destinationChainId ? "cow" : "across");
    const quoteId = `preview-swap-${crypto.randomUUID().slice(0, 8)}`;
    const hashSeed = `${quoteId}:${request.sourceChainId}:${request.destinationChainId}:${request.sellAmountDecimal}`;
    const exactQuoteSha256 = Array.from(hashSeed)
      .reduce((acc, ch) => (acc * 31 + ch.charCodeAt(0)) >>> 0, 7)
      .toString(16)
      .padStart(64, "a");

    const reasons = [];
    if (!validNum) {
      reasons.push({
        code: "invalid_numeric_field",
        message: "Sell amount must be a positive decimal number.",
      });
    }
    if (request.maxSlippageBps > 300 || request.maxSlippageBps < 0) {
      reasons.push({
        code: "slippage_exceeds_ceiling",
        message: "Requested slippage exceeds Cloak's 3.00% hard ceiling.",
      });
    }

    const quote = {
      quoteId,
      rail,
      sourceChainId: request.sourceChainId,
      destinationChainId: request.destinationChainId,
      sellTokenSymbol: request.sellTokenSymbol.toUpperCase(),
      sellTokenAddress: request.sellTokenAddress,
      buyTokenSymbol: request.buyTokenSymbol.toUpperCase(),
      buyTokenAddress: request.buyTokenAddress,
      sellAmountDecimal: request.sellAmountDecimal,
      expectedBuyAmountDecimal: expected.toFixed(6).replace(/\.?0+$/, ""),
      minBuyAmountDecimal: minBuy.toFixed(6).replace(/\.?0+$/, ""),
      feeDecimal: fee.toFixed(6).replace(/\.?0+$/, ""),
      slippageBps: Math.min(request.maxSlippageBps, 50),
      priceImpactBps: 18,
      chainlinkOracle: {
        feedAddress: "0x5f4eC3Df9cbd43714FE2740f5E3616155c5b8419",
        pairLabel: `${request.sellTokenSymbol.toUpperCase()} / ${request.buyTokenSymbol.toUpperCase()}`,
        referenceRateDecimal: String(rate),
        updatedAtUnix: nowUnix - 42,
        heartbeatSeconds: 3600,
        roundId: "18446744073709551617",
      },
      isolatedTorCircuitId:
        this.transportMode === "tor" ? `tor-swap-${quoteId.slice(-8)}` : null,
      routerAddress: "0x9008D19f58AAbD9eD0D60971565AA8510560ab41",
      recipientAddress: request.recipientAddress,
      expiresAtUnix: nowUnix + 120,
      exactQuoteSha256,
    };

    return {
      status: "available",
      reason: null,
      quote,
      verification: {
        approved: reasons.length === 0,
        reasons,
        verifiedQuoteSha256: reasons.length === 0 ? exactQuoteSha256 : null,
        oracleDeviationBps: 25,
      },
    };
  }

  privateSwapExecute(request: PrivateSwapExecuteRequestDto): PrivateSwapExecuteResponseDto {
    if (this.consumedPhase3Hashes.has(request.exactQuoteSha256)) {
      throw new Error("This quote hash was already submitted. Request a fresh quote.");
    }
    this.consumedPhase3Hashes.add(request.exactQuoteSha256);
    return {
      quoteId: request.quoteId,
      exactQuoteSha256: request.exactQuoteSha256,
      txHash: `0x${"b4".repeat(32)}`,
      status: "submitted_preview",
      submittedAtUnix: Math.floor(Date.now() / 1000),
    };
  }

  fundAiQuote(request: PrivateAiFundQuoteRequestDto): PrivateAiFundQuoteResponseDto {
    const nowUnix = Math.floor(Date.now() / 1000);
    const amountNum = Number.parseFloat(request.sourceAmountDecimal);
    const validNum = Number.isFinite(amountNum) && amountNum > 0;
    const idx = this.ephemeralCounter++;
    const hexIdx = idx.toString(16).padStart(4, "0");
    const freshEphemeralAddress = `0x742d35cc6634c0532925a3b844bc454e4438${hexIdx}`;
    const destChainId =
      request.target === "zkapiEth" ? 1 : request.target === "veniceBaseUsdc" ? 8453 : 4217;
    const destToken =
      request.target === "zkapiEth"
        ? "ETH"
        : request.target === "veniceBaseUsdc"
          ? "USDC"
          : "USDC.e";
    const fee = validNum ? amountNum * 0.012 : 0;
    const minReceived = validNum ? Math.max(0, amountNum - fee) * 0.995 : 0;
    const estUsd =
      request.target === "zkapiEth" ? minReceived * 2500 : minReceived;
    const quoteId = `preview-aifund-${crypto.randomUUID().slice(0, 8)}`;
    const exactQuoteSha256 = Array.from(`${quoteId}:${freshEphemeralAddress}`)
      .reduce((acc, ch) => (acc * 33 + ch.charCodeAt(0)) >>> 0, 11)
      .toString(16)
      .padStart(64, "c");

    const reasons = [];
    if (!validNum) {
      reasons.push({
        code: "invalid_numeric_field",
        message: "Funding amount must be a positive decimal number.",
      });
    }

    const quote = {
      quoteId,
      target: request.target,
      sourceChainId: request.sourceChainId,
      destinationChainId: destChainId as 1 | 8453 | 4217,
      sourceTokenSymbol: request.sourceTokenSymbol.toUpperCase(),
      sourceTokenAddress: request.sourceTokenAddress,
      sourceAmountDecimal: request.sourceAmountDecimal,
      destinationTokenSymbol: destToken,
      freshEphemeralAddress,
      addressIndex: idx,
      isolatedTorCircuitId: `tor-aifund-${hexIdx}${quoteId.slice(-4)}`,
      routeSummary: `${chainDisplayName(request.sourceChainId)} Shielded ${request.sourceTokenSymbol.toUpperCase()} → ${request.target === "zkapiEth" ? "Direct" : "Across"} → ${chainDisplayName(destChainId as 1 | 8453 | 4217)} Ephemeral ${destToken}`,
      estimatedAiCreditsUsd: estUsd.toFixed(2),
      minReceivedDecimal: minReceived.toFixed(6).replace(/\.?0+$/, ""),
      feeDecimal: fee.toFixed(6).replace(/\.?0+$/, ""),
      chainlinkReferenceRateDecimal: "1.0",
      chainlinkOracle: {
        feedAddress: "0x5f4eC3Df9cbd43714FE2740f5E3616155c5b8419",
        pairLabel: `${request.sourceTokenSymbol.toUpperCase()} / ${destToken}`,
        referenceRateDecimal: "1.0",
        updatedAtUnix: nowUnix - 35,
        heartbeatSeconds: 3600,
        roundId: "18446744073709551619",
      },
      expiresAtUnix: nowUnix + 120,
      exactQuoteSha256,
      privacyGuarantees: [
        "Funded from your RAILGUN shielded pool rather than your primary public wallet.",
        `Uses a fresh one-time deposit address (#${idx}) that is never reused and never equals your main EOA.`,
        "Routes quote, settlement, and AI top-up lookup over an isolated Tor circuit.",
      ],
      residualRisks: [
        `Exact deposit amount and timestamp remain visible on public ${chainDisplayName(destChainId as 1 | 8453 | 4217)} at the destination deposit address.`,
        "Funding immediately after a matching-size shield deposit narrows the anonymity timing window.",
        "AI provider still observes credit top-up timing and subsequent prompt cadence unless Tor + cover traffic are active.",
      ],
    };

    return {
      status: "available",
      reason: null,
      quote,
      verification: {
        approved: reasons.length === 0,
        reasons,
        verifiedQuoteSha256: reasons.length === 0 ? exactQuoteSha256 : null,
        normalizedEphemeralAddress:
          reasons.length === 0 ? freshEphemeralAddress.toLowerCase() : null,
      },
    };
  }

  fundAiExecute(request: PrivateAiFundExecuteRequestDto): PrivateAiFundExecuteResponseDto {
    if (this.consumedPhase3Hashes.has(request.exactQuoteSha256)) {
      throw new Error("This funding quote was already submitted. Request a fresh quote.");
    }
    this.consumedPhase3Hashes.add(request.exactQuoteSha256);
    return {
      quoteId: request.quoteId,
      exactQuoteSha256: request.exactQuoteSha256,
      freshEphemeralAddress: request.freshEphemeralAddress,
      txHash: `0x${"d7".repeat(32)}`,
      status: "submitted_preview",
      submittedAtUnix: Math.floor(Date.now() / 1000),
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

  async supportedChains(): Promise<SupportedChainsResponseDto> {
    if (!isTauriRuntime()) return mock.supportedChains();
    return invoke<SupportedChainsResponseDto>("shielded_wallet_supported_chains");
  },

  async privateSwapQuote(
    request: PrivateSwapQuoteRequestDto
  ): Promise<PrivateSwapQuoteResponseDto> {
    if (!isTauriRuntime()) return mock.privateSwapQuote(request);
    return invoke<PrivateSwapQuoteResponseDto>("shielded_wallet_private_swap_quote", {
      request,
    });
  },

  async privateSwapExecute(
    request: PrivateSwapExecuteRequestDto
  ): Promise<PrivateSwapExecuteResponseDto> {
    if (!isTauriRuntime()) return mock.privateSwapExecute(request);
    return invoke<PrivateSwapExecuteResponseDto>("shielded_wallet_private_swap_execute", {
      request,
    });
  },

  async fundAiQuote(
    request: PrivateAiFundQuoteRequestDto
  ): Promise<PrivateAiFundQuoteResponseDto> {
    if (!isTauriRuntime()) return mock.fundAiQuote(request);
    return invoke<PrivateAiFundQuoteResponseDto>("shielded_wallet_fund_ai_quote", {
      request,
    });
  },

  async fundAiExecute(
    request: PrivateAiFundExecuteRequestDto
  ): Promise<PrivateAiFundExecuteResponseDto> {
    if (!isTauriRuntime()) return mock.fundAiExecute(request);
    return invoke<PrivateAiFundExecuteResponseDto>("shielded_wallet_fund_ai_execute", {
      request,
    });
  },

  async hardwareDevices(accountIndex = 0): Promise<HardwareDevicesResponseDto> {
    if (!isTauriRuntime()) return mock.hardwareDevices(accountIndex);
    return invoke<HardwareDevicesResponseDto>("shielded_wallet_hardware_devices", {
      accountIndex,
    });
  },

  async hardwareDerive(request: HardwareDeriveRequestDto): Promise<HardwareDeriveResultDto> {
    if (!isTauriRuntime()) return mock.hardwareDerive(request);
    return invoke<HardwareDeriveResultDto>("shielded_wallet_hardware_derive", {
      request,
    });
  },

  async ephemeralVaults(): Promise<EphemeralVaultsResponseDto> {
    if (!isTauriRuntime()) return mock.ephemeralVaults();
    return invoke<EphemeralVaultsResponseDto>("shielded_wallet_ephemeral_vaults");
  },

  async sweepEphemeral(request: SweepEphemeralRequestDto): Promise<SweepEphemeralResponseDto> {
    if (!isTauriRuntime()) return mock.sweepEphemeral(request);
    return invoke<SweepEphemeralResponseDto>("shielded_wallet_sweep_ephemeral", {
      request,
    });
  },

  async privacyAudit(): Promise<PrivacyAuditResponseDto> {
    if (!isTauriRuntime()) return mock.privacyAudit();
    return invoke<PrivacyAuditResponseDto>("shielded_wallet_privacy_audit");
  },

  async leanPcsProveWhir(request: LeanPcsWhirRequestDto): Promise<LeanPcsWhirResponseDto> {
    if (!isTauriRuntime()) {
      return {
        status: "unavailable",
        reason: "Upstream leanPCS WHIR proving requires the native cloak-wallet desktop binary.",
        result: null,
      };
    }
    return invoke<LeanPcsWhirResponseDto>("shielded_wallet_lean_pcs_prove_whir", { request });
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
