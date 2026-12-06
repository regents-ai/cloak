import { useCallback, useEffect, useId, useMemo, useRef, useState } from "react";
import {
  AlertTriangle,
  ArrowDownLeft,
  ArrowLeftRight,
  ArrowUpRight,
  BarChart3,
  CheckCircle2,
  Clock,
  Copy,
  Download,
  Eye,
  EyeOff,
  History,
  Info,
  KeyRound,
  Layers,
  Loader2,
  Lock,
  RefreshCw,
  Send,
  ShieldAlert,
  ShieldCheck,
  Sparkles,
  Trash2,
  Vault,
} from "lucide-react";
import { Modal, SegmentedControl, StatusPill } from "../components/Controls";
import { ShieldedWalletActionModal } from "../components/ShieldedWalletActionModal";
import { ShieldedNotesDrawer } from "../components/ShieldedNotesDrawer";
import { ShieldedPrivateSwapPanel } from "../components/ShieldedPrivateSwapPanel";
import { ShieldedFundAiPanel } from "../components/ShieldedFundAiPanel";
import { ShieldedHardwareCustodyCard } from "../components/ShieldedHardwareCustodyCard";
import { ShieldedVaultAuditPanel } from "../components/ShieldedVaultAuditPanel";
import type {
  ActivityHistoryResponseDto,
  NotesAndUtxosResponseDto,
  PoolStatsResponseDto,
  ShieldedActionKind,
  ShieldedProgressEventDto,
  ShieldedWalletNetwork,
  ShieldedWalletStatusDto,
  SupportedChainsResponseDto,
} from "../types/shieldedWallet";
import {
  chainIdToNetworkKey,
  formatShieldedEntry,
  formatShieldedUnits,
  networkKeyToChainId,
  railBadgeLabel,
  shortShieldedAddress,
} from "../lib/shieldedWallet";
import { shieldedWalletIpc } from "../lib/shieldedWalletIpc";

type SubTab = "overview" | "swaps" | "fundAi" | "vaultsAudit" | "pool" | "activity";

const SUB_TABS: Array<{ id: SubTab; label: string; icon: typeof ShieldCheck }> = [
  { id: "overview", label: "Overview", icon: ShieldCheck },
  { id: "swaps", label: "Private Swaps", icon: ArrowLeftRight },
  { id: "fundAi", label: "Fund Private AI", icon: Sparkles },
  { id: "vaultsAudit", label: "Vaults & Audit", icon: Vault },
  { id: "pool", label: "Pool", icon: BarChart3 },
  { id: "activity", label: "Activity", icon: History },
];

