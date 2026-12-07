import { useCallback, useEffect, useId, useMemo, useRef, useState } from "react";
import {
  AlertTriangle, ArrowDownLeft, ArrowLeftRight, ArrowUpRight, BarChart3, Clock, Copy, Download,
  Eye, EyeOff, History, Info, KeyRound, Layers, Loader2, Lock, RefreshCw, Send, ShieldAlert,
  ShieldCheck, Sparkles, Trash2, Vault,
} from "lucide-react";
import { HoldToConfirmButton, Modal, SegmentedControl, StatusPill } from "../components/Controls";
import { AlertBanner, ConfirmActionBar, FormRow, ProgressBar, SectionCard, SubtlePanel, TechnicalErrorBanner } from "../components/primitives";
import { ShieldedWalletActionModal } from "../components/ShieldedWalletActionModal";
import { ShieldedNotesDrawer } from "../components/ShieldedNotesDrawer";
import { ShieldedPrivateSwapPanel } from "../components/ShieldedPrivateSwapPanel";
import { ShieldedFundAiPanel } from "../components/ShieldedFundAiPanel";
import { ShieldedHardwareCustodyCard } from "../components/ShieldedHardwareCustodyCard";
import { ShieldedVaultAuditPanel } from "../components/ShieldedVaultAuditPanel";
import type {
  ActivityHistoryResponseDto, NotesAndUtxosResponseDto, PoolStatsResponseDto, ShieldedActionKind,
  ShieldedWalletNetwork, ShieldedWalletStatusDto, SupportedChainsResponseDto,
} from "../types/shieldedWallet";
import {
  FALLBACK_SHIELDED_CHAINS, chainIdToNetworkKey, formatShieldedEntry, formatShieldedUnits,
  networkKeyToChainId, railBadgeLabel, shortShieldedAddress,
} from "../lib/shieldedWallet";
import { shieldedWalletIpc } from "../lib/shieldedWalletIpc";
import { errText } from "../lib/format";
import { useTauriEvent } from "../lib/hooks";

type SubTab = "overview" | "swaps" | "fundAi" | "vaultsAudit" | "pool" | "activity";
type ActiveModal = null | "import" | "forget" | "export";

const SUB_TABS: Array<{ id: SubTab; label: string; icon: typeof ShieldCheck }> = [
  { id: "overview", label: "Overview", icon: ShieldCheck },
  { id: "swaps", label: "Private Swaps", icon: ArrowLeftRight },
  { id: "fundAi", label: "Fund Private AI", icon: Sparkles },
  { id: "vaultsAudit", label: "Vaults & Audit", icon: Vault },
  { id: "pool", label: "Pool", icon: BarChart3 },
  { id: "activity", label: "Activity", icon: History },
];
const TRANSPORT_BADGE = {
  tor: null,
  directDegraded: { tone: "amber" as const, label: "Direct · Degraded", Icon: ShieldAlert },
  torRequiredUnavailable: { tone: "red" as const, label: "Tor required", Icon: AlertTriangle },
  offline: { tone: "neutral" as const, label: "Offline · Local Only", Icon: Lock },
} as const;
const ACTIVITY_FILTERS = [["all", "All"], ["deposit", "Shielded"], ["send", "Private sends"], ["withdraw", "Unshielded"]] as const;
const ENTRY_STATUS_LABEL: Record<string, string> = { poi_standby: "POI standby", confirmed: "Confirmed", pending: "Pending", failed: "Failed" };

function PhraseGrid({ words }: { words: string[] }) {
  return (
    <ol aria-label="Recovery phrase words" className="grid grid-cols-2 sm:grid-cols-3 gap-2 rounded-[8px] bg-subtle border border-hairline p-3">
      {words.map((word, idx) => (
        <li key={`${idx}-${word}`} className="flex items-center gap-2 rounded-[6px] bg-card border border-hairline px-2.5 py-1.5">
          <span className="w-5 text-right text-[11px] tabular-nums text-muted">{idx + 1}</span>
          <span className="font-mono-cloak text-[12.5px] font-medium">{word}</span>
        </li>
      ))}
    </ol>
  );
}
function AddressRow({ label, address, onCopy }: { label: string; address: string; onCopy: () => void }) {
  return (
    <div className="flex items-center justify-between gap-3 rounded-[7px] bg-subtle border border-hairline px-3 py-2">
      <div className="min-w-0">
        <p className="text-[11.5px] text-sec">{label}</p>
        <code className="font-mono-cloak text-[12.5px]" title={address}>{shortShieldedAddress(address)}</code>
      </div>
      <button type="button" aria-label={`Copy ${label} address`} className="cloak-btn-secondary inline-flex items-center gap-1.5 shrink-0" onClick={onCopy}>
        <Copy aria-hidden="true" className="h-3.5 w-3.5" /><span>Copy</span>
      </button>
    </div>
  );
}

