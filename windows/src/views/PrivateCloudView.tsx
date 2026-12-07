import { useCallback, useEffect, useState } from "react";
import {
  AlertCircle,
  ArrowLeftRight,
  Check,
  CheckCircle2,
  Cloud,
  Copy,
  Download,
  FolderOpen,
  KeyRound,
  Lock,
  Play,
  Plus,
  QrCode,
  RefreshCw,
  ShieldCheck,
  Slash,
  Square,
  Upload,
  Wallet,
  XCircle,
} from "lucide-react";
import {
  VAULT_WALLET_KIND_META,
  dollarsToCents,
  firstStop,
  formatMicroUsd,
  formatRelativeTime,
  type AppStateSnapshot,
  type ChainBalanceSummaryDto,
  type FirewallRulePatch,
  type MemoryDto,
  type NearAttestationResultDto,
  type Phase3RuntimeStatusDto,
  type ProofFreshness,
  type ProviderCredentialsStatusDto,
  type StartupCheck,
  type VaultExportResultDto,
  type VaultImportResultDto,
  type VaultInspectResultDto,
  type VaultWalletDto,
  type VaultWalletKind,
  type VeniceConnectionCheckDto,
  type VeniceCreditBalanceDto,
  type VenicePays,
} from "../types/cloak";
import type { Chat } from "../lib/chatHistory";
import { cloakIpc, openVaultDialog, plural, saveVaultDialog } from "../lib/ipc";
import { deviceNoun, secretAccountLabel } from "../lib/platform";
import { BOUNDLESS_DEFAULT_MODEL, NEAR_CATALOG, NEAR_DEFAULT_MODEL } from "../lib/models";
import {
  CopySnippet,
  Disclosure,
  Modal,
  SegmentedControl,
  StatusPill,
  Switch,
} from "../components/Controls";
import { BridgeModal } from "../components/BridgeModal";
import { CloudSpendActivitySection } from "../components/CloudSpendActivitySection";
import { NearTracesModal } from "../components/NearTracesModal";
import { SurplusProviderSection } from "../components/SurplusProviderSection";
import { VeniceAccountCreditSection } from "../components/VeniceAccountCreditSection";
import { WalletTermsGateCard, WalletTermsModal } from "../components/WalletTermsGate";
import {
  ArcTransfersModal,
  PrivateKeyRevealModal,
  fundsErrorText,
  VeniceTopUpModal,
  WalletQrModal,
  ZkApiFundsSection,
} from "../components/FundsModals";

/** The Mac's `ProofFreshness` titles. */
const PROOF_FRESHNESS: Array<{ value: ProofFreshness; label: string }> = [
  { value: "everyMessage", label: "Every message" },
  { value: "tenMinutes", label: "10 minutes" },
  { value: "oneHour", label: "1 hour" },
];

/** The Mac's `lastCheck` words (`Details.swift`). */
function lastCheckText(check: StartupCheck | null): string {
  if (!check) return "Not yet";
  const time = new Date(check.at).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });
  return check.passed ? `Passed at ${time}` : `Failed at ${time}`;
}

/** A memory figure in 1024s, as the Mac writes it (`Memory.text`, `.byteCount(style: .memory)`). */
function memoryText(bytes: number): string {
  const unit = bytes < 1024 ** 2 ? 0 : bytes < 1024 ** 3 ? 1 : 2;
  const value = bytes / 1024 ** (unit + 1);
  return `${value.toLocaleString(undefined, { maximumFractionDigits: unit })} ${["KB", "MB", "GB"][unit]}`;
}

/** Each part's figure and the total, for the technical details (the Mac's `Memory.detail`). */
function memoryDetail(memory: MemoryDto): string {
  const each = memory.parts.map(
    (part) => `${part.name} ${part.bytes === null ? "cannot be read" : memoryText(part.bytes)}`
  );
  const total =
    memory.total === null ? "no total, as a part cannot be read" : `${memoryText(memory.total)} in all`;
  return `${each.join(", ")}; ${total}`;
}

interface PrivateCloudViewProps {
  state: AppStateSnapshot;
  chats: Chat[];
  phase3Status: Phase3RuntimeStatusDto | null;
  onStateUpdated: (next: AppStateSnapshot) => void;
  onPhase3StatusUpdated: (next: Phase3RuntimeStatusDto) => void;
  onCredentialsUpdated: (next: ProviderCredentialsStatusDto) => void;
  onUpdateRule: (patch: FirewallRulePatch) => Promise<void>;
  onSetVeniceAllTiers: (on: boolean) => Promise<void>;
  onSetProofFreshness: (freshness: ProofFreshness) => Promise<void>;
  onOpenGeneral: () => void;
  onOpenChat: (chatId: string) => void;
  onAnnounce: (msg: string) => void;
}