export function ShieldedWalletView({
  onOpenPrivateCloud,
  onOpenGeneral,
  onAnnounce,
}: {
  onOpenPrivateCloud: () => void;
  onOpenGeneral: () => void;
  onAnnounce: (msg: string) => void;
}) {
  const [status, setStatus] = useState<ShieldedWalletStatusDto | null>(null);
  const [poolStats, setPoolStats] = useState<PoolStatsResponseDto | null>(null);
  const [notesData, setNotesData] = useState<NotesAndUtxosResponseDto | null>(null);
  const [activityData, setActivityData] =
    useState<ActivityHistoryResponseDto | null>(null);
  const [chainsData, setChainsData] =
    useState<SupportedChainsResponseDto | null>(null);

  const [subTab, setSubTab] = useState<SubTab>("overview");
  const [syncing, setSyncing] = useState(false);
  const [syncProgress, setSyncProgress] = useState<{
    block: number;
    target: number;
  } | null>(null);
  const [loadingPhase2, setLoadingPhase2] = useState(false);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);

  const [notesDrawerOpen, setNotesDrawerOpen] = useState(false);
  const [actionModal, setActionModal] = useState<{
    kind: ShieldedActionKind;
    initialAmount?: string;
  } | null>(null);

  // Onboarding states
  const [creating, setCreating] = useState(false);
  const [generatedPhrase, setGeneratedPhrase] = useState<string | null>(null);
  const [confirmedSaved, setConfirmedSaved] = useState(false);
  const [importOpen, setImportOpen] = useState(false);
  const [importKind, setImportKind] = useState<"phrase" | "viewingKey">("phrase");
  const [importSecret, setImportSecret] = useState("");
  const [importBusy, setImportBusy] = useState(false);
  const [importError, setImportError] = useState<string | null>(null);

  // Recovery phrase stays HIDDEN by default; cleared on tab hide/unmount
  const [revealedPhrase, setRevealedPhrase] = useState<string | null>(null);
  const [phraseBusy, setPhraseBusy] = useState(false);

  // Forget confirmation
  const [forgetOpen, setForgetOpen] = useState(false);

  // Activity filter + Redacted-by-Default export modal
  const [activityFilter, setActivityFilter] = useState<
    "all" | "deposit" | "send" | "withdraw"
  >("all");
  const [exportOpen, setExportOpen] = useState(false);
  const [exportFormat, setExportFormat] = useState<"csv" | "json">("csv");
  const [includeUnredacted, setIncludeUnredacted] = useState(false);
  const [exportBusy, setExportBusy] = useState(false);

  const tabRefs = useRef<Array<HTMLButtonElement | null>>([]);
  const importInputId = useId();
  const importErrorId = useId();

  const refreshPhase2 = useCallback(async () => {
    setLoadingPhase2(true);
    try {
      const [pool, notes, activity, chains] = await Promise.all([
        shieldedWalletIpc.poolStats().catch(() => null),
        shieldedWalletIpc.notesAndUtxos().catch(() => null),
        shieldedWalletIpc.activityHistory().catch(() => null),
        shieldedWalletIpc.supportedChains().catch(() => null),
      ]);
      if (pool) setPoolStats(pool);
      if (notes) setNotesData(notes);
      if (activity) setActivityData(activity);
      if (chains) setChainsData(chains);
    } finally {
      setLoadingPhase2(false);
    }
  }, []);

  const refreshStatus = useCallback(async () => {
    try {
      setErrorMsg(null);
      let next = await shieldedWalletIpc.status();
      if (next.hasWallet && !next.isOpen && next.sidecarVerified) {
        next = await shieldedWalletIpc.open().catch(() => next);
      }
      setStatus(next);
      if (next.hasWallet && next.isOpen) {
        void refreshPhase2();
      }
    } catch (err) {
      setErrorMsg(String(err));
    }
  }, [refreshPhase2]);

  useEffect(() => {
    void refreshStatus();
    let active = true;
    let unlisten = () => {};
    void shieldedWalletIpc
      .onProgress((evt: ShieldedProgressEventDto) => {
        if (active && evt.kind === "block") {
          setSyncProgress({ block: evt.block, target: evt.target });
        }
      })
      .then((fn) => {
        if (active) unlisten = fn;
        else fn();
      });
    return () => {
      active = false;
      unlisten();
      // Hide any revealed phrase and clear owned clipboard when leaving view
      setRevealedPhrase(null);
      void shieldedWalletIpc.clearClipboard().catch(() => {});
    };
  }, [refreshStatus]);

  const handleSelectNetwork = async (network: ShieldedWalletNetwork) => {
    setRevealedPhrase(null);
    setErrorMsg(null);
    try {
      const next = await shieldedWalletIpc.setNetwork(network);
      setStatus(next);
      if (next.hasWallet && next.sidecarVerified) {
        const opened = await shieldedWalletIpc.open().catch(() => next);
        setStatus(opened);
        if (opened.isOpen) void refreshPhase2();
      }
      onAnnounce(`Shielded Wallet network switched to ${network}`);
    } catch (err) {
      setErrorMsg(String(err));
    }
  };

  const handleSync = async () => {
    if (syncing) return;
    setSyncing(true);
    setSyncProgress(null);
    setErrorMsg(null);
    try {
      const next = await shieldedWalletIpc.sync();
      setStatus(next);
      await refreshPhase2();
      onAnnounce("Shielded Wallet synced");
    } catch (err) {
      setErrorMsg(String(err));
    } finally {
      setSyncing(false);
      setSyncProgress(null);
    }
  };

  const handleCancelSync = async () => {
    await shieldedWalletIpc.close().catch(() => {});
    setSyncing(false);
    setSyncProgress(null);
    onAnnounce("Stopped wallet sync");
    void refreshStatus();
  };

  const handleStartCreate = async () => {
    setCreating(true);
    setGeneratedPhrase(null);
    setConfirmedSaved(false);
    setErrorMsg(null);
    try {
      const phrase = await shieldedWalletIpc.newPhrase();
      setGeneratedPhrase(phrase);
    } catch (err) {
      setErrorMsg(String(err));
      setCreating(false);
    }
  };

  const handleFinishCreate = async () => {
    if (!generatedPhrase || !confirmedSaved) return;
    setErrorMsg(null);
    try {
      const next = await shieldedWalletIpc.create(generatedPhrase);
      setGeneratedPhrase(null);
      setConfirmedSaved(false);
      setCreating(false);
      setStatus(next);
      if (next.isOpen) void refreshPhase2();
      onAnnounce("Shielded wallet saved to local Windows vault");
    } catch (err) {
      setErrorMsg(String(err));
    }
  };

  const handleImportSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (importBusy) return;
    setImportError(null);
    if (!importSecret.trim()) {
      setImportError(
        importKind === "phrase"
          ? "Enter your 12-word recovery phrase."
          : "Enter your viewing key."
      );
      return;
    }
    setImportBusy(true);
    try {
      const next = await shieldedWalletIpc.importSecret(importKind, importSecret);
      setImportSecret("");
      setImportOpen(false);
      setStatus(next);
      if (next.isOpen) void refreshPhase2();
      onAnnounce("Shielded wallet imported");
    } catch (err) {
      setImportError(String(err));
    } finally {
      setImportBusy(false);
    }
  };

  const handleRevealPhrase = async () => {
    if (revealedPhrase) {
      setRevealedPhrase(null);
      return;
    }
    setPhraseBusy(true);
    setErrorMsg(null);
    try {
      const phrase = await shieldedWalletIpc.revealPhrase();
      setRevealedPhrase(phrase);
    } catch (err) {
      setErrorMsg(String(err));
    } finally {
      setPhraseBusy(false);
    }
  };

  const handleCopyWithAutoClear = async (
    value: string,
    label: string,
    sensitive: boolean
  ) => {
    try {
      const secs = await shieldedWalletIpc.copySecret(value, sensitive);
      onAnnounce(`${label} copied (auto-clears in ${secs}s)`);
    } catch (err) {
      onAnnounce(String(err));
    }
  };

  const handleForgetWallet = async () => {
    setForgetOpen(false);
    setRevealedPhrase(null);
    try {
      const next = await shieldedWalletIpc.forget();
      setStatus(next);
      setPoolStats(null);
      setNotesData(null);
      setActivityData(null);
      onAnnounce("Shielded wallet removed from this PC");
    } catch (err) {
      setErrorMsg(String(err));
    }
  };

  const handleExportActivity = async () => {
    const entries = activityData?.entries ?? [];
    setExportBusy(true);
    try {
      const savedPath = await shieldedWalletIpc.exportActivity(
        exportFormat,
        includeUnredacted,
        entries
      );
      if (savedPath) {
        setExportOpen(false);
        setIncludeUnredacted(false);
        onAnnounce(
          `Saved ${includeUnredacted ? "unredacted" : "redacted"} ${exportFormat.toUpperCase()} export`
        );
      }
    } catch (err) {
      setErrorMsg(String(err));
    } finally {
      setExportBusy(false);
    }
  };

  const handleTabKeyDown = (index: number, e: React.KeyboardEvent) => {
    if (e.key === "ArrowRight") {
      e.preventDefault();
      const next = (index + 1) % SUB_TABS.length;
      setSubTab(SUB_TABS[next].id);
      tabRefs.current[next]?.focus();
    } else if (e.key === "ArrowLeft") {
      e.preventDefault();
      const prev = (index - 1 + SUB_TABS.length) % SUB_TABS.length;
      setSubTab(SUB_TABS[prev].id);
      tabRefs.current[prev]?.focus();
    } else if (e.key === "Home") {
      e.preventDefault();
      setSubTab(SUB_TABS[0].id);
      tabRefs.current[0]?.focus();
    } else if (e.key === "End") {
      e.preventDefault();
      setSubTab(SUB_TABS[SUB_TABS.length - 1].id);
      tabRefs.current[SUB_TABS.length - 1]?.focus();
    }
  };

  const lockedNotesCount = useMemo(
    () => (notesData?.notes ?? []).filter((n) => n.lockState !== "spendable").length,
    [notesData]
  );

  const filteredActivity = useMemo(() => {
    const all = activityData?.entries ?? [];
    if (activityFilter === "all") return all;
    return all.filter((e) => e.kind === activityFilter);
  }, [activityData, activityFilter]);

  const maxBucketEvents = useMemo(() => {
    const list = poolStats?.buckets ?? [];
    return Math.max(1, ...list.map((b) => b.depositCount + b.withdrawCount));
  }, [poolStats]);

  if (!status) {
    return (
      <div
        role="status"
        className="mx-auto flex max-w-[880px] items-center gap-2 py-12 text-[13px]"
        style={{ color: "var(--text-secondary)" }}
      >
        <Loader2 aria-hidden="true" className="h-4 w-4 animate-spin" />
        <span>Loading Shielded Wallet…</span>
      </div>
    );
  }

  const onlineAllowed =
    status.transportMode === "tor" || status.transportMode === "directDegraded";
  const transportBadge =
    status.transportMode === "tor"
      ? {
          tone: "green" as const,
          label: "Tor SOCKS5",
          Icon: ShieldCheck,
        }
      : status.transportMode === "directDegraded"
        ? {
            tone: "amber" as const,
            label: "Direct · Degraded",
            Icon: ShieldAlert,
          }
        : status.transportMode === "torRequiredUnavailable"
          ? {
              tone: "red" as const,
              label: "Tor required",
              Icon: AlertTriangle,
            }
          : {
              tone: "neutral" as const,
              label: "Offline · Local Only",
              Icon: Lock,
            };
  const TransportIcon = transportBadge.Icon;

  return (
    <div className="mx-auto max-w-[880px] space-y-5 pb-10">
      {/* Header */}
      <header className="flex flex-wrap items-start justify-between gap-3">
        <div className="space-y-1">
          <div className="flex flex-wrap items-center gap-2">
            <h1 className="text-[22px] font-semibold tracking-tight">
              Shielded Wallet
            </h1>
            <StatusPill tone="neutral">Dev preview</StatusPill>
            {status.network === "testChain" && (
              <StatusPill tone="amber">Test funds</StatusPill>
            )}
          </div>
          <p className="text-[12.5px]" style={{ color: "var(--text-secondary)" }}>
            Shared Rust <code className="font-mono-cloak">cloak-wallet</code> engine ·
            Windows DPAPI vault · Loopback host-allowlist tunnel
          </p>
        </div>

        <div className="flex flex-wrap items-center gap-2">
          <StatusPill
            tone={transportBadge.tone}
            icon={<TransportIcon aria-hidden="true" className="h-3 w-3" />}
          >
            {transportBadge.label}
          </StatusPill>

          {status.hasWallet && (
            <>
              {syncing ? (
                <button
                  type="button"
                  className="cloak-btn-secondary"
                  onClick={() => void handleCancelSync()}
                >
                  Cancel sync
                </button>
              ) : (
                <button
                  type="button"
                  className="cloak-btn-primary inline-flex items-center gap-1.5"
                  disabled={!onlineAllowed || !status.sidecarVerified}
                  onClick={() => void handleSync()}
                >
                  <RefreshCw aria-hidden="true" className="h-3.5 w-3.5" />
                  <span>Sync</span>
                </button>
              )}
            </>
          )}
        </div>
      </header>

      {/* Transport & Integrity Banners */}
      {status.transportMode === "directDegraded" && (
        <div
          role="status"
          className="flex flex-wrap items-center justify-between gap-3 rounded-[9px] px-4 py-3 text-[12.5px]"
          style={{
            background: "var(--status-amber-bg)",
            border: "1px solid var(--status-amber-border)",
          }}
        >
          <div className="flex items-start gap-2.5 min-w-0">
            <ShieldAlert
              aria-hidden="true"
              className="mt-0.5 h-4 w-4 shrink-0"
              style={{ color: "var(--status-amber)" }}
            />
            <div className="space-y-0.5">
              <p className="font-semibold" style={{ color: "var(--status-amber)" }}>
                Running without Tor (degraded metadata privacy)
              </p>
              <p style={{ color: "var(--text-secondary)" }}>
                Allowlisted RPC and POI endpoints can see your IP address while Tor is off.
              </p>
            </div>
          </div>
          <button
            type="button"
            className="cloak-btn-secondary shrink-0"
            onClick={onOpenPrivateCloud}
          >
            Start Tor in Private Cloud
          </button>
        </div>
      )}

      {status.transportMode === "torRequiredUnavailable" && (
        <div
          role="alert"
          className="flex flex-wrap items-center justify-between gap-3 rounded-[9px] px-4 py-3 text-[12.5px]"
          style={{
            background: "var(--status-red-bg)",
            border: "1px solid var(--status-red-border)",
          }}
        >
          <div className="flex items-start gap-2.5 min-w-0">
            <AlertTriangle
              aria-hidden="true"
              className="mt-0.5 h-4 w-4 shrink-0"
              style={{ color: "var(--status-red)" }}
            />
            <div className="space-y-0.5">
              <p className="font-semibold" style={{ color: "var(--status-red)" }}>
                Network blocked until Tor is running
              </p>
              <p style={{ color: "var(--text-secondary)" }}>
                Your security profile requires Tor SOCKS5 routing before Shielded Wallet can connect.
              </p>
            </div>
          </div>
          <button
            type="button"
            className="cloak-btn-secondary shrink-0"
            onClick={onOpenPrivateCloud}
          >
            Open Private Cloud
          </button>
        </div>
      )}

      {status.transportMode === "offline" && (
        <div
          className="flex flex-wrap items-center justify-between gap-3 rounded-[9px] px-4 py-3 text-[12.5px]"
          style={{
            background: "var(--bg-card-subtle)",
            border: "1px solid var(--border-hairline)",
          }}
        >
          <div className="flex items-start gap-2.5">
            <Lock
              aria-hidden="true"
              className="mt-0.5 h-4 w-4 shrink-0"
              style={{ color: "var(--text-secondary)" }}
            />
            <p style={{ color: "var(--text-secondary)" }}>
              Allowed connections is set to <strong>Local PC only</strong>. Network actions are
              hard-blocked; saved balances stay readable offline.
            </p>
          </div>
          <button
            type="button"
            className="cloak-btn-secondary shrink-0"
            onClick={onOpenGeneral}
          >
            Allowed connections…
          </button>
        </div>
      )}

      {!status.sidecarVerified && status.sidecarMessage && (
        <div
          role="alert"
          className="flex items-start gap-2.5 rounded-[9px] px-4 py-3 text-[12.5px]"
          style={{
            background: "var(--status-amber-bg)",
            border: "1px solid var(--status-amber-border)",
          }}
        >
          <AlertTriangle
            aria-hidden="true"
            className="mt-0.5 h-4 w-4 shrink-0"
            style={{ color: "var(--status-amber)" }}
          />
          <div className="space-y-0.5">
            <p className="font-semibold" style={{ color: "var(--status-amber)" }}>
              Engine binary not staged or SHA-256 unverified
            </p>
            <p style={{ color: "var(--text-secondary)" }}>{status.sidecarMessage}</p>
          </div>
        </div>
      )}

      {errorMsg && (
        <div
          role="alert"
          className="flex items-start gap-2.5 rounded-[9px] px-4 py-3 text-[12.5px]"
          style={{
            background: "var(--status-red-bg)",
            border: "1px solid var(--status-red-border)",
            color: "var(--status-red)",
          }}
        >
          <AlertTriangle aria-hidden="true" className="mt-0.5 h-4 w-4 shrink-0" />
          <span>{errorMsg}</span>
        </div>
      )}

      {/* Multi-Chain Switcher Card */}
      <section className="cloak-card p-4 space-y-3" aria-label="Multi-chain network switcher">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div>
            <p className="text-[13px] font-semibold">Network &amp; Multi-Chain Rails</p>
            <p className="text-[12px] tabular-nums" style={{ color: "var(--text-secondary)" }}>
              {syncing && syncProgress
                ? `Syncing block ${syncProgress.block.toLocaleString()} of ${syncProgress.target.toLocaleString()}…`
                : syncing
                  ? "Syncing shielded Merkle tree…"
                  : status.snapshot
                    ? `Block ${status.snapshot.block.toLocaleString()}${
                        status.savedAt
                          ? ` · Saved ${new Date(status.savedAt).toLocaleTimeString()}`
                          : ""
                      }`
                    : "Not synced yet"}
            </p>
          </div>
          {chainsData?.isFallbackCatalog && (
            <StatusPill tone="neutral">Canonical chain table</StatusPill>
          )}
        </div>

        <div
          role="radiogroup"
          aria-label="Shielded Wallet chain"
          className="flex flex-wrap items-center gap-1.5"
        >
          {(
            chainsData?.chains ?? [
              {
                chainId: 1 as const,
                name: "Ethereum",
                nativeSymbol: "ETH",
                isTestnet: false,
                hasNativeRailgunPool: true,
                availableRails: ["direct" as const, "cow" as const, "across" as const, "cctp" as const],
                supportedTokens: ["ETH", "USDC"],
                enabled: true,
              },
              {
                chainId: 42161 as const,
                name: "Arbitrum",
                nativeSymbol: "ETH",
                isTestnet: false,
                hasNativeRailgunPool: true,
                availableRails: ["direct" as const, "cow" as const, "across" as const],
                supportedTokens: ["ETH", "USDC"],
                enabled: true,
              },
              {
                chainId: 137 as const,
                name: "Polygon",
                nativeSymbol: "POL",
                isTestnet: false,
                hasNativeRailgunPool: true,
                availableRails: ["direct" as const, "across" as const],
                supportedTokens: ["POL", "USDC"],
                enabled: true,
              },
              {
                chainId: 8453 as const,
                name: "Base",
                nativeSymbol: "ETH",
                isTestnet: false,
                hasNativeRailgunPool: false,
                availableRails: ["cow" as const, "across" as const, "cctp" as const],
                supportedTokens: ["ETH", "USDC"],
                enabled: true,
              },
              {
                chainId: 5042 as const,
                name: "Arc",
                nativeSymbol: "USDC",
                isTestnet: false,
                hasNativeRailgunPool: false,
                availableRails: ["cctp" as const, "across" as const],
                supportedTokens: ["USDC"],
                enabled: true,
              },
              {
                chainId: 11155111 as const,
                name: "Sepolia",
                nativeSymbol: "ETH",
                isTestnet: true,
                hasNativeRailgunPool: true,
                availableRails: ["direct" as const, "cow" as const],
                supportedTokens: ["ETH", "USDC"],
                enabled: true,
              },
            ]
          ).map((chain) => {
            const netKey = chainIdToNetworkKey(chain.chainId);
            const selected = status.network === netKey;
            const railTags = chain.availableRails
              .filter((r) => r !== "direct")
              .slice(0, 2)
              .map(railBadgeLabel);
            return (
              <button
                key={chain.chainId}
                type="button"
                role="radio"
                aria-checked={selected}
                onClick={() => void handleSelectNetwork(netKey)}
                className="inline-flex items-center gap-1.5 rounded-[7px] px-2.5 py-1.5 text-[12px] font-medium cursor-pointer transition-colors duration-150"
                style={
                  selected
                    ? { background: "var(--cta-bg)", color: "var(--cta-text)" }
                    : {
                        background: "var(--bg-card-subtle)",
                        border: "1px solid var(--border-hairline)",
                        color: "var(--text-primary)",
                      }
                }
              >
                <span>{chain.name}</span>
                {chain.hasNativeRailgunPool ? (
                  <span
                    className="rounded px-1 py-0.5 text-[10px] font-semibold"
                    style={
                      selected
                        ? { background: "rgba(255,255,255,0.18)", color: "var(--cta-text)" }
                        : { background: "var(--status-green-bg)", color: "var(--status-green)" }
                    }
                  >
                    RAILGUN
                  </span>
                ) : (
                  railTags.length > 0 && (
                    <span
                      className="rounded px-1 py-0.5 text-[10px] font-medium"
                      style={
                        selected
                          ? { background: "rgba(255,255,255,0.18)", color: "var(--cta-text)" }
                          : { background: "var(--bg-hover)", color: "var(--text-secondary)" }
                      }
                    >
                      {railTags.join(" · ")}
                    </span>
                  )
                )}
              </button>
            );
          })}
          <button
            type="button"
            role="radio"
            aria-checked={status.network === "testChain"}
            onClick={() => void handleSelectNetwork("testChain")}
            className="inline-flex items-center gap-1 rounded-[7px] px-2.5 py-1.5 text-[12px] font-medium cursor-pointer transition-colors duration-150"
            style={
              status.network === "testChain"
                ? { background: "var(--cta-bg)", color: "var(--cta-text)" }
                : {
                    background: "var(--bg-card-subtle)",
                    border: "1px solid var(--border-hairline)",
                    color: "var(--text-secondary)",
                  }
            }
          >
            <span>Test chain</span>
          </button>
        </div>
      </section>

      {/* No Wallet -> Create or Import */}
      {!status.hasWallet ? (
        creating ? (
          <section className="cloak-card p-5 space-y-4">
            <div className="space-y-1">
              <h2 className="text-[15px] font-semibold tracking-tight">
                Back up your 12-word recovery phrase
              </h2>
              <p className="text-[12.5px]" style={{ color: "var(--text-secondary)" }}>
                Write these words down offline. Anyone who has them can spend from this
                wallet, and Regents Cloak cannot recover them.
              </p>
            </div>

            {generatedPhrase ? (
              <>
                <PhraseGrid words={generatedPhrase.split(" ")} />
                <div className="flex flex-wrap items-center justify-between gap-3">
                  <label className="inline-flex items-center gap-2 text-[13px] cursor-pointer">
                    <input
                      type="checkbox"
                      checked={confirmedSaved}
                      onChange={(e) => setConfirmedSaved(e.target.checked)}
                    />
                    <span>I wrote these 12 words down safely</span>
                  </label>
                  <button
                    type="button"
                    className="cloak-btn-secondary inline-flex items-center gap-1.5"
                    onClick={() =>
                      void handleCopyWithAutoClear(
                        generatedPhrase,
                        "Recovery phrase",
                        true
                      )
                    }
                  >
                    <Copy aria-hidden="true" className="h-3.5 w-3.5" />
                    <span>Copy (clears in 30s)</span>
                  </button>
                </div>
                <div className="flex justify-end gap-2 pt-2">
                  <button
                    type="button"
                    className="cloak-btn-secondary"
                    onClick={() => {
                      setCreating(false);
                      setGeneratedPhrase(null);
                      setConfirmedSaved(false);
                    }}
                  >
                    Cancel
                  </button>
                  <button
                    type="button"
                    className="cloak-btn-primary"
                    disabled={!confirmedSaved}
                    onClick={() => void handleFinishCreate()}
                  >
                    Save to local vault
                  </button>
                </div>
              </>
            ) : (
              <div
                role="status"
                className="flex items-center gap-2 py-6 text-[13px]"
                style={{ color: "var(--text-secondary)" }}
              >
                <Loader2 aria-hidden="true" className="h-4 w-4 animate-spin" />
                <span>Generating recovery phrase inside isolated engine…</span>
              </div>
            )}
          </section>
        ) : (
          <div className="space-y-4">
          <section className="cloak-card p-8 text-center space-y-4">
            <div
              className="mx-auto inline-flex h-12 w-12 items-center justify-center rounded-[12px]"
              style={{
                background: "var(--bg-card-subtle)",
                border: "1px solid var(--border-hairline)",
              }}
            >
              <Lock aria-hidden="true" className="h-6 w-6" />
            </div>
            <div className="mx-auto max-w-md space-y-1.5">
              <h2 className="text-[16px] font-semibold tracking-tight">
                Hold and send USDC and ETH privately on Ethereum
              </h2>
              <p className="text-[13px]" style={{ color: "var(--text-secondary)" }}>
                Keys stay sealed to your Windows account with DPAPI and never leave this
                PC.
              </p>
            </div>
            <div className="flex flex-wrap items-center justify-center gap-2.5 pt-1">
              <button
                type="button"
                className="cloak-btn-primary"
                disabled={!status.sidecarVerified}
                onClick={() => void handleStartCreate()}
              >
                Create wallet
              </button>
              <button
                type="button"
                className="cloak-btn-secondary"
                disabled={!status.sidecarVerified}
                onClick={() => {
                  setImportOpen(true);
                  setImportError(null);
                }}
              >
                Add existing
              </button>
            </div>
          </section>
          <ShieldedHardwareCustodyCard
            hasWallet={false}
            sidecarVerified={status.sidecarVerified}
            onCopyText={(val, label, sensitive) =>
              void handleCopyWithAutoClear(val, label, sensitive)
            }
            onDerived={() => void refreshStatus()}
            onAnnounce={onAnnounce}
          />
          </div>
        )
      ) : (
        <>
          {/* Primary Balance & Action Card */}
          <section className="cloak-card p-5 space-y-4">
            <div className="flex flex-wrap items-start justify-between gap-3">
              <div className="space-y-1">
                <div className="flex items-center gap-2">
                  <h2 className="text-[15px] font-semibold tracking-tight">
                    Private balance
                  </h2>
                  {status.opened && !status.opened.canSend && (
                    <StatusPill tone="neutral">View only</StatusPill>
                  )}
                </div>
                <p className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
                  Spendable shielded balance vs. funds awaiting Private Proof of Innocence
                </p>
              </div>

              <button
                type="button"
                className="cloak-btn-secondary inline-flex items-center gap-1.5"
                onClick={() => setNotesDrawerOpen(true)}
              >
                <Layers aria-hidden="true" className="h-3.5 w-3.5" />
                <span>UTXOs &amp; Locked Notes</span>
                {lockedNotesCount > 0 && (
                  <span
                    className="rounded-full px-1.5 py-0.5 text-[10.5px] font-semibold tabular-nums"
                    style={{
                      background: "var(--status-amber-bg)",
                      color: "var(--status-amber)",
                    }}
                  >
                    {lockedNotesCount} locked
                  </span>
                )}
              </button>
            </div>

            {status.snapshot && status.snapshot.private.length > 0 ? (
              <div className="grid gap-3 sm:grid-cols-2">
                {status.snapshot.private.map((bal, idx) => (
                  <div
                    key={bal.token}
                    className="rounded-[8px] p-3.5 space-y-1.5"
                    style={{
                      background: idx === 0 ? "var(--bg-card-subtle)" : "var(--bg-card)",
                      border: "1px solid var(--border-hairline)",
                    }}
                  >
                    <p
                      className="text-[11.5px] font-medium"
                      style={{ color: "var(--text-secondary)" }}
                    >
                      {bal.symbol} · Spendable
                    </p>
                    <p className="text-[20px] font-semibold tracking-tight tabular-nums">
                      {formatShieldedUnits(bal.available, bal.decimals, bal.symbol)}
                    </p>
                    {bal.pending !== "0" && (
                      <div className="flex flex-wrap items-center gap-2 pt-1 text-[12px]">
                        <StatusPill
                          tone="amber"
                          icon={<Clock aria-hidden="true" className="h-3 w-3" />}
                        >
                          POI pending
                        </StatusPill>
                        <span
                          className="tabular-nums"
                          style={{ color: "var(--text-secondary)" }}
                        >
                          +{formatShieldedUnits(bal.pending, bal.decimals, bal.symbol)}
                        </span>
                      </div>
                    )}
                  </div>
                ))}
              </div>
            ) : (
              <p className="text-[13px]" style={{ color: "var(--text-secondary)" }}>
                Sync to load private balances on this network.
              </p>
            )}

            {status.opened?.canSend && (
              <div className="flex flex-wrap items-center gap-2 pt-1">
                <button
                  type="button"
                  className="cloak-btn-primary inline-flex items-center gap-1.5"
                  disabled={!onlineAllowed}
                  onClick={() => setActionModal({ kind: "deposit" })}
                >
                  <ArrowDownLeft aria-hidden="true" className="h-3.5 w-3.5" />
                  <span>Shield</span>
                </button>
                <button
                  type="button"
                  className="cloak-btn-secondary inline-flex items-center gap-1.5"
                  disabled={!onlineAllowed}
                  onClick={() => setActionModal({ kind: "send" })}
                >
                  <Send aria-hidden="true" className="h-3.5 w-3.5" />
                  <span>Private send</span>
                </button>
                <button
                  type="button"
                  className="cloak-btn-secondary inline-flex items-center gap-1.5"
                  disabled={!onlineAllowed}
                  onClick={() => setActionModal({ kind: "withdraw" })}
                >
                  <ArrowUpRight aria-hidden="true" className="h-3.5 w-3.5" />
                  <span>Unshield</span>
                </button>
                {status.network === "testChain" && (
                  <button
                    type="button"
                    className="cloak-btn-secondary ml-auto"
                    disabled={!onlineAllowed}
                    onClick={async () => {
                      try {
                        const next = await shieldedWalletIpc.faucet();
                        setStatus(next);
                        onAnnounce("Added test funds");
                      } catch (err) {
                        setErrorMsg(String(err));
                      }
                    }}
                  >
                    Add test funds
                  </button>
                )}
              </div>
            )}
          </section>

          {/* Sub-navigation Tablist (WAI-ARIA APG) */}
          <div
            role="tablist"
            aria-label="Shielded Wallet sections"
            className="inline-flex items-center gap-1 rounded-[8px] p-1"
            style={{
              background: "var(--bg-card-subtle)",
              border: "1px solid var(--border-hairline)",
            }}
          >
            {SUB_TABS.map((tab, idx) => {
              const Icon = tab.icon;
              const active = subTab === tab.id;
              return (
                <button
                  key={tab.id}
                  ref={(el) => {
                    tabRefs.current[idx] = el;
                  }}
                  type="button"
                  role="tab"
                  id={`shielded-tab-${tab.id}`}
                  aria-selected={active}
                  aria-controls={`shielded-panel-${tab.id}`}
                  tabIndex={active ? 0 : -1}
                  onKeyDown={(e) => handleTabKeyDown(idx, e)}
                  onClick={() => setSubTab(tab.id)}
                  className="inline-flex items-center gap-1.5 rounded-[6px] px-3 py-1.5 text-[12.5px] font-medium cursor-pointer transition-colors duration-150"
                  style={
                    active
                      ? { background: "var(--cta-bg)", color: "var(--cta-text)" }
                      : { background: "transparent", color: "var(--text-secondary)" }
                  }
                >
                  <Icon aria-hidden="true" className="h-3.5 w-3.5" />
                  <span>{tab.label}</span>
                </button>
              );
            })}
          </div>

          {/* Tab Panel: Overview & Security */}
          {subTab === "overview" && (
            <div
              role="tabpanel"
              id="shielded-panel-overview"
              aria-labelledby="shielded-tab-overview"
              className="space-y-4"
            >
              {status.opened?.canSend &&
                status.snapshot &&
                status.snapshot.public.length > 0 && (
                  <section className="cloak-card p-4 space-y-2.5">
                    <h3 className="text-[14px] font-semibold">Public funding balances</h3>
                    <div className="flex flex-wrap gap-3">
                      {status.snapshot.public.map((pub) => (
                        <div
                          key={pub.token ?? "ETH"}
                          className="rounded-[7px] px-3 py-2 text-[13px] font-medium tabular-nums"
                          style={{
                            background: "var(--bg-card-subtle)",
                            border: "1px solid var(--border-hairline)",
                          }}
                        >
                          {formatShieldedUnits(pub.amount, pub.decimals, pub.symbol)}
                        </div>
                      ))}
                    </div>
                  </section>
                )}

              {status.opened && (
                <section className="cloak-card p-4 space-y-3">
                  <h3 className="text-[14px] font-semibold">Addresses</h3>
                  <div className="space-y-2">
                    <AddressRow
                      label="Private (0zk)"
                      address={status.opened.privateAddress}
                      onCopy={() =>
                        void handleCopyWithAutoClear(
                          status.opened!.privateAddress,
                          "Private address",
                          false
                        )
                      }
                    />
                    {status.opened.publicAddress && (
                      <AddressRow
                        label="Public (0x)"
                        address={status.opened.publicAddress}
                        onCopy={() =>
                          void handleCopyWithAutoClear(
                            status.opened!.publicAddress!,
                            "Public address",
                            false
                          )
                        }
                      />
                    )}
                  </div>
                </section>
              )}

              {/* Recovery Phrase — Hidden by Default */}
              <section className="cloak-card p-4 space-y-3">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div>
                    <h3 className="text-[14px] font-semibold flex items-center gap-1.5">
                      <KeyRound aria-hidden="true" className="h-4 w-4" />
                      <span>Recovery phrase &amp; vault</span>
                    </h3>
                    <p
                      className="mt-0.5 text-[12px]"
                      style={{ color: "var(--text-secondary)" }}
                    >
                      Hidden by default. Copied secrets are excluded from Windows Clipboard
                      History and cleared after 30 seconds.
                    </p>
                  </div>
                  <div className="flex items-center gap-2">
                    {status.opened?.canSend && (
                      <button
                        type="button"
                        className="cloak-btn-secondary inline-flex items-center gap-1.5"
                        disabled={phraseBusy}
                        onClick={() => void handleRevealPhrase()}
                      >
                        {revealedPhrase ? (
                          <>
                            <EyeOff aria-hidden="true" className="h-3.5 w-3.5" />
                            <span>Hide phrase</span>
                          </>
                        ) : (
                          <>
                            <Eye aria-hidden="true" className="h-3.5 w-3.5" />
                            <span>{phraseBusy ? "Unlocking…" : "Reveal phrase"}</span>
                          </>
                        )}
                      </button>
                    )}
                    <button
                      type="button"
                      className="cloak-btn-danger inline-flex items-center gap-1.5"
                      onClick={() => setForgetOpen(true)}
                    >
                      <Trash2 aria-hidden="true" className="h-3.5 w-3.5" />
                      <span>Forget wallet</span>
                    </button>
                  </div>
                </div>

                {revealedPhrase && (
                  <div className="space-y-3 pt-1">
                    <PhraseGrid words={revealedPhrase.split(" ")} />
                    <div className="flex flex-wrap items-center gap-2">
                      <button
                        type="button"
                        className="cloak-btn-secondary inline-flex items-center gap-1.5"
                        onClick={() =>
                          void handleCopyWithAutoClear(
                            revealedPhrase,
                            "Recovery phrase",
                            true
                          )
                        }
                      >
                        <Copy aria-hidden="true" className="h-3.5 w-3.5" />
                        <span>Copy phrase (clears in 30s)</span>
                      </button>
                      <button
                        type="button"
                        className="cloak-btn-secondary"
                        onClick={async () => {
                          await shieldedWalletIpc.clearClipboard();
                          onAnnounce("Cleared wallet clipboard entry");
                        }}
                      >
                        Clear clipboard now
                      </button>
                    </div>
                  </div>
                )}
              </section>

              {/* Phase 4C: Hardware-Derived Custody Status & USB Policy */}
              <ShieldedHardwareCustodyCard
                hasWallet={true}
                sidecarVerified={status.sidecarVerified}
                onCopyText={(val, label, sensitive) =>
                  void handleCopyWithAutoClear(val, label, sensitive)
                }
                onDerived={() => void refreshStatus()}
                onAnnounce={onAnnounce}
              />
            </div>
          )}

          {/* Tab Panel: Pool Anonymity View */}
          {subTab === "pool" && (
            <section
              role="tabpanel"
              id="shielded-panel-pool"
              aria-labelledby="shielded-tab-pool"
              className="cloak-card p-5 space-y-4"
            >
              <div className="flex flex-wrap items-start justify-between gap-2">
                <div>
                  <h3 className="text-[15px] font-semibold tracking-tight">
                    Pool amount buckets
                  </h3>
                  <p className="text-[12px] tabular-nums" style={{ color: "var(--text-secondary)" }}>
                    {poolStats?.asOfBlock
                      ? `As of block ${poolStats.asOfBlock.toLocaleString()} · ${poolStats.totalShieldedEvents.toLocaleString()} total events`
                      : "Common deposit and withdrawal denominations in the shielded pool"}
                  </p>
                </div>
                <button
                  type="button"
                  className="cloak-btn-secondary"
                  disabled={loadingPhase2}
                  onClick={() => void refreshPhase2()}
                >
                  {loadingPhase2 ? "Refreshing…" : "Refresh"}
                </button>
              </div>

              {/* Stale-data warning */}
              {poolStats?.isStale && (
                <div
                  role="status"
                  className="flex flex-wrap items-center justify-between gap-2 rounded-[8px] px-3.5 py-2.5 text-[12px]"
                  style={{
                    background: "var(--status-amber-bg)",
                    border: "1px solid var(--status-amber-border)",
                  }}
                >
                  <span className="flex items-center gap-2 font-medium" style={{ color: "var(--status-amber)" }}>
                    <AlertTriangle aria-hidden="true" className="h-3.5 w-3.5 shrink-0" />
                    <span>
                      {poolStats.staleReason ??
                        "Pool statistics may be stale. Sync to fetch recent pool activity."}
                    </span>
                  </span>
                  {onlineAllowed && (
                    <button
                      type="button"
                      className="cloak-btn-secondary"
                      onClick={() => void handleSync()}
                    >
                      Sync now
                    </button>
                  )}
                </div>
              )}

              {/* Honest counts != distinct depositors disclaimer */}
              <div
                className="flex items-start gap-2 rounded-[8px] px-3.5 py-2.5 text-[12px]"
                style={{
                  background: "var(--bg-card-subtle)",
                  border: "1px solid var(--border-hairline)",
                  color: "var(--text-secondary)",
                }}
              >
                <Info aria-hidden="true" className="mt-0.5 h-3.5 w-3.5 shrink-0" />
                <p>
                  {poolStats?.disclaimer ??
                    "Event counts reflect shielded pool activity in each amount bucket, not distinct depositors. One participant or relayer can produce multiple events."}
                </p>
              </div>

              {poolStats?.status === "unavailable" ? (
                <div
                  className="rounded-[8px] p-4 text-[12.5px]"
                  style={{
                    background: "var(--bg-card-subtle)",
                    border: "1px solid var(--border-hairline)",
                    color: "var(--text-secondary)",
                  }}
                >
                  {poolStats.reason}
                </div>
              ) : !poolStats || poolStats.buckets.length === 0 ? (
                <p className="text-[13px] py-4" style={{ color: "var(--text-secondary)" }}>
                  No pool bucket data available for this network yet.
                </p>
              ) : (
                <div className="overflow-x-auto">
                  <table className="w-full border-collapse text-left text-[12.5px]">
                    <thead>
                      <tr
                        style={{
                          borderBottom: "1px solid var(--border-hairline)",
                          color: "var(--text-secondary)",
                        }}
                      >
                        <th className="py-2 pr-3 font-medium">Bucket</th>
                        <th className="py-2 px-3 font-medium">Activity volume</th>
                        <th className="py-2 px-3 font-medium text-right">Deposits</th>
                        <th className="py-2 px-3 font-medium text-right">Exits</th>
                        <th className="py-2 px-3 font-medium text-right">24h</th>
                        {status.opened?.canSend && (
                          <th className="py-2 pl-3 font-medium text-right">Action</th>
                        )}
                      </tr>
                    </thead>
                    <tbody>
                      {poolStats.buckets.map((bucket) => {
                        const total = bucket.depositCount + bucket.withdrawCount;
                        const pct = Math.max(4, Math.round((total / maxBucketEvents) * 100));
                        return (
                          <tr
                            key={`${bucket.symbol}-${bucket.amountUnits}`}
                            style={{ borderBottom: "1px solid var(--border-hairline)" }}
                          >
                            <td className="py-2.5 pr-3 font-semibold tabular-nums">
                              {bucket.label}
                            </td>
                            <td className="py-2.5 px-3 min-w-[140px]">
                              <div
                                className="h-2 w-full rounded-full overflow-hidden"
                                style={{ background: "var(--bg-hover)" }}
                                aria-hidden="true"
                              >
                                <div
                                  className="h-full rounded-full"
                                  style={{
                                    width: `${pct}%`,
                                    background: "var(--cta-bg)",
                                  }}
                                />
                              </div>
                            </td>
                            <td className="py-2.5 px-3 text-right tabular-nums">
                              {bucket.depositCount.toLocaleString()}
                            </td>
                            <td className="py-2.5 px-3 text-right tabular-nums">
                              {bucket.withdrawCount.toLocaleString()}
                            </td>
                            <td
                              className="py-2.5 px-3 text-right tabular-nums"
                              style={{ color: "var(--text-secondary)" }}
                            >
                              {bucket.recent24hCount.toLocaleString()}
                            </td>
                            {status.opened?.canSend && (
                              <td className="py-2.5 pl-3 text-right">
                                <button
                                  type="button"
                                  className="cloak-btn-secondary"
                                  disabled={!onlineAllowed}
                                  onClick={() =>
                                    setActionModal({
                                      kind: "deposit",
                                      initialAmount: formatShieldedEntry(
                                        bucket.amountUnits,
                                        bucket.decimals
                                      ),
                                    })
                                  }
                                >
                                  Use
                                </button>
                              </td>
                            )}
                          </tr>
                        );
                      })}
                    </tbody>
                  </table>
                </div>
              )}
            </section>
          )}

          {/* Tab Panel: Activity Timeline + Redacted-by-Default Export */}
          {subTab === "activity" && (
            <section
              role="tabpanel"
              id="shielded-panel-activity"
              aria-labelledby="shielded-tab-activity"
              className="cloak-card p-5 space-y-4"
            >
              <div className="flex flex-wrap items-center justify-between gap-3">
                <div>
                  <h3 className="text-[15px] font-semibold tracking-tight">Activity</h3>
                  <p className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
                    Exports redact addresses, tx hashes, and memos by default and neutralize
                    CSV spreadsheet formulas.
                  </p>
                </div>
                <button
                  type="button"
                  className="cloak-btn-secondary inline-flex items-center gap-1.5"
                  disabled={!activityData || activityData.entries.length === 0}
                  onClick={() => {
                    setIncludeUnredacted(false);
                    setExportOpen(true);
                  }}
                >
                  <Download aria-hidden="true" className="h-3.5 w-3.5" />
                  <span>Export…</span>
                </button>
              </div>

              <div className="flex flex-wrap items-center gap-1.5" role="group" aria-label="Filter activity">
                {(["all", "deposit", "send", "withdraw"] as const).map((f) => {
                  const active = activityFilter === f;
                  const label =
                    f === "all"
                      ? "All"
                      : f === "deposit"
                        ? "Shielded"
                        : f === "send"
                          ? "Private sends"
                          : "Unshielded";
                  return (
                    <button
                      key={f}
                      type="button"
                      aria-pressed={active}
                      onClick={() => setActivityFilter(f)}
                      className="rounded-[5px] px-2.5 py-1 text-[12px] font-medium cursor-pointer transition-colors duration-150"
                      style={
                        active
                          ? { background: "var(--cta-bg)", color: "var(--cta-text)" }
                          : { background: "var(--bg-hover)", color: "var(--text-secondary)" }
                      }
                    >
                      {label}
                    </button>
                  );
                })}
              </div>

              {activityData?.status === "unavailable" ? (
                <div
                  className="rounded-[8px] p-4 text-[12.5px]"
                  style={{
                    background: "var(--bg-card-subtle)",
                    border: "1px solid var(--border-hairline)",
                    color: "var(--text-secondary)",
                  }}
                >
                  {activityData.reason}
                </div>
              ) : filteredActivity.length === 0 ? (
                <p className="py-4 text-[13px]" style={{ color: "var(--text-secondary)" }}>
                  No activity entries match this filter.
                </p>
              ) : (
                <ul className="divide-y" style={{ borderColor: "var(--border-hairline)" }}>
                  {filteredActivity.map((entry) => {
                    const tone =
                      entry.status === "confirmed"
                        ? "green"
                        : entry.status === "failed"
                          ? "red"
                          : "amber";
                    const Icon =
                      entry.kind === "deposit"
                        ? ArrowDownLeft
                        : entry.kind === "send"
                          ? Send
                          : ArrowUpRight;
                    return (
                      <li
                        key={entry.id}
                        className="flex flex-wrap items-center justify-between gap-3 py-3"
                      >
                        <div className="flex items-start gap-2.5 min-w-0">
                          <span
                            className="mt-0.5 inline-flex h-7 w-7 shrink-0 items-center justify-center rounded-[7px]"
                            style={{
                              background: "var(--bg-card-subtle)",
                              border: "1px solid var(--border-hairline)",
                            }}
                          >
                            <Icon aria-hidden="true" className="h-3.5 w-3.5" />
                          </span>
                          <div className="min-w-0">
                            <p className="text-[13px] font-semibold">
                              {entry.kind === "deposit"
                                ? "Shield"
                                : entry.kind === "withdraw"
                                  ? "Unshield"
                                  : "Private send"}
                            </p>
                            <p
                              className="text-[11.5px] tabular-nums"
                              style={{ color: "var(--text-secondary)" }}
                            >
                              {new Date(entry.timestamp).toLocaleString()}
                              {entry.blockNumber !== null
                                ? ` · Block ${entry.blockNumber.toLocaleString()}`
                                : ""}
                              {entry.txHash
                                ? ` · ${shortShieldedAddress(entry.txHash)}`
                                : ""}
                            </p>
                          </div>
                        </div>

                        <div className="flex items-center gap-3">
                          <StatusPill
                            tone={tone}
                            icon={
                              tone === "green" ? (
                                <CheckCircle2 aria-hidden="true" className="h-3 w-3" />
                              ) : (
                                <Clock aria-hidden="true" className="h-3 w-3" />
                              )
                            }
                          >
                            {entry.status === "poi_standby"
                              ? "POI standby"
                              : entry.status === "confirmed"
                                ? "Confirmed"
                                : entry.status === "pending"
                                  ? "Pending"
                                  : entry.status === "failed"
                                    ? "Failed"
                                    : entry.status}
                          </StatusPill>
                          <span className="text-[13.5px] font-semibold tabular-nums">
                            {formatShieldedUnits(
                              entry.amountUnits,
                              entry.decimals,
                              entry.symbol
                            )}
                          </span>
                        </div>
                      </li>
                    );
                  })}
                </ul>
              )}
            </section>
          )}
          {/* Tab Panel: Verified Private Swaps (Phase 3B) */}
          {subTab === "swaps" && (
            <div
              role="tabpanel"
              id="shielded-panel-swaps"
              aria-labelledby="shielded-tab-swaps"
            >
              <ShieldedPrivateSwapPanel
                chains={chainsData?.chains ?? []}
                activeChainId={networkKeyToChainId(status.network)}
                transportMode={status.transportMode}
                onlineAllowed={onlineAllowed}
                sidecarVerified={status.sidecarVerified}
                canSend={Boolean(status.opened?.canSend)}
                onAnnounce={onAnnounce}
              />
            </div>
          )}

          {/* Tab Panel: 1-Click Fund Private AI (Phase 3B) */}
          {subTab === "fundAi" && (
            <div
              role="tabpanel"
              id="shielded-panel-fundAi"
              aria-labelledby="shielded-tab-fundAi"
            >
              <ShieldedFundAiPanel
                chains={chainsData?.chains ?? []}
                activeChainId={networkKeyToChainId(status.network)}
                transportMode={status.transportMode}
                onlineAllowed={onlineAllowed}
                sidecarVerified={status.sidecarVerified}
                canSend={Boolean(status.opened?.canSend)}
                onCopyAddress={(addr, label) =>
                  void handleCopyWithAutoClear(addr, label, false)
                }
                onAnnounce={onAnnounce}
              />
            </div>
          )}

          {/* Tab Panel: Ephemeral Vaults (0zk-only sweep) & Live Privacy Self-Audit (Phase 4C) */}
          {subTab === "vaultsAudit" && (
            <div
              role="tabpanel"
              id="shielded-panel-vaultsAudit"
              aria-labelledby="shielded-tab-vaultsAudit"
            >
              <ShieldedVaultAuditPanel
                ownPrivateAddress={status.opened?.privateAddress ?? null}
                onlineAllowed={onlineAllowed}
                canSend={Boolean(status.opened?.canSend)}
                onCopyAddress={(addr, label) =>
                  void handleCopyWithAutoClear(addr, label, false)
                }
                onAnnounce={onAnnounce}
              />
            </div>
          )}
        </>
      )}

      {/* Import Existing Wallet Modal */}
      <Modal
        open={importOpen}
        onClose={() => !importBusy && setImportOpen(false)}
        title="Add existing shielded wallet"
        subtitle="Validated locally before saving to your Windows DPAPI vault."
      >
        <form onSubmit={(e) => void handleImportSubmit(e)} className="space-y-4" noValidate>
          <SegmentedControl<"phrase" | "viewingKey">
            ariaLabel="Import credential type"
            value={importKind}
            onChange={(next) => {
              setImportKind(next);
              setImportSecret("");
              setImportError(null);
            }}
            options={[
              { value: "phrase", label: "Recovery phrase" },
              { value: "viewingKey", label: "Viewing key (read-only)" },
            ]}
          />

          <div className="space-y-1.5">
            <label htmlFor={importInputId} className="block text-[12.5px] font-medium">
              {importKind === "phrase" ? "12-word recovery phrase" : "Viewing key"}
            </label>
            <input
              id={importInputId}
              type="password"
              autoComplete="off"
              data-autofocus="true"
              value={importSecret}
              onChange={(e) => {
                setImportSecret(e.target.value);
                if (importError) setImportError(null);
              }}
              aria-invalid={importError ? "true" : undefined}
              aria-describedby={importError ? importErrorId : undefined}
              placeholder={importKind === "phrase" ? "word1 word2 …" : "0zk…"}
              className="cloak-input font-mono-cloak w-full"
            />
            {importError && (
              <p
                id={importErrorId}
                role="alert"
                className="text-[12px]"
                style={{ color: "var(--status-red)" }}
              >
                {importError}
              </p>
            )}
          </div>

          <div className="flex justify-end gap-2">
            <button
              type="button"
              className="cloak-btn-secondary"
              disabled={importBusy}
              onClick={() => setImportOpen(false)}
            >
              Cancel
            </button>
            <button type="submit" className="cloak-btn-primary" disabled={importBusy}>
              {importBusy ? "Validating…" : "Add wallet"}
            </button>
          </div>
        </form>
      </Modal>

      {/* Forget Confirmation Modal */}
      <Modal
        open={forgetOpen}
        onClose={() => setForgetOpen(false)}
        title="Forget this shielded wallet?"
        subtitle="Removes local chain state files and the DPAPI vault entry from this PC."
        maxWidth="max-w-md"
      >
        <div className="space-y-4 text-[13px]">
          <p style={{ color: "var(--text-secondary)" }}>
            You will need your 12-word recovery phrase or viewing key to restore this
            wallet later. Funds on Ethereum are unaffected.
          </p>
          <div className="flex justify-end gap-2">
            <button
              type="button"
              className="cloak-btn-secondary"
              onClick={() => setForgetOpen(false)}
            >
              Cancel
            </button>
            <button
              type="button"
              className="cloak-btn-danger"
              onClick={() => void handleForgetWallet()}
            >
              Forget wallet
            </button>
          </div>
        </div>
      </Modal>

      {/* Redacted-by-Default Export Modal */}
      <Modal
        open={exportOpen}
        onClose={() => !exportBusy && setExportOpen(false)}
        title="Export activity"
        subtitle="Redacted by default — sensitive addresses, tx hashes, and memos are masked."
        maxWidth="max-w-md"
      >
        <div className="space-y-4">
          <SegmentedControl<"csv" | "json">
            ariaLabel="Export format"
            value={exportFormat}
            onChange={setExportFormat}
            options={[
              { value: "csv", label: "CSV spreadsheet" },
              { value: "json", label: "JSON receipt" },
            ]}
          />

          <div
            className="rounded-[8px] p-3 text-[12px] space-y-1.5"
            style={{
              background: "var(--bg-card-subtle)",
              border: "1px solid var(--border-hairline)",
              color: "var(--text-secondary)",
            }}
          >
            <p className="font-medium" style={{ color: "var(--text-primary)" }}>
              Spreadsheet safety &amp; privacy
            </p>
            <p>
              Cells beginning with <code className="font-mono-cloak">=</code>,{" "}
              <code className="font-mono-cloak">+</code>,{" "}
              <code className="font-mono-cloak">-</code>, or{" "}
              <code className="font-mono-cloak">@</code> are neutralized automatically so
              opening in Excel cannot execute formulas.
            </p>
          </div>

          <label className="flex items-start gap-2.5 text-[12.5px] cursor-pointer">
            <input
              type="checkbox"
              className="mt-0.5"
              checked={includeUnredacted}
              onChange={(e) => setIncludeUnredacted(e.target.checked)}
            />
            <span>
              Include full addresses, transaction hashes, and memos (unredacted)
            </span>
          </label>

          <div className="flex justify-end gap-2 pt-1">
            <button
              type="button"
              className="cloak-btn-secondary"
              disabled={exportBusy}
              onClick={() => setExportOpen(false)}
            >
              Cancel
            </button>
            <button
              type="button"
              className="cloak-btn-primary inline-flex items-center gap-1.5"
              disabled={exportBusy}
              onClick={() => void handleExportActivity()}
            >
              <Download aria-hidden="true" className="h-3.5 w-3.5" />
              <span>
                {exportBusy
                  ? "Saving…"
                  : includeUnredacted
                    ? `Export unredacted ${exportFormat.toUpperCase()}`
                    : `Export redacted ${exportFormat.toUpperCase()}`}
              </span>
            </button>
          </div>
        </div>
      </Modal>

      {/* Shield / Send / Unshield Action Modal */}
      {actionModal && status.opened && (
        <ShieldedWalletActionModal
          open={true}
          kind={actionModal.kind}
          network={status.network}
          transportMode={status.transportMode}
          opened={status.opened}
          snapshot={status.snapshot}
          buckets={poolStats?.buckets ?? []}
          recentActivity={activityData?.entries ?? []}
          notes={notesData?.notes ?? []}
          initialAmount={actionModal.initialAmount}
          onClose={() => setActionModal(null)}
          onCompleted={(nextSnapshot) => {
            setStatus((prev) => (prev ? { ...prev, snapshot: nextSnapshot } : prev));
            void refreshPhase2();
          }}
          onAnnounce={onAnnounce}
        />
      )}

      {/* UTXOs & Locked Notes Drawer */}
      <ShieldedNotesDrawer
        open={notesDrawerOpen}
        data={notesData}
        loading={loadingPhase2}
        onRefresh={() => void refreshPhase2()}
        onClose={() => setNotesDrawerOpen(false)}
      />
    </div>
  );
}