export function ShieldedWalletView({ onOpenPrivateCloud, onOpenGeneral, onAnnounce }: {
  onOpenPrivateCloud: () => void; onOpenGeneral: () => void; onAnnounce: (msg: string) => void;
}) {
  const [status, setStatus] = useState<ShieldedWalletStatusDto | null>(null);
  const [phase2, setPhase2] = useState<{
    pool: PoolStatsResponseDto | null; notes: NotesAndUtxosResponseDto | null;
    activity: ActivityHistoryResponseDto | null; chains: SupportedChainsResponseDto | null;
  }>({ pool: null, notes: null, activity: null, chains: null });
  const [subTab, setSubTab] = useState<SubTab>("overview");
  const [syncing, setSyncing] = useState(false);
  const [syncProgress, setSyncProgress] = useState<{ block: number; target: number } | null>(null);
  const [loadingPhase2, setLoadingPhase2] = useState(false);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);
  const [notesDrawerOpen, setNotesDrawerOpen] = useState(false);
  const [actionModal, setActionModal] = useState<{ kind: ShieldedActionKind; initialAmount?: string } | null>(null);
  const [modal, setModal] = useState<ActiveModal>(null);
  const [create, setCreate] = useState<{ active: boolean; phrase: string | null; confirmed: boolean }>({ active: false, phrase: null, confirmed: false });
  const [imp, setImp] = useState<{ kind: "phrase" | "viewingKey"; secret: string; busy: boolean; error: string | null }>({ kind: "phrase", secret: "", busy: false, error: null });
  const [revealedPhrase, setRevealedPhrase] = useState<string | null>(null);
  const [phraseBusy, setPhraseBusy] = useState(false);
  const [activityFilter, setActivityFilter] = useState<"all" | "deposit" | "send" | "withdraw">("all");
  const [exp, setExp] = useState<{ format: "csv" | "json"; unredacted: boolean; busy: boolean }>({ format: "csv", unredacted: false, busy: false });
  const tabRefs = useRef<Array<HTMLButtonElement | null>>([]);
  const importInputId = useId(), importErrorId = useId();

  const refreshPhase2 = useCallback(async () => {
    setLoadingPhase2(true);
    try {
      const [pool, notes, activity, chains] = await Promise.all([
        shieldedWalletIpc.poolStats().catch(() => null), shieldedWalletIpc.notesAndUtxos().catch(() => null),
        shieldedWalletIpc.activityHistory().catch(() => null), shieldedWalletIpc.supportedChains().catch(() => null),
      ]);
      setPhase2((prev) => ({ pool: pool ?? prev.pool, notes: notes ?? prev.notes, activity: activity ?? prev.activity, chains: chains ?? prev.chains }));
    } finally { setLoadingPhase2(false); }
  }, []);

  const refreshStatus = useCallback(async () => {
    try {
      setErrorMsg(null);
      let next = await shieldedWalletIpc.status();
      if (next.hasWallet && !next.isOpen && next.sidecarVerified) {
        try { next = await shieldedWalletIpc.open(); } catch (e) { setErrorMsg(errText(e)); }
      }
      setStatus(next);
      if (next.hasWallet && next.isOpen) void refreshPhase2();
    } catch (err) { setErrorMsg(errText(err)); }
  }, [refreshPhase2]);

  useEffect(() => {
    void refreshStatus();
    return () => { setRevealedPhrase(null); void shieldedWalletIpc.clearClipboard().catch(() => {}); };
  }, [refreshStatus]);
  useTauriEvent(shieldedWalletIpc.onProgress, (evt) => { if (evt.kind === "block") setSyncProgress({ block: evt.block, target: evt.target }); });

  const handleSelectNetwork = async (network: ShieldedWalletNetwork) => {
    setRevealedPhrase(null); setErrorMsg(null);
    try {
      let next = await shieldedWalletIpc.setNetwork(network);
      setStatus(next);
      if (next.hasWallet && next.sidecarVerified) {
        try { next = await shieldedWalletIpc.open(); } catch (e) { setErrorMsg(errText(e)); }
        setStatus(next);
        if (next.isOpen) void refreshPhase2();
      }
      onAnnounce(`Shielded Wallet network switched to ${network}`);
    } catch (err) { setErrorMsg(errText(err)); }
  };

  const handleSync = async () => {
    if (syncing) return;
    setSyncing(true); setSyncProgress(null); setErrorMsg(null);
    try { setStatus(await shieldedWalletIpc.sync()); await refreshPhase2(); onAnnounce("Shielded Wallet synced"); }
    catch (err) { setErrorMsg(errText(err)); }
    finally { setSyncing(false); setSyncProgress(null); }
  };
  const handleCancelSync = async () => {
    await shieldedWalletIpc.close().catch(() => {});
    setSyncing(false); setSyncProgress(null); onAnnounce("Stopped wallet sync"); void refreshStatus();
  };
  const handleStartCreate = async () => {
    setCreate({ active: true, phrase: null, confirmed: false }); setErrorMsg(null);
    try { setCreate({ active: true, phrase: await shieldedWalletIpc.newPhrase(), confirmed: false }); }
    catch (err) { setErrorMsg(errText(err)); setCreate({ active: false, phrase: null, confirmed: false }); }
  };
  const handleFinishCreate = async () => {
    if (!create.phrase || !create.confirmed) return;
    setErrorMsg(null);
    try {
      const next = await shieldedWalletIpc.create(create.phrase);
      setCreate({ active: false, phrase: null, confirmed: false }); setStatus(next);
      if (next.isOpen) void refreshPhase2();
      onAnnounce("Shielded wallet saved to local Windows vault");
    } catch (err) { setErrorMsg(errText(err)); }
  };
  const handleImportSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (imp.busy) return;
    if (!imp.secret.trim()) return setImp((p) => ({ ...p, error: p.kind === "phrase" ? "Enter your 12-word recovery phrase." : "Enter your viewing key." }));
    setImp((p) => ({ ...p, busy: true, error: null }));
    try {
      const next = await shieldedWalletIpc.importSecret(imp.kind, imp.secret);
      setImp({ kind: imp.kind, secret: "", busy: false, error: null }); setModal(null); setStatus(next);
      if (next.isOpen) void refreshPhase2();
      onAnnounce("Shielded wallet imported");
    } catch (err) { setImp((p) => ({ ...p, busy: false, error: errText(err) })); }
  };
  const handleRevealPhrase = async () => {
    if (revealedPhrase) return setRevealedPhrase(null);
    setPhraseBusy(true); setErrorMsg(null);
    try { setRevealedPhrase(await shieldedWalletIpc.revealPhrase()); } catch (err) { setErrorMsg(errText(err)); }
    finally { setPhraseBusy(false); }
  };
  const handleCopyWithAutoClear = async (value: string, label: string, sensitive: boolean) => {
    try { onAnnounce(`${label} copied (auto-clears in ${await shieldedWalletIpc.copySecret(value, sensitive)}s)`); }
    catch (err) { onAnnounce(errText(err)); }
  };
  const handleForgetWallet = async () => {
    setModal(null); setRevealedPhrase(null);
    try {
      setStatus(await shieldedWalletIpc.forget());
      setPhase2((p) => ({ ...p, pool: null, notes: null, activity: null }));
      onAnnounce("Shielded wallet removed from this PC");
    } catch (err) { setErrorMsg(errText(err)); }
  };
  const handleExportActivity = async () => {
    setExp((p) => ({ ...p, busy: true }));
    try {
      if (await shieldedWalletIpc.exportActivity(exp.format, exp.unredacted, phase2.activity?.entries ?? [])) {
        setModal(null); setExp((p) => ({ ...p, unredacted: false }));
        onAnnounce(`Saved ${exp.unredacted ? "unredacted" : "redacted"} ${exp.format.toUpperCase()} export`);
      }
    } catch (err) { setErrorMsg(errText(err)); }
    finally { setExp((p) => ({ ...p, busy: false })); }
  };
  const handleTabKeyDown = (index: number, e: React.KeyboardEvent) => {
    const next = e.key === "ArrowRight" ? (index + 1) % SUB_TABS.length : e.key === "ArrowLeft" ? (index - 1 + SUB_TABS.length) % SUB_TABS.length
      : e.key === "Home" ? 0 : e.key === "End" ? SUB_TABS.length - 1 : -1;
    if (next < 0) return;
    e.preventDefault(); setSubTab(SUB_TABS[next].id); tabRefs.current[next]?.focus();
  };

  const lockedNotesCount = useMemo(() => (phase2.notes?.notes ?? []).filter((n) => n.lockState !== "spendable").length, [phase2.notes]);
  const filteredActivity = useMemo(() => {
    const all = phase2.activity?.entries ?? [];
    return activityFilter === "all" ? all : all.filter((e) => e.kind === activityFilter);
  }, [phase2.activity, activityFilter]);
  const maxBucketEvents = useMemo(() => Math.max(1, ...(phase2.pool?.buckets ?? []).map((b) => b.depositCount + b.withdrawCount)), [phase2.pool]);

  if (!status) {
    return <div role="status" className="mx-auto flex max-w-[880px] items-center gap-2 py-12 text-[13px] text-sec"><Loader2 aria-hidden="true" className="h-4 w-4 animate-spin" /><span>Loading Shielded Wallet…</span></div>;
  }

  const chains = phase2.chains?.chains ?? FALLBACK_SHIELDED_CHAINS;
  const nativeChains = chains.filter((c) => c.hasNativeRailgunPool);
  const bridgeChains = chains.filter((c) => !c.hasNativeRailgunPool);
  const onlineAllowed = status.transportMode === "tor" || status.transportMode === "directDegraded";
  const badge = TRANSPORT_BADGE[status.transportMode] === undefined ? TRANSPORT_BADGE.offline : TRANSPORT_BADGE[status.transportMode];
  const TransportIcon = badge?.Icon ?? null;
  const activeChainId = networkKeyToChainId(status.network);

  return (
    <div className="mx-auto max-w-[880px] space-y-5 pb-10">
      <header className="flex flex-wrap items-start justify-between gap-3">
        <div className="space-y-1">
          <div className="flex flex-wrap items-center gap-2">
            <h1 className="text-[22px] font-semibold tracking-tight">Shielded Wallet</h1>
            <StatusPill tone="neutral">Dev preview</StatusPill>
            {status.network === "testChain" && <StatusPill tone="amber">Test funds</StatusPill>}
          </div>
          <p className="text-[12.5px] text-sec">{status.transportMode === "tor" ? "Private shielded balances routed through Tor." : "Private shielded balances stored locally."}</p>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          {badge && TransportIcon && <StatusPill tone={badge.tone} icon={<TransportIcon aria-hidden="true" className="h-3 w-3" />}>{badge.label}</StatusPill>}
          {status.hasWallet && (syncing ? (
            <button type="button" className="cloak-btn-secondary" onClick={() => void handleCancelSync()}>Cancel sync</button>
          ) : (
            <button type="button" className="cloak-btn-primary inline-flex items-center gap-1.5" disabled={!onlineAllowed || !status.sidecarVerified} onClick={() => void handleSync()}>
              <RefreshCw aria-hidden="true" className="h-3.5 w-3.5" /><span>Sync</span>
            </button>
          ))}
        </div>
      </header>

      {status.transportMode === "directDegraded" && (
        <AlertBanner tone="warn" role="status" icon={<ShieldAlert aria-hidden="true" className="h-4 w-4" />} title="Running without Tor (degraded metadata privacy)"
          actions={<button type="button" className="cloak-btn-secondary" onClick={onOpenPrivateCloud}>Start Tor in Private Cloud</button>}>
          <p className="text-sec">Allowlisted RPC and POI endpoints can see your IP address while Tor is off.</p>
        </AlertBanner>
      )}
      {status.transportMode === "torRequiredUnavailable" && (
        <AlertBanner tone="err" role="alert" icon={<AlertTriangle aria-hidden="true" className="h-4 w-4" />} title="Network blocked until Tor is running"
          actions={<button type="button" className="cloak-btn-secondary" onClick={onOpenPrivateCloud}>Open Private Cloud</button>}>
          <p className="text-sec">Your security profile requires Tor SOCKS5 routing before Shielded Wallet can connect.</p>
        </AlertBanner>
      )}
      {status.transportMode === "offline" && (
        <AlertBanner tone="neutral" icon={<Lock aria-hidden="true" className="h-4 w-4" />}
          actions={<button type="button" className="cloak-btn-secondary" onClick={onOpenGeneral}>Allowed connections…</button>}>
          <p className="text-sec">Allowed connections is set to <strong>Local PC only</strong>. Network actions are hard-blocked; saved balances stay readable offline.</p>
        </AlertBanner>
      )}
      {!status.sidecarVerified && status.sidecarMessage && (
        <AlertBanner tone="warn" role="alert" title="Engine binary not staged or SHA-256 unverified"><p className="text-sec">{status.sidecarMessage}</p></AlertBanner>
      )}
      <TechnicalErrorBanner error={errorMsg} />

      <section className="cloak-card p-4 space-y-3" aria-label="Multi-chain network switcher">
        <div>
          <p className="text-[13px] font-semibold">Network &amp; Multi-Chain Rails</p>
          <p className="text-[12px] tabular-nums text-sec">
            {syncing && syncProgress ? `Syncing block ${syncProgress.block.toLocaleString()} of ${syncProgress.target.toLocaleString()}…`
              : syncing ? "Syncing shielded Merkle tree…"
              : status.snapshot ? `Block ${status.snapshot.block.toLocaleString()}${status.savedAt ? ` · Saved ${new Date(status.savedAt).toLocaleTimeString()}` : ""}`
              : "Not synced yet"}
          </p>
        </div>
        <div role="radiogroup" aria-label="Shielded Wallet chain" className="flex flex-wrap items-center gap-1.5">
          {nativeChains.map((chain) => {
            const netKey = chainIdToNetworkKey(chain.chainId), selected = status.network === netKey;
            return (
              <button key={chain.chainId} type="button" role="radio" aria-checked={selected} onClick={() => void handleSelectNetwork(netKey)}
                className={`inline-flex items-center gap-1.5 rounded-[7px] px-2.5 py-1.5 text-[12px] font-medium cursor-pointer transition-colors duration-150 ${selected ? "bg-cta text-cta-text" : "bg-subtle border border-hairline text-ink"}`}>
                <span>{chain.name}</span>
                <span className={`rounded px-1 py-0.5 text-[10px] font-semibold ${selected ? "bg-white/20 text-cta-text" : "bg-ok-bg text-ok"}`}>RAILGUN</span>
              </button>
            );
          })}
          <button type="button" role="radio" aria-checked={status.network === "testChain"} onClick={() => void handleSelectNetwork("testChain")}
            className={`inline-flex items-center gap-1 rounded-[7px] px-2.5 py-1.5 text-[12px] font-medium cursor-pointer transition-colors duration-150 ${status.network === "testChain" ? "bg-cta text-cta-text" : "bg-subtle border border-hairline text-sec"}`}>
            <span>Test chain</span>
          </button>
        </div>
        {bridgeChains.length > 0 && (
          <div className="flex flex-wrap items-center gap-1.5 text-[11.5px] text-sec">
            <span>Bridge &amp; Private AI destinations:</span>
            {bridgeChains.map((chain) => {
              const railTags = chain.availableRails.filter((r) => r !== "direct").slice(0, 2).map(railBadgeLabel);
              return (
                <span key={chain.chainId} className="inline-flex items-center gap-1 rounded-[6px] bg-subtle border border-hairline px-2 py-0.5 text-[11px]">
                  <strong className="text-ink">{chain.name}</strong>{railTags.length > 0 && <span>({railTags.join(" · ")})</span>}
                </span>
              );
            })}
          </div>
        )}
      </section>

      {!status.hasWallet ? (
        create.active ? (
          <SectionCard title="Back up your 12-word recovery phrase" subtitle="Write these words down offline. Anyone who has them can spend from this wallet, and Regents Cloak cannot recover them." className="p-5 space-y-4">
            {create.phrase ? (
              <>
                <PhraseGrid words={create.phrase.split(" ")} />
                <div className="flex flex-wrap items-center justify-between gap-3">
                  <label className="inline-flex items-center gap-2 text-[13px] cursor-pointer">
                    <input type="checkbox" checked={create.confirmed} onChange={(e) => setCreate((p) => ({ ...p, confirmed: e.target.checked }))} />
                    <span>I wrote these 12 words down safely</span>
                  </label>
                  <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5" onClick={() => void handleCopyWithAutoClear(create.phrase!, "Recovery phrase", true)}>
                    <Copy aria-hidden="true" className="h-3.5 w-3.5" /><span>Copy (clears in 30s)</span>
                  </button>
                </div>
                <ConfirmActionBar confirmLabel="Save to local vault" disabled={!create.confirmed}
                  onCancel={() => setCreate({ active: false, phrase: null, confirmed: false })} onConfirm={() => void handleFinishCreate()} />
              </>
            ) : (
              <div role="status" className="flex items-center gap-2 py-6 text-[13px] text-sec"><Loader2 aria-hidden="true" className="h-4 w-4 animate-spin" /><span>Generating recovery phrase inside isolated engine…</span></div>
            )}
          </SectionCard>
        ) : (
          <div className="space-y-4">
            <section className="cloak-card p-8 text-center space-y-4">
              <div className="mx-auto inline-flex h-12 w-12 items-center justify-center rounded-[12px] bg-subtle border border-hairline"><Lock aria-hidden="true" className="h-6 w-6" /></div>
              <div className="mx-auto max-w-md space-y-1.5">
                <h2 className="text-[16px] font-semibold tracking-tight">Hold and send USDC and ETH privately on Ethereum</h2>
                <p className="text-[13px] text-sec">Keys stay sealed to your Windows account with DPAPI and never leave this PC.</p>
              </div>
              <div className="flex flex-wrap items-center justify-center gap-2.5 pt-1">
                <button type="button" className="cloak-btn-primary" disabled={!status.sidecarVerified} onClick={() => void handleStartCreate()}>Create wallet</button>
                <button type="button" className="cloak-btn-secondary" disabled={!status.sidecarVerified} onClick={() => { setImp((p) => ({ ...p, error: null })); setModal("import"); }}>Add existing</button>
              </div>
            </section>
            <ShieldedHardwareCustodyCard hasWallet={false} sidecarVerified={status.sidecarVerified}
              onCopyText={(val, label, sensitive) => void handleCopyWithAutoClear(val, label, sensitive)}
              onDerived={() => void refreshStatus()} onAnnounce={onAnnounce} />
          </div>
        )
      ) : (
        <>
          <SectionCard title="Private balance" subtitle="Spendable shielded balance vs. funds awaiting Private Proof of Innocence"
            badge={status.opened && !status.opened.canSend ? <StatusPill tone="neutral">View only</StatusPill> : undefined}
            actions={
              <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5" onClick={() => setNotesDrawerOpen(true)}>
                <Layers aria-hidden="true" className="h-3.5 w-3.5" /><span>UTXOs &amp; Locked Notes</span>
                {lockedNotesCount > 0 && <span className="rounded-full bg-warn-bg px-1.5 py-0.5 text-[10.5px] font-semibold tabular-nums text-warn">{lockedNotesCount} locked</span>}
              </button>
            } className="p-5 space-y-4">
            {status.snapshot && status.snapshot.private.length > 0 ? (
              <div className="grid gap-3 sm:grid-cols-2">
                {status.snapshot.private.map((bal, idx) => (
                  <div key={bal.token} className={`rounded-[8px] border border-hairline p-3.5 space-y-1.5 ${idx === 0 ? "bg-subtle" : "bg-card"}`}>
                    <p className="text-[11.5px] font-medium text-sec">{bal.symbol} · Spendable</p>
                    <p className="text-[20px] font-semibold tracking-tight tabular-nums">{formatShieldedUnits(bal.available, bal.decimals, bal.symbol)}</p>
                    {bal.pending !== "0" && (
                      <div className="flex flex-wrap items-center gap-2 pt-1 text-[12px]">
                        <StatusPill tone="amber" icon={<Clock aria-hidden="true" className="h-3 w-3" />}>POI pending</StatusPill>
                        <span className="tabular-nums text-sec">+{formatShieldedUnits(bal.pending, bal.decimals, bal.symbol)}</span>
                      </div>
                    )}
                  </div>
                ))}
              </div>
            ) : <p className="text-[13px] text-sec">Sync to load private balances on this network.</p>}
            {status.opened?.canSend && (
              <div className="flex flex-wrap items-center gap-2 pt-1">
                {([["deposit", "Shield", ArrowDownLeft, true], ["send", "Private send", Send, false], ["withdraw", "Unshield", ArrowUpRight, false]] as const).map(([kind, label, Icon, primary]) => (
                  <button key={kind} type="button" className={`${primary ? "cloak-btn-primary" : "cloak-btn-secondary"} inline-flex items-center gap-1.5`} disabled={!onlineAllowed} onClick={() => setActionModal({ kind })}>
                    <Icon aria-hidden="true" className="h-3.5 w-3.5" /><span>{label}</span>
                  </button>
                ))}
                {status.network === "testChain" && (
                  <button type="button" className="cloak-btn-secondary ml-auto" disabled={!onlineAllowed}
                    onClick={async () => { try { setStatus(await shieldedWalletIpc.faucet()); onAnnounce("Added test funds"); } catch (err) { setErrorMsg(errText(err)); } }}>
                    Add test funds
                  </button>
                )}
              </div>
            )}
          </SectionCard>

          <div role="tablist" aria-label="Shielded Wallet sections" className="flex max-w-full overflow-x-auto items-center gap-1 rounded-[8px] bg-subtle border border-hairline p-1">
            {SUB_TABS.map((tab, idx) => {
              const Icon = tab.icon, active = subTab === tab.id;
              return (
                <button key={tab.id} ref={(el) => { tabRefs.current[idx] = el; }} type="button" role="tab" id={`shielded-tab-${tab.id}`}
                  aria-selected={active} aria-controls={`shielded-panel-${tab.id}`} tabIndex={active ? 0 : -1}
                  onKeyDown={(e) => handleTabKeyDown(idx, e)} onClick={() => setSubTab(tab.id)}
                  className={`inline-flex shrink-0 whitespace-nowrap items-center gap-1.5 rounded-[6px] px-3 py-1.5 text-[12.5px] font-medium cursor-pointer transition-colors duration-150 ${active ? "bg-cta text-cta-text" : "bg-transparent text-sec"}`}>
                  <Icon aria-hidden="true" className="h-3.5 w-3.5" /><span>{tab.label}</span>
                </button>
              );
            })}
          </div>

          {subTab === "overview" && (
            <div role="tabpanel" id="shielded-panel-overview" aria-labelledby="shielded-tab-overview" className="space-y-4">
              {status.opened?.canSend && status.snapshot && status.snapshot.public.length > 0 && (
                <SectionCard title="Public funding balances">
                  <div className="flex flex-wrap gap-3">
                    {status.snapshot.public.map((pub) => <div key={pub.token ?? "ETH"} className="rounded-[7px] bg-subtle border border-hairline px-3 py-2 text-[13px] font-medium tabular-nums">{formatShieldedUnits(pub.amount, pub.decimals, pub.symbol)}</div>)}
                  </div>
                </SectionCard>
              )}
              {status.opened && (
                <SectionCard title="Addresses">
                  <div className="space-y-2">
                    <AddressRow label="Private (0zk)" address={status.opened.privateAddress} onCopy={() => void handleCopyWithAutoClear(status.opened!.privateAddress, "Private address", false)} />
                    {status.opened.publicAddress && <AddressRow label="Public (0x)" address={status.opened.publicAddress} onCopy={() => void handleCopyWithAutoClear(status.opened!.publicAddress!, "Public address", false)} />}
                  </div>
                </SectionCard>
              )}
              <SectionCard title="Recovery phrase & vault" icon={<KeyRound aria-hidden="true" className="h-4 w-4" />}
                subtitle="Hidden by default. Copied secrets are excluded from Windows Clipboard History and cleared after 30 seconds."
                actions={<>
                  {status.opened?.canSend && (
                    <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5" disabled={phraseBusy} onClick={() => void handleRevealPhrase()}>
                      {revealedPhrase ? <><EyeOff aria-hidden="true" className="h-3.5 w-3.5" /><span>Hide phrase</span></> : <><Eye aria-hidden="true" className="h-3.5 w-3.5" /><span>{phraseBusy ? "Unlocking…" : "Reveal phrase"}</span></>}
                    </button>
                  )}
                  <button type="button" className="cloak-btn-danger inline-flex items-center gap-1.5" onClick={() => setModal("forget")}>
                    <Trash2 aria-hidden="true" className="h-3.5 w-3.5" /><span>Forget wallet</span>
                  </button>
                </>}>
                {revealedPhrase && (
                  <div className="space-y-3 pt-1">
                    <PhraseGrid words={revealedPhrase.split(" ")} />
                    <div className="flex flex-wrap items-center gap-2">
                      <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5" onClick={() => void handleCopyWithAutoClear(revealedPhrase, "Recovery phrase", true)}>
                        <Copy aria-hidden="true" className="h-3.5 w-3.5" /><span>Copy phrase (clears in 30s)</span>
                      </button>
                      <button type="button" className="cloak-btn-secondary" onClick={async () => { await shieldedWalletIpc.clearClipboard(); onAnnounce("Cleared wallet clipboard entry"); }}>Clear clipboard now</button>
                    </div>
                  </div>
                )}
              </SectionCard>
              <ShieldedHardwareCustodyCard hasWallet={true} sidecarVerified={status.sidecarVerified}
                onCopyText={(val, label, sensitive) => void handleCopyWithAutoClear(val, label, sensitive)}
                onDerived={() => void refreshStatus()} onAnnounce={onAnnounce} />
            </div>
          )}

          {subTab === "pool" && (
            <section role="tabpanel" id="shielded-panel-pool" aria-labelledby="shielded-tab-pool" className="cloak-card p-5 space-y-4">
              <div className="flex flex-wrap items-start justify-between gap-2">
                <div>
                  <h3 className="text-[15px] font-semibold tracking-tight">Pool amount buckets</h3>
                  <p className="text-[12px] tabular-nums text-sec">
                    {phase2.pool?.asOfBlock ? `As of block ${phase2.pool.asOfBlock.toLocaleString()} · ${phase2.pool.totalShieldedEvents.toLocaleString()} total events` : "Common deposit and withdrawal denominations in the shielded pool"}
                  </p>
                </div>
                <button type="button" className="cloak-btn-secondary" disabled={loadingPhase2} onClick={() => void refreshPhase2()}>{loadingPhase2 ? "Refreshing…" : "Refresh"}</button>
              </div>
              {phase2.pool?.isStale && (
                <AlertBanner tone="warn" role="status" actions={onlineAllowed ? <button type="button" className="cloak-btn-secondary" onClick={() => void handleSync()}>Sync now</button> : undefined}>
                  <p className="font-medium text-warn">{phase2.pool.staleReason ?? "Pool statistics may be stale. Sync to fetch recent pool activity."}</p>
                </AlertBanner>
              )}
              <AlertBanner tone="neutral" icon={<Info aria-hidden="true" className="h-3.5 w-3.5" />}>
                <p className="text-sec">{phase2.pool?.disclaimer ?? "Event counts reflect shielded pool activity in each amount bucket, not distinct depositors. One participant or relayer can produce multiple events."}</p>
              </AlertBanner>
              {phase2.pool?.status === "unavailable" ? <SubtlePanel className="text-[12.5px] text-sec">{phase2.pool.reason}</SubtlePanel>
                : !phase2.pool || phase2.pool.buckets.length === 0 ? <p className="text-[13px] py-4 text-sec">No pool bucket data available for this network yet.</p> : (
                <div className="overflow-x-auto">
                  <table className="w-full border-collapse text-left text-[12.5px]">
                    <thead>
                      <tr className="border-b border-hairline text-sec">
                        <th className="py-2 pr-3 font-medium">Bucket</th><th className="py-2 px-3 font-medium">Activity volume</th>
                        <th className="py-2 px-3 font-medium text-right">Deposits</th><th className="py-2 px-3 font-medium text-right">Exits</th><th className="py-2 px-3 font-medium text-right">24h</th>
                        {status.opened?.canSend && <th className="py-2 pl-3 font-medium text-right">Action</th>}
                      </tr>
                    </thead>
                    <tbody>
                      {phase2.pool.buckets.map((bucket) => (
                        <tr key={`${bucket.symbol}-${bucket.amountUnits}`} className="border-b border-hairline">
                          <td className="py-2.5 pr-3 font-semibold tabular-nums">{bucket.label}</td>
                          <td className="py-2.5 px-3 min-w-[140px]"><ProgressBar percent={Math.max(4, Math.round(((bucket.depositCount + bucket.withdrawCount) / maxBucketEvents) * 100))} tone="cta" height="h-2" /></td>
                          <td className="py-2.5 px-3 text-right tabular-nums">{bucket.depositCount.toLocaleString()}</td>
                          <td className="py-2.5 px-3 text-right tabular-nums">{bucket.withdrawCount.toLocaleString()}</td>
                          <td className="py-2.5 px-3 text-right tabular-nums text-sec">{bucket.recent24hCount.toLocaleString()}</td>
                          {status.opened?.canSend && (
                            <td className="py-2.5 pl-3 text-right">
                              <button type="button" className="cloak-btn-secondary" disabled={!onlineAllowed}
                                onClick={() => setActionModal({ kind: "deposit", initialAmount: formatShieldedEntry(bucket.amountUnits, bucket.decimals) })}>Use</button>
                            </td>
                          )}
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              )}
            </section>
          )}

          {subTab === "activity" && (
            <section role="tabpanel" id="shielded-panel-activity" aria-labelledby="shielded-tab-activity" className="cloak-card p-5 space-y-4">
              <div className="flex flex-wrap items-center justify-between gap-3">
                <div>
                  <h3 className="text-[15px] font-semibold tracking-tight">Activity</h3>
                  <p className="text-[12px] text-sec">Exports redact addresses, tx hashes, and memos by default and neutralize CSV spreadsheet formulas.</p>
                </div>
                <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5"
                  disabled={!phase2.activity || phase2.activity.entries.length === 0}
                  onClick={() => { setExp((p) => ({ ...p, unredacted: false })); setModal("export"); }}>
                  <Download aria-hidden="true" className="h-3.5 w-3.5" /><span>Export…</span>
                </button>
              </div>
              <div className="flex flex-wrap items-center gap-1.5" role="group" aria-label="Filter activity">
                {ACTIVITY_FILTERS.map(([f, label]) => (
                  <button key={f} type="button" aria-pressed={activityFilter === f} onClick={() => setActivityFilter(f)}
                    className={`rounded-[5px] px-2.5 py-1 text-[12px] font-medium cursor-pointer transition-colors duration-150 ${activityFilter === f ? "bg-cta text-cta-text" : "bg-hover text-sec"}`}>
                    {label}
                  </button>
                ))}
              </div>
              {phase2.activity?.status === "unavailable" ? <SubtlePanel className="text-[12.5px] text-sec">{phase2.activity.reason}</SubtlePanel>
                : filteredActivity.length === 0 ? <p className="py-4 text-[13px] text-sec">No activity entries match this filter.</p> : (
                <ul className="divide-y divide-hairline">
                  {filteredActivity.map((entry) => {
                    const tone = entry.status === "confirmed" ? "green" : entry.status === "failed" ? "red" : "amber";
                    const Icon = entry.kind === "deposit" ? ArrowDownLeft : entry.kind === "send" ? Send : ArrowUpRight;
                    return (
                      <li key={entry.id} className="flex flex-wrap items-center justify-between gap-3 py-3">
                        <div className="flex items-start gap-2.5 min-w-0">
                          <span className="mt-0.5 inline-flex h-7 w-7 shrink-0 items-center justify-center rounded-[7px] bg-subtle border border-hairline"><Icon aria-hidden="true" className="h-3.5 w-3.5" /></span>
                          <div className="min-w-0">
                            <p className="text-[13px] font-semibold">{entry.kind === "deposit" ? "Shield" : entry.kind === "withdraw" ? "Unshield" : "Private send"}</p>
                            <p className="text-[11.5px] tabular-nums text-sec">
                              {new Date(entry.timestamp).toLocaleString()}{entry.blockNumber !== null ? ` · Block ${entry.blockNumber.toLocaleString()}` : ""}{entry.txHash ? ` · ${shortShieldedAddress(entry.txHash)}` : ""}
                            </p>
                          </div>
                        </div>
                        <div className="flex items-center gap-3">
                          {entry.status === "confirmed" ? <span className="text-[11.5px] text-sec">Confirmed</span>
                            : <StatusPill tone={tone} icon={<Clock aria-hidden="true" className="h-3 w-3" />}>{ENTRY_STATUS_LABEL[entry.status] ?? entry.status}</StatusPill>}
                          <span className="text-[13.5px] font-semibold tabular-nums">{formatShieldedUnits(entry.amountUnits, entry.decimals, entry.symbol)}</span>
                        </div>
                      </li>
                    );
                  })}
                </ul>
              )}
            </section>
          )}

          {subTab === "swaps" && (
            <div role="tabpanel" id="shielded-panel-swaps" aria-labelledby="shielded-tab-swaps">
              <ShieldedPrivateSwapPanel chains={chains} activeChainId={activeChainId} transportMode={status.transportMode}
                onlineAllowed={onlineAllowed} sidecarVerified={status.sidecarVerified} canSend={Boolean(status.opened?.canSend)}
                onCompleted={() => void refreshStatus()} onAnnounce={onAnnounce} />
            </div>
          )}
          {subTab === "fundAi" && (
            <div role="tabpanel" id="shielded-panel-fundAi" aria-labelledby="shielded-tab-fundAi">
              <ShieldedFundAiPanel chains={chains} activeChainId={activeChainId} transportMode={status.transportMode}
                onlineAllowed={onlineAllowed} sidecarVerified={status.sidecarVerified} canSend={Boolean(status.opened?.canSend)}
                onCopyAddress={(addr, label) => void handleCopyWithAutoClear(addr, label, false)} onCompleted={() => void refreshStatus()} onAnnounce={onAnnounce} />
            </div>
          )}
          {subTab === "vaultsAudit" && (
            <div role="tabpanel" id="shielded-panel-vaultsAudit" aria-labelledby="shielded-tab-vaultsAudit">
              <ShieldedVaultAuditPanel ownPrivateAddress={status.opened?.privateAddress ?? null} onlineAllowed={onlineAllowed} canSend={Boolean(status.opened?.canSend)}
                onCopyAddress={(addr, label) => void handleCopyWithAutoClear(addr, label, false)} onCompleted={() => void refreshStatus()} onAnnounce={onAnnounce} />
            </div>
          )}
        </>
      )}

      <Modal open={modal === "import"} onClose={() => !imp.busy && setModal(null)} title="Add existing shielded wallet" subtitle="Validated locally before saving to your Windows DPAPI vault.">
        <form onSubmit={(e) => void handleImportSubmit(e)} className="space-y-4" noValidate>
          <SegmentedControl<"phrase" | "viewingKey"> ariaLabel="Import credential type" value={imp.kind}
            onChange={(kind) => setImp({ kind, secret: "", busy: false, error: null })}
            options={[{ value: "phrase", label: "Recovery phrase" }, { value: "viewingKey", label: "Viewing key (read-only)" }]} />
          <FormRow label={imp.kind === "phrase" ? "12-word recovery phrase" : "Viewing key"} htmlFor={importInputId}>
            <input id={importInputId} type="password" autoComplete="off" data-autofocus="true" value={imp.secret}
              onChange={(e) => setImp((p) => ({ ...p, secret: e.target.value, error: null }))}
              aria-invalid={imp.error ? "true" : undefined} aria-describedby={imp.error ? importErrorId : undefined}
              placeholder={imp.kind === "phrase" ? "word1 word2 …" : "0zk…"} className="cloak-input font-mono-cloak w-full" />
            {imp.error && <p id={importErrorId} role="alert" className="text-[12px] text-err">{imp.error}</p>}
          </FormRow>
          <ConfirmActionBar confirmLabel="Add wallet" busyLabel="Validating…" busy={imp.busy} submitType="submit" onCancel={() => setModal(null)} />
        </form>
      </Modal>
      <Modal open={modal === "forget"} onClose={() => setModal(null)} title="Forget this shielded wallet?" subtitle="Removes local chain state files and the DPAPI vault entry from this PC." maxWidth="max-w-md">
        <div className="space-y-4 text-[13px]">
          <p className="text-sec">You will need your 12-word recovery phrase or viewing key to restore this wallet later. Funds on Ethereum are unaffected.</p>
          <div className="flex justify-end gap-2 pt-2">
            <button type="button" className="cloak-btn-secondary" onClick={() => setModal(null)}>Cancel</button>
            <HoldToConfirmButton className="cloak-btn-danger" onConfirm={handleForgetWallet} holdingLabel="Keep holding…">Hold to Forget Wallet</HoldToConfirmButton>
          </div>
        </div>
      </Modal>
      <Modal open={modal === "export"} onClose={() => !exp.busy && setModal(null)} title="Export activity" subtitle="Redacted by default — sensitive addresses, tx hashes, and memos are masked." maxWidth="max-w-md">
        <div className="space-y-4">
          <SegmentedControl<"csv" | "json"> ariaLabel="Export format" value={exp.format} onChange={(format) => setExp((p) => ({ ...p, format }))}
            options={[{ value: "csv", label: "CSV spreadsheet" }, { value: "json", label: "JSON receipt" }]} />
          <SubtlePanel className="text-[12px] space-y-1.5 text-sec">
            <p className="font-medium text-ink">Spreadsheet safety &amp; privacy</p>
            <p>Cells beginning with <code className="font-mono-cloak">=</code>, <code className="font-mono-cloak">+</code>, <code className="font-mono-cloak">-</code>, or <code className="font-mono-cloak">@</code> are neutralized automatically so opening in Excel cannot execute formulas.</p>
          </SubtlePanel>
          <label className="flex items-start gap-2.5 text-[12.5px] cursor-pointer">
            <input type="checkbox" className="mt-0.5" checked={exp.unredacted} onChange={(e) => setExp((p) => ({ ...p, unredacted: e.target.checked }))} />
            <span>Include full addresses, transaction hashes, and memos (unredacted)</span>
          </label>
          <div className="flex justify-end gap-2 pt-1">
            <button type="button" className="cloak-btn-secondary" disabled={exp.busy} onClick={() => setModal(null)}>Cancel</button>
            <button type="button" className="cloak-btn-primary inline-flex items-center gap-1.5" disabled={exp.busy} onClick={() => void handleExportActivity()}>
              <Download aria-hidden="true" className="h-3.5 w-3.5" />
              <span>{exp.busy ? "Saving…" : exp.unredacted ? `Export unredacted ${exp.format.toUpperCase()}` : `Export redacted ${exp.format.toUpperCase()}`}</span>
            </button>
          </div>
        </div>
      </Modal>
      {actionModal && status.opened && (
        <ShieldedWalletActionModal open={true} kind={actionModal.kind} network={status.network} transportMode={status.transportMode}
          opened={status.opened} snapshot={status.snapshot} buckets={phase2.pool?.buckets ?? []} recentActivity={phase2.activity?.entries ?? []}
          notes={phase2.notes?.notes ?? []} initialAmount={actionModal.initialAmount} onClose={() => setActionModal(null)}
          onCompleted={(nextSnapshot) => { setStatus((prev) => (prev ? { ...prev, snapshot: nextSnapshot } : prev)); void refreshPhase2(); }} onAnnounce={onAnnounce} />
      )}
      <ShieldedNotesDrawer open={notesDrawerOpen} data={phase2.notes} loading={loadingPhase2} onRefresh={() => void refreshPhase2()} onClose={() => setNotesDrawerOpen(false)} />
    </div>
  );
}
export default ShieldedWalletView;