export function PrivateCloudView({
  state,
  chats,
  phase3Status,
  onStateUpdated,
  onPhase3StatusUpdated,
  onCredentialsUpdated,
  onUpdateRule,
  onSetVeniceAllTiers,
  onSetProofFreshness,
  onOpenGeneral,
  onOpenChat,
  onAnnounce,
}: PrivateCloudViewProps) {
  const [openAdvanced, setOpenAdvanced] = useState<Record<string, boolean>>({});
  const [creds, setCreds] = useState<ProviderCredentialsStatusDto | null>(null);
  const [wallets, setWallets] = useState<VaultWalletDto[]>([]);
  const [balances, setBalances] = useState<ChainBalanceSummaryDto | null>(null);
  const [refreshingBalances, setRefreshingBalances] = useState(false);
  const [showBridgeModal, setShowBridgeModal] = useState(false);
  const [showArcModal, setShowArcModal] = useState(false);
  const [showTracesModal, setShowTracesModal] = useState(false);
  const [showTermsModal, setShowTermsModal] = useState(false);
  const [qrTarget, setQrTarget] = useState<{ title: string; address: string; assetHint: string } | null>(null);
  const [revealKeyWallet, setRevealKeyWallet] = useState<VaultWalletDto | null>(null);
  const [veniceCredit, setVeniceCredit] = useState<VeniceCreditBalanceDto | null>(null);
  const [showVeniceTopUp, setShowVeniceTopUp] = useState(false);
  const [boundlessNote, setBoundlessNote] = useState<{ text: string; error: boolean } | null>(null);

  // Phase 3 Tor + Hyper-V controls
  const [torBusy, setTorBusy] = useState(false);
  const [vmBusy, setVmBusy] = useState(false);
  const [phase3Error, setPhase3Error] = useState<string | null>(null);
  const [memory, setMemory] = useState<MemoryDto | null>(null);

  // NEAR API Key & TEE Verification
  const [nearKeyDraft, setNearKeyDraft] = useState("");
  const [savingNearKey, setSavingNearKey] = useState(false);
  const [nearModel, setNearModel] = useState(NEAR_DEFAULT_MODEL);
  const [verifyingNear, setVerifyingNear] = useState(false);
  const [nearProof, setNearProof] = useState<NearAttestationResultDto | null>(null);
  const [nearError, setNearError] = useState<string | null>(null);

  // Venice API Key & Live Check
  const [veniceKeyDraft, setVeniceKeyDraft] = useState("");
  const [savingVeniceKey, setSavingVeniceKey] = useState(false);
  const [testingVenice, setTestingVenice] = useState(false);
  const [veniceCheck, setVeniceCheck] = useState<VeniceConnectionCheckDto | null>(null);
  const [veniceError, setVeniceError] = useState<string | null>(null);

  // Wallet & .cloakvault Modals
  const [copiedWalletId, setCopiedWalletId] = useState<string | null>(null);
  const [showCreateWallet, setShowCreateWallet] = useState(false);
  const [newWalletKind, setNewWalletKind] = useState<VaultWalletKind>("venice");
  const [newWalletLabel, setNewWalletLabel] = useState("");
  const [walletBusy, setWalletBusy] = useState(false);
  const [walletError, setWalletError] = useState<string | null>(null);

  // Export .cloakvault modal
  const [showExportModal, setShowExportModal] = useState(false);
  const [exportPath, setExportPath] = useState("regents-cloak-backup.cloakvault");
  const [exportPass, setExportPass] = useState("");
  const [exportPassConfirm, setExportPassConfirm] = useState("");
  const [exportBusy, setExportBusy] = useState(false);
  const [exportError, setExportError] = useState<string | null>(null);
  const [exportResult, setExportResult] = useState<VaultExportResultDto | null>(null);

  // Import .cloakvault modal
  const [showImportModal, setShowImportModal] = useState(false);
  const [importPath, setImportPath] = useState("");
  const [importPass, setImportPass] = useState("");
  const [importBusy, setImportBusy] = useState(false);
  const [importError, setImportError] = useState<string | null>(null);
  const [inspectResult, setInspectResult] = useState<VaultInspectResultDto | null>(null);
  const [importResult, setImportResult] = useState<VaultImportResultDto | null>(null);

  const fw = state.firewallSnapshot;
  const profile = state.securityProfile;
  const termsAccepted = state.walletTermsAccepted;

  /** Reads every balance again; gives back Venice's figures for a top-up that may still settle. */
  const refreshBalances = useCallback(async (): Promise<VeniceCreditBalanceDto | null> => {
    const canReadVenice = profile === "privateCloud" && (termsAccepted || Boolean(creds?.hasVeniceKey));
    if (!termsAccepted && !canReadVenice) return null;
    setRefreshingBalances(true);
    try {
      const [next, vCredit] = await Promise.all([
        termsAccepted ? cloakIpc.getWalletBalances().catch(() => null) : Promise.resolve(null),
        canReadVenice
          ? cloakIpc.getVeniceCreditBalance().catch(() => null)
          : Promise.resolve(null),
      ]);
      if (next) setBalances(next);
      if (vCredit) setVeniceCredit(vCredit);
      return vCredit;
    } catch {
      return null;
    } finally {
      setRefreshingBalances(false);
    }
  }, [termsAccepted, profile, creds?.hasVeniceKey]);

  const refreshCloudState = useCallback(async () => {
    const [status, list, bal, p3] = await Promise.all([
      cloakIpc.getProviderCredentialsStatus(),
      cloakIpc.listVaultWallets(),
      termsAccepted ? cloakIpc.getWalletBalances().catch(() => null) : Promise.resolve(null),
      cloakIpc.getPhase3RuntimeStatus().catch(() => null),
    ]);
    const vCredit =
      profile === "privateCloud" && (termsAccepted || status.hasVeniceKey)
        ? await cloakIpc.getVeniceCreditBalance().catch(() => null)
        : null;
    setCreds(status);
    onCredentialsUpdated(status);
    setWallets(list);
    if (bal) setBalances(bal);
    if (vCredit) setVeniceCredit(vCredit);
    if (p3) onPhase3StatusUpdated(p3);
  }, [onCredentialsUpdated, onPhase3StatusUpdated, termsAccepted, profile]);

  useEffect(() => {
    void refreshCloudState();
  }, [refreshCloudState, profile, termsAccepted]);

  // Memory is read again 3 seconds after each reading, as on the Mac's status screen.
  useEffect(() => {
    let live = true;
    let timer: number | undefined;
    const read = () => {
      cloakIpc
        .readMemory()
        .then(
          (next) => {
            if (live) setMemory(next);
          },
          (err) => {
            if (live) setPhase3Error(String(err));
          }
        )
        .finally(() => {
          if (live) timer = window.setTimeout(read, 3000);
        });
    };
    read();
    return () => {
      live = false;
      window.clearTimeout(timer);
    };
  }, []);

  const toggleAdv = (id: string) =>
    setOpenAdvanced((prev) => ({ ...prev, [id]: !prev[id] }));

  // Boundless: end the saved deposit with the provider, or without it.
  const handleCloseBoundless = async () => {
    setBoundlessNote({ text: "Closing…", error: false });
    try {
      await cloakIpc.closeBoundlessChannel(state.chatModels.tempo ?? BOUNDLESS_DEFAULT_MODEL);
      const text = "Deposit closed. What was unspent went back to the wallet.";
      setBoundlessNote({ text, error: false });
      onAnnounce(text);
      await refreshBalances();
    } catch (err) {
      setBoundlessNote({ text: fundsErrorText(err), error: true });
    }
  };

  const handleWithdrawBoundless = async () => {
    setBoundlessNote({ text: "Submitting…", error: false });
    try {
      const receipt = await cloakIpc.withdrawBoundlessChannel();
      const text =
        receipt.step === "requested"
          ? "Close requested. Press Withdraw again in 15 minutes to take the deposit back."
          : "Deposit returned to the wallet.";
      setBoundlessNote({ text, error: false });
      onAnnounce(text);
      await refreshBalances();
    } catch (err) {
      setBoundlessNote({ text: fundsErrorText(err), error: true });
    }
  };

  // Phase-3 Tor & Sealed VM actions
  const handleToggleTor = async () => {
    setTorBusy(true);
    setPhase3Error(null);
    try {
      const isRunning = phase3Status?.torState === "running";
      const next = isRunning
        ? await cloakIpc.stopTorDaemon()
        : await cloakIpc.startTorDaemon();
      onPhase3StatusUpdated(next);
      onAnnounce(isRunning ? "Tor stopped" : next.torSummary);
    } catch (err) {
      // A stop with a name shows in the Tor block in plain words.
      const refreshed = await cloakIpc.getPhase3RuntimeStatus();
      onPhase3StatusUpdated(refreshed);
      if (!refreshed.torStop) setPhase3Error(String(err));
    } finally {
      setTorBusy(false);
    }
  };

  const handleToggleVm = async () => {
    setVmBusy(true);
    setPhase3Error(null);
    try {
      const isRunning = phase3Status?.vmState === "running";
      const next = isRunning
        ? await cloakIpc.stopZkapiVm()
        : await cloakIpc.startZkapiVm();
      onPhase3StatusUpdated(next);
      onAnnounce(isRunning ? "Sealed VM stopped" : next.vmSummary);
    } catch (err) {
      // A stop with a name shows in the Sealed VM block in plain words.
      const refreshed = await cloakIpc.getPhase3RuntimeStatus();
      onPhase3StatusUpdated(refreshed);
      if (!refreshed.vmStop) setPhase3Error(String(err));
    } finally {
      setVmBusy(false);
    }
  };

  // NEAR actions
  const handleSaveNearKey = async (e: React.FormEvent) => {
    e.preventDefault();
    const trimmed = nearKeyDraft.trim();
    if (!trimmed) return;
    setSavingNearKey(true);
    setNearError(null);
    try {
      const updated = await cloakIpc.setNearApiKey(trimmed);
      setCreds(updated);
      onCredentialsUpdated(updated);
      setNearKeyDraft("");
      onAnnounce("Saved NEAR AI key");
    } catch (err) {
      setNearError(String(err));
    } finally {
      setSavingNearKey(false);
    }
  };

  const handleClearNearKey = async () => {
    setSavingNearKey(true);
    setNearError(null);
    try {
      const updated = await cloakIpc.setNearApiKey(null);
      setCreds(updated);
      onCredentialsUpdated(updated);
      setNearProof(null);
      onAnnounce("Cleared NEAR AI key");
    } catch (err) {
      setNearError(String(err));
    } finally {
      setSavingNearKey(false);
    }
  };

  const handleVerifyNearTee = async () => {
    setVerifyingNear(true);
    setNearError(null);
    try {
      const proof = await cloakIpc.verifyNearTee(nearModel);
      setNearProof(proof);
      onAnnounce(proof.summary);
    } catch (err) {
      setNearError(String(err));
    } finally {
      setVerifyingNear(false);
    }
  };

  // Venice actions
  const handleSetVenicePays = async (pays: VenicePays) => {
    try {
      onStateUpdated(await cloakIpc.setVenicePays(pays));
      onAnnounce(pays === "wallet" ? "New Venice chats pay from the wallet" : "New Venice chats use your key");
    } catch (err) {
      onAnnounce(String(err));
    }
  };

  const handleSaveVeniceKey = async (e: React.FormEvent) => {
    e.preventDefault();
    const trimmed = veniceKeyDraft.trim();
    if (!trimmed) return;
    setSavingVeniceKey(true);
    setVeniceError(null);
    try {
      const updated = await cloakIpc.setVeniceApiKey(trimmed);
      setCreds(updated);
      onCredentialsUpdated(updated);
      setVeniceKeyDraft("");
      onAnnounce("Saved Venice API key");
    } catch (err) {
      setVeniceError(String(err));
    } finally {
      setSavingVeniceKey(false);
    }
  };

  const handleClearVeniceKey = async () => {
    setSavingVeniceKey(true);
    setVeniceError(null);
    try {
      const updated = await cloakIpc.setVeniceApiKey(null);
      setCreds(updated);
      onCredentialsUpdated(updated);
      setVeniceCheck(null);
      onAnnounce("Cleared Venice API key");
    } catch (err) {
      setVeniceError(String(err));
    } finally {
      setSavingVeniceKey(false);
    }
  };

  const handleTestVenice = async () => {
    setTestingVenice(true);
    setVeniceError(null);
    try {
      const res = await cloakIpc.testVeniceConnection();
      setVeniceCheck(res);
      onAnnounce(res.summary);
    } catch (err) {
      setVeniceError(String(err));
    } finally {
      setTestingVenice(false);
    }
  };

  // Wallet actions
  const handleCopyAddress = async (wallet: VaultWalletDto) => {
    try {
      await navigator.clipboard.writeText(wallet.address);
      setCopiedWalletId(wallet.id);
      onAnnounce(`Copied ${wallet.label} address`);
      window.setTimeout(() => setCopiedWalletId(null), 1500);
    } catch {
      onAnnounce("Select address to copy manually");
    }
  };

  const handleCreateWallet = async (e: React.FormEvent) => {
    e.preventDefault();
    setWalletError(null);
    const trimmed = newWalletLabel.trim();
    if (!trimmed) {
      setWalletError("Enter a label for this wallet.");
      return;
    }
    setWalletBusy(true);
    try {
      const created = await cloakIpc.createLocalWallet(newWalletKind, trimmed);
      await refreshCloudState();
      setNewWalletLabel("");
      setShowCreateWallet(false);
      onAnnounce(`Created ${created.label} (${VAULT_WALLET_KIND_META[created.kind].label})`);
    } catch (err) {
      setWalletError(String(err));
    } finally {
      setWalletBusy(false);
    }
  };

  // Export .cloakvault actions
  const handleBrowseExportPath = async () => {
    const chosen = await saveVaultDialog();
    if (chosen) setExportPath(chosen);
  };

  const handleExportVault = async (e: React.FormEvent) => {
    e.preventDefault();
    setExportError(null);
    if (exportPass.length < 12) {
      setExportError("Passphrase must be at least 12 characters.");
      return;
    }
    if (exportPass !== exportPassConfirm) {
      setExportError("Passphrases do not match.");
      return;
    }
    if (!exportPath.trim()) {
      setExportError("Choose where to save the backup.");
      return;
    }
    setExportBusy(true);
    try {
      const res = await cloakIpc.exportCloakvault(exportPass, exportPath.trim());
      setExportResult(res);
      setExportPass("");
      setExportPassConfirm("");
      onAnnounce(res.summary);
    } catch (err) {
      setExportError(String(err));
    } finally {
      setExportBusy(false);
    }
  };

  // Import .cloakvault actions
  const handleBrowseImportPath = async () => {
    const chosen = await openVaultDialog();
    if (chosen) {
      setImportPath(chosen);
      setInspectResult(null);
      setImportResult(null);
    }
  };

  const handleInspectVault = async (e: React.FormEvent) => {
    e.preventDefault();
    setImportError(null);
    setImportResult(null);
    if (!importPath.trim()) {
      setImportError("Choose a backup file.");
      return;
    }
    if (!importPass) {
      setImportError("Enter the backup passphrase.");
      return;
    }
    setImportBusy(true);
    try {
      const inspected = await cloakIpc.inspectCloakvault(importPath.trim(), importPass);
      setInspectResult(inspected);
    } catch (err) {
      setInspectResult(null);
      setImportError(String(err));
    } finally {
      setImportBusy(false);
    }
  };

  const handleConfirmImport = async () => {
    setImportBusy(true);
    setImportError(null);
    try {
      const res = await cloakIpc.importCloakvault(importPath.trim(), importPass);
      setImportResult(res);
      setWallets(res.wallets);
      setImportPass("");
      await refreshBalances();
      onAnnounce(
        `Imported ${plural(res.importedCount, "wallet", "wallets")} (${plural(res.skippedDuplicates, "duplicate", "duplicates")} skipped)`
      );
    } catch (err) {
      setImportError(String(err));
    } finally {
      setImportBusy(false);
    }
  };

  // Headline formatting matching macOS v0.6.4 UnifiedBalanceCard 1:1
  const totalHeadline = balances
    ? balances.isEthOnly
      ? `Total: ${balances.totalEthText ?? "0.0000 ETH"}`
      : `Total: ${balances.totalFormattedUsd}`
    : "Total: $0.00";

  const secondaryEthText =
    balances && !balances.isEthOnly && balances.totalEthText
      ? balances.totalEthText
      : null;

  const cloudStop = phase3Status ? firstStop(phase3Status) : null;
  const torStop = phase3Status?.torStop ?? null;
  const vmStop = phase3Status?.vmStop ?? null;
  const torWords = torStop
    ? `${torStop.title} ${torStop.remedy}`
    : (phase3Status?.torSummary ?? "Checking Tor status…");
  const vmWords = vmStop
    ? `${vmStop.title} ${vmStop.remedy}`
    : (phase3Status?.vmSummary ?? "Checking this PC…");

  const preflight = phase3Status?.hypervPreflight ?? null;
  const preflightChecklist = preflight?.checks ?? [];

  return (
    <div className="mx-auto max-w-[860px] space-y-5 pb-8">
      <header className="flex flex-wrap items-center justify-between gap-2">
        <h1 className="text-[22px] font-semibold tracking-tight">Cloud &amp; Funds</h1>
        {termsAccepted && (
          <button
            type="button"
            onClick={() => setShowTermsModal(true)}
            className="cloak-btn-secondary text-[12px]"
          >
            Terms &amp; Privacy
          </button>
        )}
      </header>

      {profile === "localOnly" && (
        <section
          role="status"
          className="cloak-card p-4 flex flex-wrap items-center justify-between gap-3"
          style={{
            background: "var(--status-amber-bg)",
            border: "1px solid var(--status-amber-border)",
          }}
        >
          <div className="flex items-start gap-2.5 min-w-0">
            <Slash
              aria-hidden="true"
              className="mt-0.5 h-4 w-4 shrink-0"
              style={{ color: "var(--status-amber)" }}
            />
            <div>
              <p className="text-[13px] font-semibold">
                Private Cloud is disabled with the &lsquo;Local PC only&rsquo; security profile
              </p>
              <p className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
                All cloud inference providers (Boundless, NEAR AI, Venice, and zkAPI) and cloud wallets are disabled.
              </p>
            </div>
          </div>
          <button
            type="button"
            onClick={onOpenGeneral}
            className="cloak-btn-primary shrink-0"
          >
            Open General…
          </button>
        </section>
      )}

      {/* ================================================================
          0. Wallet Terms Gate & macOS v0.6.4 Per-Chain Wallet Balances Card
         ================================================================ */}
      {profile !== "localOnly" && !termsAccepted && (
        <WalletTermsGateCard
          onAccepted={(next) => {
            onStateUpdated(next);
          }}
          onAnnounce={onAnnounce}
        />
      )}

      {profile !== "localOnly" && termsAccepted && (
        <section aria-label="Wallet balances by chain" className="cloak-card p-5 space-y-3">
          <div className="flex flex-wrap items-baseline justify-between gap-3">
            <div className="flex flex-wrap items-baseline gap-2">
              <span className="text-[22px] font-semibold tracking-tight tabular-nums">
                {totalHeadline}
              </span>
              {secondaryEthText && (
                <span
                  className="text-[13.5px] font-medium tabular-nums"
                  style={{ color: "var(--text-secondary)" }}
                >
                  + {secondaryEthText}
                </span>
              )}
            </div>

            <div className="flex flex-wrap items-center gap-2">
              {profile === "privateCloud" && (
                <>
                  <button
                    type="button"
                    onClick={() => setShowBridgeModal(true)}
                    className="cloak-btn-primary inline-flex items-center gap-1.5"
                  >
                    <ArrowLeftRight aria-hidden="true" className="h-3.5 w-3.5" />
                    Bridge…
                  </button>
                  <button
                    type="button"
                    onClick={() => setShowArcModal(true)}
                    className="cloak-btn-secondary"
                  >
                    Arc &amp; Gateway…
                  </button>
                </>
              )}
              <button
                type="button"
                disabled={refreshingBalances}
                onClick={() => void refreshBalances()}
                aria-label="Refresh wallet balances"
                title="Refresh balances"
                className="cloak-btn-secondary inline-flex h-[31px] w-[31px] items-center justify-center p-0"
              >
                <RefreshCw
                  aria-hidden="true"
                  className={`h-3.5 w-3.5 ${refreshingBalances ? "animate-spin" : ""}`}
                />
              </button>
            </div>
          </div>

          {balances && balances.chains.length > 0 && (
            <div
              className="divide-y"
              style={{
                borderTop: "1px solid var(--border-hairline)",
                borderColor: "var(--border-hairline)",
              }}
            >
              {balances.chains.map((chain, idx) => (
                <div
                  key={chain.id}
                  className="flex items-center justify-between gap-3 py-2.5"
                  style={
                    idx > 0
                      ? { borderTop: "1px solid var(--border-hairline)" }
                      : undefined
                  }
                >
                  <div className="min-w-0">
                    <div className="flex flex-wrap items-baseline gap-2">
                      <span className="text-[13.5px] font-medium">{chain.name}</span>
                      <span className="text-[12px]" style={{ color: "var(--text-muted)" }}>
                        {chain.assetLabel}
                      </span>
                    </div>
                    {chain.detailText && (
                      <p
                        className="mt-0.5 text-[11.5px] tabular-nums"
                        style={{ color: "var(--text-secondary)" }}
                      >
                        {chain.detailText}
                      </p>
                    )}
                  </div>
                  <span
                    className={`shrink-0 text-[13.5px] tabular-nums ${
                      chain.hasBalance ? "font-semibold" : "font-normal"
                    }`}
                    style={{
                      color: chain.hasBalance
                        ? "var(--text-primary)"
                        : "var(--text-muted)",
                    }}
                  >
                    {chain.amountText}
                  </span>
                </div>
              ))}
            </div>
          )}

          <p
            className="flex min-h-[18px] items-center gap-1.5 text-[12px]"
            style={{ color: "var(--status-amber)" }}
          >
            {balances?.isLowBalance ? (
              <>
                <AlertCircle aria-hidden="true" className="h-3.5 w-3.5 shrink-0" />
                <span>Running low. Add $5 to $20 to the wallet your chats use.</span>
              </>
            ) : balances?.exceedsBetaGuidance ? (
              <>
                <ShieldCheck aria-hidden="true" className="h-3.5 w-3.5 shrink-0" />
                <span>Beta: keep wallet balances small ($5 to $20) and keep an encrypted wallet backup.</span>
              </>
            ) : null}
          </p>
        </section>
      )}

      {/* ================================================================
          1. NEAR AI
         ================================================================ */}
      <ProviderCard
        title="NEAR AI"
        rail="NEAR AI Cloud API key · hardware TEE"
        summary="Cloak verifies the model key before encrypting the complete request. It accepts only an authenticated reply."
        status={
          <div className="flex flex-wrap items-center gap-1.5">
            {creds?.hasNearKey ? (
              <StatusPill tone="green" icon={<KeyRound aria-hidden="true" className="h-3 w-3" />}>
                Key saved
              </StatusPill>
            ) : (
              <StatusPill tone="neutral">No key saved</StatusPill>
            )}
            <StatusPill
              tone={creds?.nearSidecarAvailable ? "green" : "amber"}
              icon={<ShieldCheck aria-hidden="true" className="h-3 w-3" />}
            >
              {creds?.nearSidecarAvailable ? "Helper ready" : "Helper missing"}
            </StatusPill>
          </div>
        }
        advancedOpen={Boolean(openAdvanced.near)}
        onToggleAdvanced={() => toggleAdv("near")}
        advancedContent={
          <div className="space-y-3">
            {creds?.nearSidecarPath && (
              <p className="font-mono-cloak text-[11.5px] truncate" style={{ color: "var(--text-muted)" }}>
                Helper: {creds.nearSidecarPath}
              </p>
            )}
            <div className="flex items-center justify-between gap-3">
              <div>
                <p className="text-[12.5px] font-medium">Tor for NEAR AI</p>
                <p className="text-[11.5px]" style={{ color: "var(--text-secondary)" }}>
                  Hides your IP from NEAR and Intel attestation servers ({creds?.torSocksAvailable ? "Tor ready" : "needs Tor"}).
                </p>
              </div>
              <Switch
                label="Tor for NEAR AI"
                disabled={profile !== "privateCloud"}
                checked={fw.nearTor}
                onChange={(nearTor) => void onUpdateRule({ nearTor })}
              />
            </div>
            <div className="flex items-center justify-between gap-3">
              <div>
                <p className="text-[12.5px] font-medium">Require NEAR response signature</p>
                <p className="text-[11.5px]" style={{ color: "var(--text-secondary)" }}>
                  Blocks NEAR replies that arrive unsigned. Replies with a bad signature are always blocked.
                </p>
              </div>
              <Switch
                label="Require NEAR response signature"
                disabled={profile !== "privateCloud"}
                checked={fw.nearRequireSignature}
                onChange={(nearRequireSignature) =>
                  void onUpdateRule({ nearRequireSignature })
                }
              />
            </div>
            <div className="flex items-center justify-between gap-3">
              <div>
                <label htmlFor="near-proof-freshness" className="text-[12.5px] font-medium block">
                  Hardware check
                </label>
                <p className="text-[11.5px]" style={{ color: "var(--text-secondary)" }}>
                  How long a passed check counts before NEAR is checked again.
                </p>
              </div>
              <select
                id="near-proof-freshness"
                value={state.proofFreshness}
                disabled={profile !== "privateCloud"}
                onChange={(e) => void onSetProofFreshness(e.target.value as ProofFreshness)}
                className="cloak-input min-w-[150px]"
              >
                {PROOF_FRESHNESS.map(({ value, label }) => (
                  <option key={value} value={value}>
                    {label}
                  </option>
                ))}
              </select>
            </div>
          </div>
        }
      >
        {/* NEAR API Key Form */}
        <form onSubmit={(e) => void handleSaveNearKey(e)} className="space-y-2">
          <label htmlFor="near-api-key-input" className="text-[12.5px] font-medium block">
            NEAR AI API key
          </label>
          <div className="flex flex-wrap gap-2">
            <input
              id="near-api-key-input"
              type="password"
              autoComplete="off"
              value={nearKeyDraft}
              onChange={(e) => setNearKeyDraft(e.target.value)}
              placeholder={
                creds?.hasNearKey
                  ? "Saved encrypted. Paste a new key to replace it"
                  : "Paste key. Saved encrypted and never shown again"
              }
              className="cloak-input flex-1 min-w-[220px]"
            />
            <button
              type="submit"
              disabled={savingNearKey || !nearKeyDraft.trim()}
              className="cloak-btn-primary"
            >
              {savingNearKey ? "Saving…" : "Save key"}
            </button>
            {creds?.hasNearKey && (
              <button
                type="button"
                disabled={savingNearKey}
                onClick={() => void handleClearNearKey()}
                className="cloak-btn-secondary"
              >
                Clear key
              </button>
            )}
          </div>
        </form>

        {/* Verify NEAR */}
        <div
          className="flex flex-wrap items-center justify-between gap-2 pt-2"
          style={{ borderTop: "1px solid var(--border-hairline)" }}
        >
          <div className="flex flex-wrap items-center gap-2">
            <label htmlFor="near-attest-model" className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
              Model
            </label>
            <select
              id="near-attest-model"
              value={nearModel}
              onChange={(e) => setNearModel(e.target.value)}
              className="cloak-input py-1 text-[12px]"
            >
              {NEAR_CATALOG.map((m) => (
                <option key={m.id} value={m.id}>
                  {m.name}
                </option>
              ))}
            </select>
          </div>
          <div className="flex items-center gap-2">
            <button
              type="button"
              onClick={() => setShowTracesModal(true)}
              className="cloak-btn-secondary"
            >
              Traces &amp; Usage…
            </button>
            <button
              type="button"
              disabled={verifyingNear || profile !== "privateCloud"}
              onClick={() => void handleVerifyNearTee()}
              className="cloak-btn-secondary inline-flex items-center gap-1.5"
            >
              <RefreshCw
                aria-hidden="true"
                className={`h-3.5 w-3.5 ${verifyingNear ? "animate-spin" : ""}`}
              />
              {verifyingNear ? "Verifying…" : "Verify Now"}
            </button>
          </div>
        </div>

        {nearError && (
          <p role="alert" className="text-[12px]" style={{ color: "var(--status-red)" }}>
            {nearError}
          </p>
        )}

        {nearProof && (
          <div
            className="rounded-[8px] p-3.5 space-y-2.5 text-[12px]"
            style={{
              background: nearProof.ok ? "var(--status-green-bg)" : "var(--status-amber-bg)",
              border: `1px solid ${nearProof.ok ? "var(--status-green-border)" : "var(--status-amber-border)"}`,
            }}
          >
            <div className="flex flex-wrap items-center justify-between gap-2">
              <span className="font-semibold">{nearProof.summary}</span>
              {nearProof.hybridPqc && (
                <StatusPill
                  tone="green"
                  icon={<ShieldCheck aria-hidden="true" className="h-3 w-3" />}
                >
                  {nearProof.tlsKeyExchange ?? "X25519MLKEM768"} · Quantum-resistant
                </StatusPill>
              )}
            </div>
            <dl className="grid gap-2 sm:grid-cols-4 tabular-nums">
              <ProofStat label="Verified servers" value={String(nearProof.modelServers)} />
              <ProofStat label="Verified GPUs" value={String(nearProof.gpus)} />
              <ProofStat
                label="Model key"
                value={nearProof.modelKeyFingerprint ?? "Unavailable"}
                mono
              />
              <ProofStat
                label="Connection"
                value={
                  [nearProof.tlsProtocol, nearProof.tlsKeyExchange]
                    .filter(Boolean)
                    .join(" · ") || "Verified"
                }
                mono
              />
            </dl>
          </div>
        )}
      </ProviderCard>

      {/* ================================================================
          2. Venice
         ================================================================ */}
      <ProviderCard
        title="Venice"
        rail={state.venicePays === "key" ? "Venice account (DIEM / USD credits) · zero-retention" : "Base USDC (x402 prepaid) · zero-retention"}
        summary="Venice says it does not keep your prompts."
        status={
          <div className="flex flex-wrap items-center gap-1.5">
            {creds?.hasVeniceKey ? (
              <StatusPill tone="green" icon={<KeyRound aria-hidden="true" className="h-3 w-3" />}>
                Key saved
              </StatusPill>
            ) : (
              <StatusPill tone="neutral">No key saved</StatusPill>
            )}
            {profile === "privateCloud" ? (
              <StatusPill tone="green" icon={<Cloud aria-hidden="true" className="h-3 w-3" />}>
                {fw.tokenTor ? "Tor on" : "Tor off"}
              </StatusPill>
            ) : (
              <StatusPill tone="neutral" icon={<Slash aria-hidden="true" className="h-3 w-3" />}>
                Not allowed
              </StatusPill>
            )}
          </div>
        }
        advancedOpen={Boolean(openAdvanced.venice)}
        onToggleAdvanced={() => toggleAdv("venice")}
        advancedContent={
          <div className="space-y-3">
            <div className="flex items-center justify-between gap-3">
              <div>
                <p className="text-[12.5px] font-medium">Tor for Boundless &amp; Venice</p>
                <p className="text-[11.5px]" style={{ color: "var(--text-secondary)" }}>
                  Hides your IP from Boundless and Venice (off uses faster direct HTTPS).
                </p>
              </div>
              <Switch
                label="Tor for Boundless & Venice"
                disabled={profile !== "privateCloud"}
                checked={fw.tokenTor}
                onChange={(tokenTor) => void onUpdateRule({ tokenTor })}
              />
            </div>
            <div className="flex items-center justify-between gap-3">
              <div>
                <p className="text-[12.5px] font-medium">All tiers</p>
                <p className="text-[11.5px]" style={{ color: "var(--text-secondary)" }}>
                  Adds Anonymous models. The company that runs each one can read your messages and may keep them.
                </p>
              </div>
              <Switch
                label="All tiers"
                disabled={profile !== "privateCloud"}
                checked={state.veniceAllTiers}
                onChange={(on) => void onSetVeniceAllTiers(on)}
              />
            </div>
          </div>
        }
      >
        {/* How new Venice chats are paid; each chat keeps the choice it began with (`WalletView.swift:733`). */}
        <div className="flex flex-wrap items-center justify-between gap-3">
          <p className="text-[12.5px] font-medium">Pay with</p>
          <div className="w-[320px] max-w-full">
            <SegmentedControl<VenicePays>
              ariaLabel="Pay with"
              value={state.venicePays}
              onChange={(pays) => void handleSetVenicePays(pays)}
              options={[
                { value: "wallet", label: "Base USDC (x402)" },
                { value: "key", label: "Venice Account (DIEM)" },
              ]}
            />
          </div>
        </div>

        <form onSubmit={(e) => void handleSaveVeniceKey(e)} className="space-y-2">
          <label htmlFor="venice-api-key-input" className="text-[12.5px] font-medium block">
            Venice API key
          </label>
          <div className="flex flex-wrap gap-2">
            <input
              id="venice-api-key-input"
              type="password"
              autoComplete="off"
              value={veniceKeyDraft}
              onChange={(e) => setVeniceKeyDraft(e.target.value)}
              placeholder={
                creds?.hasVeniceKey
                  ? "Saved encrypted. Paste a new key to replace it"
                  : "Paste key. Saved encrypted and never shown again"
              }
              className="cloak-input flex-1 min-w-[220px]"
            />
            <button
              type="submit"
              disabled={savingVeniceKey || !veniceKeyDraft.trim()}
              className="cloak-btn-primary"
            >
              {savingVeniceKey ? "Saving…" : "Save key"}
            </button>
            {creds?.hasVeniceKey && (
              <button
                type="button"
                disabled={savingVeniceKey}
                onClick={() => void handleClearVeniceKey()}
                className="cloak-btn-secondary"
              >
                Clear key
              </button>
            )}
            <button
              type="button"
              disabled={testingVenice || profile !== "privateCloud"}
              onClick={() => void handleTestVenice()}
              className="cloak-btn-secondary inline-flex items-center gap-1.5"
            >
              <RefreshCw
                aria-hidden="true"
                className={`h-3.5 w-3.5 ${testingVenice ? "animate-spin" : ""}`}
              />
              {testingVenice ? "Testing…" : "Test Key"}
            </button>
          </div>
        </form>

        <VeniceAccountCreditSection
          hasVeniceKey={Boolean(creds?.hasVeniceKey)}
          canReachCloud={profile === "privateCloud"}
          credit={veniceCredit}
          refreshing={refreshingBalances}
          onRefresh={() => void refreshBalances()}
        />

        {termsAccepted && profile === "privateCloud" && (
          <div
            className="flex flex-wrap items-center justify-between gap-2 pt-2 text-[12px]"
            style={{ borderTop: "1px solid var(--border-hairline)" }}
          >
            <div className="flex flex-wrap items-center gap-2 tabular-nums">
              <span style={{ color: "var(--text-secondary)" }}>Venice x402 wallet credit (Base USDC):</span>
              <span className="font-semibold">
                {veniceCredit?.walletCreditUsd != null
                  ? dollarsToCents(veniceCredit.walletCreditUsd)
                  : (veniceCredit?.walletCreditStop ?? "Not read")}
              </span>
              {veniceCredit?.walletBaseUsdcMicro !== null && veniceCredit?.walletBaseUsdcMicro !== undefined && (
                <span style={{ color: "var(--text-muted)" }}>
                  · Base USDC: {formatMicroUsd(veniceCredit.walletBaseUsdcMicro)}
                </span>
              )}
            </div>
            <button
              type="button"
              onClick={() => setShowVeniceTopUp(true)}
              className="cloak-btn-secondary"
            >
              Top Up…
            </button>
          </div>
        )}

        {veniceError && (
          <p role="alert" className="text-[12px]" style={{ color: "var(--status-red)" }}>
            {veniceError}
          </p>
        )}

        {veniceCheck && (
          <div
            className="rounded-[8px] p-3 space-y-2 text-[12px]"
            style={{
              background: veniceCheck.ok ? "var(--status-green-bg)" : "var(--status-amber-bg)",
              border: `1px solid ${veniceCheck.ok ? "var(--status-green-border)" : "var(--status-amber-border)"}`,
            }}
          >
            <div className="flex flex-wrap items-center justify-between gap-2">
              <span className="font-semibold">{veniceCheck.summary}</span>
              <div className="flex items-center gap-2 tabular-nums">
                <StatusPill tone={veniceCheck.viaTor ? "green" : "neutral"}>
                  {veniceCheck.viaTor ? "Tor on" : "Tor off"}
                </StatusPill>
                {veniceCheck.ok && (
                  <span style={{ color: "var(--text-secondary)" }}>
                    {veniceCheck.modelCount} models · {veniceCheck.latencyMs}ms
                  </span>
                )}
              </div>
            </div>
            {veniceCheck.sampleModels.length > 0 && (
              <div className="flex flex-wrap gap-1.5">
                {veniceCheck.sampleModels.map((m) => (
                  <code
                    key={m}
                    className="font-mono-cloak rounded px-2 py-0.5 text-[11px]"
                    style={{
                      background: "var(--bg-card)",
                      border: "1px solid var(--border-hairline)",
                    }}
                  >
                    {m}
                  </code>
                ))}
              </div>
            )}
          </div>
        )}
      </ProviderCard>

      {/* ================================================================
          2b. Surplus Intelligence (@AskSurplus)
         ================================================================ */}
      <SurplusProviderSection
        state={state}
        creds={creds}
        surplusWallet={wallets.find((w) => w.kind === "surplus") ?? null}
        canReachCloud={profile === "privateCloud"}
        onStateUpdated={onStateUpdated}
        onCredentialsUpdated={(updated) => {
          setCreds(updated);
          onCredentialsUpdated(updated);
        }}
        onCreateSurplusWallet={() => {
          setWalletError(null);
          setNewWalletKind("surplus");
          setNewWalletLabel("Surplus Base Wallet");
          setShowCreateWallet(true);
        }}
        onShowWalletQr={(wallet) =>
          setQrTarget({
            title: wallet.label,
            address: wallet.address,
            assetHint: VAULT_WALLET_KIND_META[wallet.kind].asset,
          })
        }
        onRevealWalletKey={(wallet) => setRevealKeyWallet(wallet)}
        onAnnounce={onAnnounce}
      />

      {/* ================================================================
          3. zkAPI
         ================================================================ */}
      <ProviderCard
        title="zkAPI"
        rail="Ethereum Mainnet ETH · unlinkable ZK proofs"
        summary="Runs in a sealed virtual machine on this PC with no network card of its own. All its traffic goes over Tor, and its payment disk is encrypted."
        status={
          phase3Status?.zkapiReady ? (
            <StatusPill tone="green" icon={<ShieldCheck aria-hidden="true" className="h-3 w-3" />}>
              zkAPI Ready
            </StatusPill>
          ) : (
            <StatusPill tone="amber" icon={<Lock aria-hidden="true" className="h-3 w-3" />}>
              {phase3Status?.vmState === "running"
                ? "VM running · zkAPI unavailable"
                : "VM stopped"}
            </StatusPill>
          )
        }
        advancedOpen={Boolean(openAdvanced.zkapi)}
        onToggleAdvanced={() => toggleAdv("zkapi")}
        advancedContent={
          <div className="space-y-3">
            {phase3Status?.torBinaryPath && (
              <p className="font-mono-cloak text-[11.5px] truncate" style={{ color: "var(--text-muted)" }}>
                Tor: {phase3Status.torBinaryPath}
              </p>
            )}
            <div className="flex items-center justify-between gap-3">
              <div>
                <p className="text-[12.5px] font-medium">Cover traffic</p>
                <p className="text-[11.5px]" style={{ color: "var(--text-secondary)" }}>
                  Fetches random public pages over Tor to blur prompt timing. Always on for zkAPI ({phase3Status?.coverTargetCount ?? 0} pages loaded).
                </p>
              </div>
              <Switch
                label="Cover traffic"
                disabled={profile !== "privateCloud"}
                checked={fw.cover}
                onChange={(cover) => void onUpdateRule({ cover })}
              />
            </div>
            {phase3Status && (
              <div className="space-y-1">
                <p className="text-[12.5px] font-medium">Technical details</p>
                <p className="font-mono-cloak text-[11.5px] break-words select-text" style={{ color: "var(--text-muted)" }}>
                  Tor: {phase3Status.torSummary}
                </p>
                <p className="font-mono-cloak text-[11.5px] break-words select-text" style={{ color: "var(--text-muted)" }}>
                  Sealed VM: {phase3Status.vmSummary}
                </p>
                {memory && (
                  <p className="font-mono-cloak text-[11.5px] break-words select-text" style={{ color: "var(--text-muted)" }}>
                    Memory: {memoryDetail(memory)}
                  </p>
                )}
              </div>
            )}
          </div>
        }
      >
        {/* Tor */}
        <div
          className="rounded-[8px] p-3.5 space-y-2.5"
          style={{
            background: "var(--bg-card-subtle)",
            border: "1px solid var(--border-hairline)",
          }}
        >
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex flex-wrap items-center gap-2">
              <span className="text-[13px] font-semibold">Tor</span>
              <StatusPill
                tone={
                  phase3Status?.torState === "running"
                    ? "green"
                    : phase3Status?.torState === "error"
                      ? "red"
                      : "neutral"
                }
              >
                {phase3Status?.torState === "running"
                  ? "Connected"
                  : phase3Status?.torState === "bootstrapping"
                    ? `Connecting ${phase3Status.torBootstrapPercent}%`
                    : "Stopped"}
              </StatusPill>
            </div>

            <button
              type="button"
              // A missing part stops every start, so the words beside say what to do (`Fix.startStops`).
              disabled={torBusy || profile === "localOnly" || (torStop !== null && !torStop.startAgain)}
              onClick={() => void handleToggleTor()}
              className={
                phase3Status?.torState === "running"
                  ? "cloak-btn-secondary inline-flex items-center gap-1.5"
                  : "cloak-btn-primary inline-flex items-center gap-1.5"
              }
            >
              {phase3Status?.torState === "running" ? (
                <>
                  <Square aria-hidden="true" className="h-3 w-3" />
                  {torBusy ? "Stopping…" : "Stop Tor"}
                </>
              ) : (
                <>
                  <Play aria-hidden="true" className="h-3 w-3" />
                  {torBusy ? "Starting…" : torStop?.startAgain ? "Start Again" : "Start Tor"}
                </>
              )}
            </button>
          </div>

          {/* Connection Progress Bar */}
          <div className="space-y-1">
            <div
              className="h-[5px] w-full overflow-hidden rounded-full"
              style={{ background: "var(--bg-hover)" }}
              role="progressbar"
              aria-label="Tor connection progress"
              aria-valuemin={0}
              aria-valuemax={100}
              aria-valuenow={phase3Status?.torBootstrapPercent ?? 0}
            >
              <div
                className="h-full w-full origin-left rounded-full transition-transform duration-200 ease-[var(--ease-out)]"
                style={{
                  transform: `scaleX(${Math.min(1, Math.max(0, (phase3Status?.torBootstrapPercent ?? 0) / 100))})`,
                  background: "var(--status-green)",
                }}
              />
            </div>
            <div className="flex items-start justify-between gap-3 text-[11.5px]">
              <p
                className="h-12 min-w-0 leading-4 line-clamp-3"
                style={{ color: "var(--text-secondary)" }}
                title={torWords}
              >
                {torStop ? (
                  <>
                    <span className="font-medium" style={{ color: "var(--text-primary)" }}>
                      {torStop.title}
                    </span>{" "}
                    {torStop.remedy}
                  </>
                ) : (
                  torWords
                )}
              </p>
              <span className="inline-flex shrink-0 items-center gap-1 leading-4 font-medium" style={{ color: "var(--status-green)" }}>
                <Lock aria-hidden="true" className="h-3 w-3" />
                Cover traffic always on ({phase3Status?.coverTargetCount ?? 0} pages)
              </span>
            </div>
          </div>
        </div>

        {/* Sealed VM */}
        <div
          className="rounded-[8px] p-3.5 space-y-3"
          style={{
            background: "var(--bg-card-subtle)",
            border: "1px solid var(--border-hairline)",
          }}
        >
          <div className="flex items-start justify-between gap-3">
            <div className="min-w-0 flex-1 space-y-1">
              <p className="text-[13px] font-semibold">
                Sealed VM
              </p>
              <p
                className="h-12 text-[11.5px] leading-4 line-clamp-3"
                style={{ color: "var(--text-secondary)" }}
                title={vmWords}
              >
                {vmStop ? (
                  <>
                    <span className="font-medium" style={{ color: "var(--text-primary)" }}>
                      {vmStop.title}
                    </span>{" "}
                    {vmStop.remedy}
                  </>
                ) : (
                  vmWords
                )}
              </p>
              <p className="flex items-center gap-2 text-[11.5px] leading-4">
                <span style={{ color: "var(--text-secondary)" }}>Memory</span>
                <span className="font-medium">
                  {memory ? (memory.total === null ? "Can't be measured" : memoryText(memory.total)) : "Measuring…"}
                </span>
              </p>
              <p className="flex items-center gap-2 text-[11.5px] leading-4">
                <span style={{ color: "var(--text-secondary)" }}>Last check</span>
                <span className="font-medium">{lastCheckText(phase3Status?.vmLastCheck ?? null)}</span>
              </p>
            </div>

            <button
              type="button"
              disabled={
                vmBusy ||
                profile === "localOnly" ||
                (phase3Status?.vmState !== "running" && !preflight?.ready)
              }
              onClick={() => void handleToggleVm()}
              className={
                phase3Status?.vmState === "running"
                  ? "cloak-btn-secondary inline-flex shrink-0 items-center gap-1.5"
                  : "cloak-btn-primary inline-flex shrink-0 items-center gap-1.5"
              }
            >
              {phase3Status?.vmState === "running" ? (
                <>
                  <Square aria-hidden="true" className="h-3 w-3" />
                  {vmBusy ? "Stopping…" : "Stop VM"}
                </>
              ) : (
                <>
                  <Play aria-hidden="true" className="h-3 w-3" />
                  {vmBusy ? "Starting…" : vmStop?.startAgain ? "Start Again" : "Start Sealed VM"}
                </>
              )}
            </button>
          </div>

          {preflightChecklist.length > 0 && (
            <ul className="grid gap-1.5 sm:grid-cols-2">
              {preflightChecklist.map((item) => (
                <li
                  key={item.id}
                  className="flex items-start gap-2 rounded-[6px] px-2.5 py-2 text-[11.5px]"
                  style={{
                    background: "var(--bg-card)",
                    border: "1px solid var(--border-hairline)",
                  }}
                >
                  {item.ok ? (
                    <CheckCircle2
                      aria-hidden="true"
                      className="mt-0.5 h-3.5 w-3.5 shrink-0"
                      style={{ color: "var(--status-green)" }}
                    />
                  ) : (
                    <XCircle
                      aria-hidden="true"
                      className="mt-0.5 h-3.5 w-3.5 shrink-0"
                      style={{ color: "var(--status-amber)" }}
                    />
                  )}
                  <div className="min-w-0">
                    <p className="font-medium leading-tight">{item.label}</p>
                    <p className="truncate text-[11px]" style={{ color: "var(--text-muted)" }}>
                      {item.detail}
                    </p>
                  </div>
                </li>
              ))}
            </ul>
          )}

          {preflight && !preflight.ready && state.platform === "linux" ? (
            <div className="space-y-1.5">
              <p className="text-[11.5px] font-medium" style={{ color: "var(--status-amber)" }}>
                Linux KVM sealed microVM requires unprivileged <code className="font-mono-cloak">/dev/kvm</code> access. Grant your user KVM access with:
              </p>
              <CopySnippet
                value='sudo usermod -aG kvm "$USER"'
                label="Linux KVM group command"
                onCopied={onAnnounce}
              />
            </div>
          ) : (
            preflight && !preflight.ready && preflight.remediationPowershell && (
              <div className="space-y-1.5">
                <p className="text-[11.5px] font-medium" style={{ color: "var(--status-amber)" }}>
                  To turn on Hyper-V and Virtual Machine Platform, run this in PowerShell as administrator:
                </p>
                <CopySnippet
                  value={preflight.remediationPowershell}
                  label="Hyper-V PowerShell command"
                  onCopied={onAnnounce}
                />
              </div>
            )
          )}

          {phase3Error && (
            <p role="alert" className="text-[12px]" style={{ color: "var(--status-red)" }}>
              {phase3Error}
            </p>
          )}
        </div>

        {termsAccepted && profile !== "localOnly" && (
          <ZkApiFundsSection
            vmRunning={phase3Status?.vmState === "running"}
            stop={cloudStop?.stop ?? null}
            starting={cloudStop?.part === "tor" ? torBusy : vmBusy}
            onStartAgain={() => void (cloudStop?.part === "tor" ? handleToggleTor() : handleToggleVm())}
            autoWithdraw={state.autoWithdrawBeforeExpiry}
            onStateUpdated={onStateUpdated}
            onBalancesChanged={refreshBalances}
            onShowQr={(title, address, assetHint) => setQrTarget({ title, address, assetHint })}
            onAnnounce={onAnnounce}
          />
        )}
      </ProviderCard>

      {/* ================================================================
          4. Boundless
         ================================================================ */}
      <ProviderCard
        title="Boundless"
        rail="Tempo USDC.e · pay per prompt"
        summary="Pays per prompt in USDC.e on Tempo, with gas paid in USDC.e too. Cloak builds each payment on this PC and signs only those payments."
        status={
          creds?.senderSidecarAvailable ? (
            <StatusPill tone="green" icon={<CheckCircle2 aria-hidden="true" className="h-3 w-3" />}>
              Ready
            </StatusPill>
          ) : (
            <StatusPill tone="neutral">Unavailable</StatusPill>
          )
        }
        advancedOpen={Boolean(openAdvanced.boundless)}
        onToggleAdvanced={() => toggleAdv("boundless")}
        advancedContent={
          <div className="flex items-center justify-between gap-3">
            <div>
              <p className="text-[12.5px] font-medium">
                Boundless attribution
              </p>
              <p className="text-[11.5px]" style={{ color: "var(--text-secondary)" }}>
                Off by default. Tells Boundless your requests come from Cloak. Never sent to other providers, and always off under Local PC only and zkAPI only.
              </p>
            </div>
            <Switch
              label="Boundless attribution"
              disabled={profile !== "privateCloud"}
              checked={fw.boundlessAttribution}
              onChange={(boundlessAttribution) =>
                void onUpdateRule({ boundlessAttribution })
              }
            />
          </div>
        }
      >
        {termsAccepted && profile === "privateCloud" && (
          <div className="space-y-2">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <p className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
                Close refunds what is unspent. Withdraw works without Boundless: it asks the network to close the deposit, then returns it 15 minutes later.
              </p>
              <div className="flex items-center gap-1.5">
                <button
                  type="button"
                  title="Refunds what's unspent."
                  onClick={() => void handleCloseBoundless()}
                  className="cloak-btn-secondary"
                >
                  Close Deposit
                </button>
                <button
                  type="button"
                  title="Asks the network to close the deposit, then returns it 15 minutes later."
                  onClick={() => void handleWithdrawBoundless()}
                  className="cloak-btn-secondary"
                >
                  Withdraw
                </button>
              </div>
            </div>
            <p
              role="status"
              aria-live="polite"
              className="min-h-8 text-[12px] leading-4"
              style={{ color: boundlessNote?.error ? "var(--status-red)" : "var(--text-secondary)" }}
            >
              {boundlessNote?.text}
            </p>
          </div>
        )}
      </ProviderCard>

      {/* ================================================================
          5. Cloud Spend & Activity
         ================================================================ */}
      <CloudSpendActivitySection
        recentReceipts={state.spendSnapshot.recentReceipts}
        onAnnounce={onAnnounce}
      />

      {/* ================================================================
          6. Wallets and backup
         ================================================================ */}
      <section aria-labelledby="vault-heading" className="cloak-card p-5 space-y-4">
        <div className="flex flex-wrap items-start justify-between gap-3">
          <div>
            <h2 id="vault-heading" className="text-[15px] font-semibold tracking-tight">
              Wallets
            </h2>
          </div>

          <div className="flex flex-wrap items-center gap-1.5">
            <button
              type="button"
              onClick={() => {
                setWalletError(null);
                setShowCreateWallet(true);
              }}
              className="cloak-btn-primary inline-flex items-center gap-1.5"
            >
              <Plus aria-hidden="true" className="h-3.5 w-3.5" />
              Create Wallet…
            </button>
            <button
              type="button"
              disabled={wallets.length === 0}
              onClick={() => {
                setExportError(null);
                setExportResult(null);
                setShowExportModal(true);
              }}
              className="cloak-btn-secondary inline-flex items-center gap-1.5"
            >
              <Download aria-hidden="true" className="h-3.5 w-3.5" />
              Export Backup…
            </button>
            <button
              type="button"
              onClick={() => {
                setImportError(null);
                setInspectResult(null);
                setImportResult(null);
                setShowImportModal(true);
              }}
              className="cloak-btn-secondary inline-flex items-center gap-1.5"
            >
              <Upload aria-hidden="true" className="h-3.5 w-3.5" />
              Import Backup…
            </button>
          </div>
        </div>

        <p className="text-[12.5px]" style={{ color: "var(--text-secondary)" }}>
          Your wallets stay on this {deviceNoun(state.platform)}, encrypted to {secretAccountLabel(state.platform)}. Private keys never appear in logs, settings files or on screen.
        </p>

        {wallets.length === 0 ? (
          <div
            className="rounded-[8px] p-4 text-[12.5px]"
            style={{
              background: "var(--bg-card-subtle)",
              border: "1px solid var(--border-hairline)",
              color: "var(--text-secondary)",
            }}
          >
            No wallets yet. Create one, or import a backup from Regents Cloak on Mac, Windows, or Linux.
          </div>
        ) : (
          <div
            className="divide-y rounded-[8px]"
            style={{
              border: "1px solid var(--border-hairline)",
              background: "var(--bg-card-subtle)",
            }}
          >
            {wallets.map((w, idx) => {
              const meta = VAULT_WALLET_KIND_META[w.kind];
              const copied = copiedWalletId === w.id;
              return (
                <div
                  key={w.id}
                  className="flex flex-wrap items-center justify-between gap-3 px-3.5 py-2.5"
                  style={
                    idx > 0
                      ? { borderTop: "1px solid var(--border-hairline)" }
                      : undefined
                  }
                >
                  <div className="min-w-0 flex-1 space-y-0.5">
                    <div className="flex flex-wrap items-center gap-2">
                      <Wallet
                        aria-hidden="true"
                        className="h-3.5 w-3.5 shrink-0"
                        style={{ color: "var(--text-muted)" }}
                      />
                      <span className="text-[13px] font-semibold">{w.label}</span>
                      <StatusPill tone="neutral">{meta.label}</StatusPill>
                      <span className="text-[11.5px]" style={{ color: "var(--text-muted)" }}>
                        {meta.asset}
                      </span>
                    </div>
                    <p className="font-mono-cloak text-[12px] truncate" style={{ color: "var(--text-secondary)" }}>
                      {w.address}
                    </p>
                  </div>

                  <div className="flex shrink-0 items-center gap-1.5">
                    <span className="text-[11px]" style={{ color: "var(--text-muted)" }}>
                      {formatRelativeTime(w.createdAt)}
                    </span>
                    <button
                      type="button"
                      onClick={() => setQrTarget({ title: w.label, address: w.address, assetHint: meta.asset })}
                      aria-label={`Show QR code for ${w.label}`}
                      title="Show QR code"
                      className="cloak-btn-secondary inline-flex items-center gap-1"
                    >
                      <QrCode aria-hidden="true" className="h-3.5 w-3.5" />
                      QR
                    </button>
                    <button
                      type="button"
                      onClick={() => void handleCopyAddress(w)}
                      aria-label={`Copy address for ${w.label}`}
                      className="cloak-btn-secondary inline-flex items-center gap-1"
                    >
                      {copied ? (
                        <>
                          <Check aria-hidden="true" className="h-3.5 w-3.5" style={{ color: "var(--status-green)" }} />
                          Copied
                        </>
                      ) : (
                        <>
                          <Copy aria-hidden="true" className="h-3.5 w-3.5" />
                          Copy
                        </>
                      )}
                    </button>
                    {termsAccepted && (
                      <button
                        type="button"
                        onClick={() => setRevealKeyWallet(w)}
                        aria-label={`Export private key for ${w.label}`}
                        className="cloak-btn-secondary"
                      >
                        Export Key…
                      </button>
                    )}
                  </div>
                </div>
              );
            })}
          </div>
        )}
      </section>

      {/* ================================================================
          Modals: Bridge to other chains, Create Wallet, Export/Import Vault
         ================================================================ */}
      <BridgeModal
        open={showBridgeModal}
        securityProfile={profile}
        balances={balances}
        onClose={() => setShowBridgeModal(false)}
        onBalancesChanged={async () => {
          await refreshBalances();
        }}
        onAnnounce={onAnnounce}
      />

      <ArcTransfersModal
        open={showArcModal}
        veniceAddress={wallets.find((w) => w.kind === "venice")?.address ?? null}
        onBalancesChanged={refreshBalances}
        onAnnounce={onAnnounce}
        onClose={() => setShowArcModal(false)}
      />

      <VeniceTopUpModal
        open={showVeniceTopUp}
        credit={veniceCredit}
        uncertainTopUp={state.veniceUncertainTopUp ?? null}
        onStateUpdated={onStateUpdated}
        onRefresh={refreshBalances}
        onAnnounce={onAnnounce}
        onClose={() => setShowVeniceTopUp(false)}
      />

      <NearTracesModal
        open={showTracesModal}
        chats={chats}
        onOpenChat={onOpenChat}
        onAnnounce={onAnnounce}
        onClose={() => setShowTracesModal(false)}
      />

      <WalletTermsModal
        open={showTermsModal}
        acceptedAt={state.walletTermsAcceptedAt}
        onClose={() => setShowTermsModal(false)}
      />

      <WalletQrModal
        open={qrTarget !== null}
        title={qrTarget?.title ?? ""}
        address={qrTarget?.address ?? ""}
        assetHint={qrTarget?.assetHint ?? ""}
        onAnnounce={onAnnounce}
        onClose={() => setQrTarget(null)}
      />

      <PrivateKeyRevealModal
        wallet={revealKeyWallet}
        onAnnounce={onAnnounce}
        onClose={() => setRevealKeyWallet(null)}
      />

      <Modal
        open={showCreateWallet}
        title="New Wallet"
        subtitle={`Creates a new wallet, encrypted to ${secretAccountLabel(state.platform)} right away.`}
        onClose={() => setShowCreateWallet(false)}
      >
        <form onSubmit={(e) => void handleCreateWallet(e)} className="space-y-4">
          <div className="space-y-1.5">
            <label htmlFor="wallet-kind-select" className="text-[13px] font-medium block">
              Network
            </label>
            <select
              id="wallet-kind-select"
              value={newWalletKind}
              onChange={(e) => setNewWalletKind(e.target.value as VaultWalletKind)}
              className="cloak-input w-full"
            >
              {(["venice", "surplus", "tempo", "arc", "zkapi"] as VaultWalletKind[]).map((kind) => (
                <option key={kind} value={kind}>
                  {VAULT_WALLET_KIND_META[kind].label} · {VAULT_WALLET_KIND_META[kind].asset}
                </option>
              ))}
            </select>
          </div>
          <div className="space-y-1.5">
            <label htmlFor="wallet-label-input" className="text-[13px] font-medium block">
              Wallet label
            </label>
            <input
              id="wallet-label-input"
              type="text"
              data-autofocus
              value={newWalletLabel}
              onChange={(e) => setNewWalletLabel(e.target.value)}
              placeholder="e.g. Workstation Base Wallet"
              className="cloak-input w-full"
            />
          </div>
          {walletError && (
            <p role="alert" className="text-[12px]" style={{ color: "var(--status-red)" }}>
              {walletError}
            </p>
          )}
          <div className="flex justify-end gap-2">
            <button
              type="button"
              onClick={() => setShowCreateWallet(false)}
              className="cloak-btn-secondary"
            >
              Cancel
            </button>
            <button type="submit" disabled={walletBusy} className="cloak-btn-primary">
              {walletBusy ? "Creating…" : "Create Wallet"}
            </button>
          </div>
        </form>
      </Modal>

      <Modal
        open={showExportModal}
        title="Export Backup"
        subtitle="Opens in Regents Cloak on Mac, Windows, or Linux. Cloak cannot recover a forgotten passphrase."
        onClose={() => setShowExportModal(false)}
      >
        {exportResult ? (
          <div className="space-y-4">
            <div
              className="rounded-[8px] p-3.5 space-y-1.5 text-[12.5px]"
              style={{
                background: "var(--status-green-bg)",
                border: "1px solid var(--status-green-border)",
              }}
            >
              <p className="font-semibold">{exportResult.summary}</p>
              <p className="font-mono-cloak text-[11.5px] break-all">
                Path: {exportResult.path}
              </p>
              <p className="font-mono-cloak text-[11.5px]" style={{ color: "var(--text-secondary)" }}>
                Fingerprint: {exportResult.sha256Prefix} · {plural(exportResult.entryCount, "wallet", "wallets")}
              </p>
            </div>
            <div className="flex justify-end">
              <button
                type="button"
                onClick={() => setShowExportModal(false)}
                className="cloak-btn-primary"
              >
                Done
              </button>
            </div>
          </div>
        ) : (
          <form onSubmit={(e) => void handleExportVault(e)} className="space-y-4">
            <div className="space-y-1.5">
              <label htmlFor="export-vault-path" className="text-[13px] font-medium block">
                Destination file
              </label>
              <div className="flex gap-2">
                <input
                  id="export-vault-path"
                  type="text"
                  value={exportPath}
                  onChange={(e) => setExportPath(e.target.value)}
                  className="cloak-input font-mono-cloak flex-1"
                />
                <button
                  type="button"
                  onClick={() => void handleBrowseExportPath()}
                  className="cloak-btn-secondary inline-flex items-center gap-1"
                >
                  <FolderOpen aria-hidden="true" className="h-3.5 w-3.5" />
                  Browse…
                </button>
              </div>
            </div>

            <div className="space-y-1.5">
              <label htmlFor="export-vault-pass" className="text-[13px] font-medium block">
                Backup passphrase (minimum 12 characters)
              </label>
              <input
                id="export-vault-pass"
                type="password"
                autoComplete="new-password"
                value={exportPass}
                onChange={(e) => setExportPass(e.target.value)}
                className="cloak-input w-full"
              />
            </div>

            <div className="space-y-1.5">
              <label htmlFor="export-vault-pass-confirm" className="text-[13px] font-medium block">
                Confirm passphrase
              </label>
              <input
                id="export-vault-pass-confirm"
                type="password"
                autoComplete="new-password"
                value={exportPassConfirm}
                onChange={(e) => setExportPassConfirm(e.target.value)}
                className="cloak-input w-full"
              />
            </div>

            {exportError && (
              <p role="alert" className="text-[12px]" style={{ color: "var(--status-red)" }}>
                {exportError}
              </p>
            )}

            <div className="flex justify-end gap-2">
              <button
                type="button"
                onClick={() => setShowExportModal(false)}
                className="cloak-btn-secondary"
              >
                Cancel
              </button>
              <button type="submit" disabled={exportBusy} className="cloak-btn-primary">
                {exportBusy ? "Encrypting…" : "Export Backup"}
              </button>
            </div>
          </form>
        )}
      </Modal>

      <Modal
        open={showImportModal}
        title="Import Backup"
        subtitle="Checked on this PC before any wallet is added."
        onClose={() => setShowImportModal(false)}
      >
        {importResult ? (
          <div className="space-y-4">
            <div
              className="rounded-[8px] p-3.5 space-y-1 text-[12.5px]"
              style={{
                background: "var(--status-green-bg)",
                border: "1px solid var(--status-green-border)",
              }}
            >
              <p className="font-semibold">
                Imported {plural(importResult.importedCount, "wallet", "wallets")} into Cloak.
              </p>
              {importResult.skippedDuplicates > 0 && (
                <p style={{ color: "var(--text-secondary)" }}>
                  Skipped {plural(importResult.skippedDuplicates, "duplicate wallet", "duplicate wallets")} already present on this PC.
                </p>
              )}
            </div>
            <div className="flex justify-end">
              <button
                type="button"
                onClick={() => setShowImportModal(false)}
                className="cloak-btn-primary"
              >
                Done
              </button>
            </div>
          </div>
        ) : (
          <div className="space-y-4">
            <form onSubmit={(e) => void handleInspectVault(e)} className="space-y-3.5">
              <div className="space-y-1.5">
                <label htmlFor="import-vault-path" className="text-[13px] font-medium block">
                  Backup file
                </label>
                <div className="flex gap-2">
                  <input
                    id="import-vault-path"
                    type="text"
                    value={importPath}
                    onChange={(e) => {
                      setImportPath(e.target.value);
                      setInspectResult(null);
                    }}
                    placeholder="C:\Users\you\Downloads\regents-cloak-backup.cloakvault"
                    className="cloak-input font-mono-cloak flex-1"
                  />
                  <button
                    type="button"
                    onClick={() => void handleBrowseImportPath()}
                    className="cloak-btn-secondary inline-flex items-center gap-1"
                  >
                    <FolderOpen aria-hidden="true" className="h-3.5 w-3.5" />
                    Browse…
                  </button>
                </div>
              </div>

              <div className="space-y-1.5">
                <label htmlFor="import-vault-pass" className="text-[13px] font-medium block">
                  Backup passphrase
                </label>
                <input
                  id="import-vault-pass"
                  type="password"
                  autoComplete="current-password"
                  value={importPass}
                  onChange={(e) => {
                    setImportPass(e.target.value);
                    setInspectResult(null);
                  }}
                  className="cloak-input w-full"
                />
              </div>

              {importError && (
                <p role="alert" className="text-[12px]" style={{ color: "var(--status-red)" }}>
                  {importError}
                </p>
              )}

              {!inspectResult && (
                <div className="flex justify-end gap-2">
                  <button
                    type="button"
                    onClick={() => setShowImportModal(false)}
                    className="cloak-btn-secondary"
                  >
                    Cancel
                  </button>
                  <button type="submit" disabled={importBusy} className="cloak-btn-primary">
                    {importBusy ? "Decrypting…" : "Inspect Backup"}
                  </button>
                </div>
              )}
            </form>

            {inspectResult && (
              <div
                className="rounded-[8px] p-3.5 space-y-3"
                style={{
                  background: "var(--bg-card-subtle)",
                  border: "1px solid var(--border-strong)",
                }}
              >
                <div className="flex items-center justify-between text-[12px]">
                  <span className="font-semibold">
                    Backup checked · {plural(inspectResult.entries.length, "wallet", "wallets")}
                  </span>
                  <span style={{ color: "var(--text-muted)" }}>
                    Exported {formatRelativeTime(inspectResult.exportedAt)}
                  </span>
                </div>
                <ul className="space-y-1.5">
                  {inspectResult.entries.map((entry) => (
                    <li
                      key={`${entry.kind}-${entry.address}`}
                      className="rounded-[6px] px-2.5 py-2 text-[12px]"
                      style={{
                        background: "var(--bg-card)",
                        border: "1px solid var(--border-hairline)",
                      }}
                    >
                      <div className="flex items-center justify-between gap-2">
                        <span className="font-semibold">{entry.label}</span>
                        <StatusPill tone="neutral">
                          {VAULT_WALLET_KIND_META[entry.kind].label}
                        </StatusPill>
                      </div>
                      <p className="font-mono-cloak text-[11px] truncate" style={{ color: "var(--text-secondary)" }}>
                        {entry.address}
                      </p>
                    </li>
                  ))}
                </ul>
                <div className="flex justify-end gap-2 pt-1">
                  <button
                    type="button"
                    onClick={() => setShowImportModal(false)}
                    className="cloak-btn-secondary"
                  >
                    Cancel
                  </button>
                  <button
                    type="button"
                    disabled={importBusy}
                    onClick={() => void handleConfirmImport()}
                    className="cloak-btn-primary"
                  >
                    {importBusy ? "Importing…" : "Import into Cloak"}
                  </button>
                </div>
              </div>
            )}
          </div>
        )}
      </Modal>
    </div>
  );
}