function PhraseGrid({ words }: { words: string[] }) {
  return (
    <ol
      aria-label="Recovery phrase words"
      className="grid grid-cols-2 sm:grid-cols-3 gap-2 rounded-[8px] p-3"
      style={{
        background: "var(--bg-card-subtle)",
        border: "1px solid var(--border-hairline)",
      }}
    >
      {words.map((word, idx) => (
        <li
          key={`${idx}-${word}`}
          className="flex items-center gap-2 rounded-[6px] px-2.5 py-1.5"
          style={{
            background: "var(--bg-card)",
            border: "1px solid var(--border-hairline)",
          }}
        >
          <span
            className="w-5 text-right text-[11px] tabular-nums"
            style={{ color: "var(--text-muted)" }}
          >
            {idx + 1}
          </span>
          <span className="font-mono-cloak text-[12.5px] font-medium">{word}</span>
        </li>
      ))}
    </ol>
  );
}

function AddressRow({
  label,
  address,
  onCopy,
}: {
  label: string;
  address: string;
  onCopy: () => void;
}) {
  return (
    <div
      className="flex items-center justify-between gap-3 rounded-[7px] px-3 py-2"
      style={{
        background: "var(--bg-card-subtle)",
        border: "1px solid var(--border-hairline)",
      }}
    >
      <div className="min-w-0">
        <p className="text-[11.5px]" style={{ color: "var(--text-secondary)" }}>
          {label}
        </p>
        <code className="font-mono-cloak text-[12.5px]" title={address}>
          {shortShieldedAddress(address)}
        </code>
      </div>
      <button
        type="button"
        aria-label={`Copy ${label} address`}
        className="cloak-btn-secondary inline-flex items-center gap-1.5 shrink-0"
        onClick={onCopy}
      >
        <Copy aria-hidden="true" className="h-3.5 w-3.5" />
        <span>Copy</span>
      </button>
    </div>
  );
}

export default ShieldedWalletView;