function ProofStat({
  label,
  value,
  mono = false,
}: {
  label: string;
  value: string;
  mono?: boolean;
}) {
  return (
    <div
      className="rounded-[6px] px-2.5 py-1.5"
      style={{
        background: "var(--bg-card)",
        border: "1px solid var(--border-hairline)",
      }}
    >
      <dt className="text-[10.5px]" style={{ color: "var(--text-muted)" }}>
        {label}
      </dt>
      <dd className={`mt-0.5 text-[12px] font-semibold truncate ${mono ? "font-mono-cloak" : ""}`}>
        {value}
      </dd>
    </div>
  );
}

function ProviderCard({
  title,
  rail,
  summary,
  status,
  advancedOpen,
  onToggleAdvanced,
  advancedContent,
  children,
}: {
  title: string;
  rail: string;
  summary: string;
  status: React.ReactNode;
  advancedOpen: boolean;
  onToggleAdvanced: () => void;
  advancedContent: React.ReactNode;
  children?: React.ReactNode;
}) {
  return (
    <section className="cloak-card p-5 space-y-3.5">
      <div className="flex flex-wrap items-start justify-between gap-2">
        <div>
          <h2 className="text-[15px] font-semibold tracking-tight">{title}</h2>
          <p className="text-[12px]" style={{ color: "var(--text-muted)" }}>
            {rail}
          </p>
        </div>
        {status}
      </div>
      <p className="text-[12.5px] leading-relaxed" style={{ color: "var(--text-secondary)" }}>
        {summary}
      </p>
      {children}
      <Disclosure
        title="Advanced"
        open={advancedOpen}
        onToggle={onToggleAdvanced}
      >
        {advancedContent}
      </Disclosure>
    </section>
  );
}
