import { useCallback, useEffect, useId, useMemo, useRef, useState } from "react";
import {
  AlertTriangle, ArrowDownLeft, ArrowLeftRight, ArrowUpRight, BarChart3, Clock, Copy, Download,
  Eye, EyeOff, History, KeyRound, Layers, Loader2, Lock, RefreshCw, Send, Shield, ShieldAlert,
  ShieldCheck, Sparkles, Trash2, Vault,
} from "lucide-react";
import { Disclosure, HoldToConfirmButton, Modal, SegmentedControl, StatusPill } from "../components/Controls";
import { AlertBanner, ConfirmActionBar, FormRow, SectionCard, SubtlePanel, TechnicalErrorBanner } from "../components/primitives";
import { AnonFundsTermsGateCard, AnonFundsTermsModal } from "../components/AnonFundsTermsGate";
import { PoolExplorerSection } from "../components/PoolExplorerSection";
import { PrivacyPoolsPanel } from "../components/PrivacyPoolsPanel";
import { ShieldedWalletActionModal } from "../components/ShieldedWalletActionModal";
import { ShieldedNotesDrawer } from "../components/ShieldedNotesDrawer";
import { ShieldedPrivateSwapPanel } from "../components/ShieldedPrivateSwapPanel";
import { ShieldedFundAiPanel } from "../components/ShieldedFundAiPanel";
import { ShieldedHardwareCustodyCard } from "../components/ShieldedHardwareCustodyCard";
import { ShieldedVaultAuditPanel } from "../components/ShieldedVaultAuditPanel";
import { ZcashWalletView } from "./ZcashWalletView";
import type { AppStateSnapshot } from "../types/cloak";
import type {
  ActivityHistoryResponseDto, Bn254AdvisoryDto, NotesAndUtxosResponseDto, PoolStatsResponseDto,
  ShieldedActionKind, ShieldedWalletNetwork, ShieldedWalletStatusDto, StealthAddressInfoDto,
  SupportedChainsResponseDto, TransportMode,
} from "../types/shieldedWallet";
import {
  FALLBACK_SHIELDED_CHAINS, chainIdToNetworkKey, formatShieldedUnits, networkKeyToChainId,
  railBadgeLabel, shortShieldedAddress,
} from "../lib/shieldedWallet";
import { shieldedWalletIpc } from "../lib/shieldedWalletIpc";
import { deviceNoun, secretAccountLabel, secretBackingName, type CloakPlatform } from "../lib/platform";
import { errText } from "../lib/format";
import { useTauriEvent } from "../lib/hooks";

type SubTab = "overview" | "privacyPools" | "swaps" | "fundAi" | "vaultsAudit" | "pool" | "activity";
type ActiveModal = null | "import" | "forget" | "export" | "terms";
const SUB_TABS: Array<{ id: SubTab; label: string; icon: typeof ShieldCheck }> = [
  { id: "overview", label: "Overview", icon: ShieldCheck },
  { id: "privacyPools", label: "Privacy Pools v2", icon: Shield },
  { id: "swaps", label: "Private Swaps", icon: ArrowLeftRight },
  { id: "fundAi", label: "Fund Private AI", icon: Sparkles },
  { id: "vaultsAudit", label: "Vaults & Audit", icon: Vault },
  { id: "pool", label: "Pool", icon: BarChart3 },
  { id: "activity", label: "Activity", icon: History },
];
const PPV2_CHAINS = new Set<number>([1, 8453, 11155111]);
const ACTIVITY_FILTERS = [["all", "All"], ["deposit", "Shielded"], ["send", "Private sends"], ["withdraw", "Unshielded"]] as const;
const ENTRY_STATUS_LABEL: Record<string, string> = { poi_standby: "POI standby", confirmed: "Confirmed", pending: "Pending", failed: "Failed" };

function transportMeta(mode: Exclude<TransportMode, "tor">, platform: CloakPlatform): {
  pillTone: "amber" | "red" | "neutral"; pillLabel: string; bannerTone: "warn" | "err" | "neutral"; role?: "alert" | "status";
  title?: string; body: string; cta: string; ctaTarget: "cloud" | "general"; Icon: typeof ShieldAlert;
} {
  if (mode === "directDegraded") {
    return { pillTone: "amber", pillLabel: "Direct · Degraded", bannerTone: "warn", role: "status", title: "Running without Tor (degraded metadata privacy)", body: "Allowlisted RPC, ASP, and POI endpoints can see your IP address while Tor is off.", cta: "Start Tor in Cloud & Credits", ctaTarget: "cloud", Icon: ShieldAlert };
  }
  if (mode === "torRequiredUnavailable") {
    return { pillTone: "red", pillLabel: "Tor required", bannerTone: "err", role: "alert", title: "Network blocked until Tor is running", body: "Your security profile requires Tor SOCKS5 routing before Cloak Private Funds can connect.", cta: "Open Cloud & Credits", ctaTarget: "cloud", Icon: AlertTriangle };
  }
  return { pillTone: "neutral", pillLabel: "Offline · Local Only", bannerTone: "neutral", body: `Allowed connections is set to Local ${deviceNoun(platform)} only. Network actions are hard-blocked; saved balances stay readable offline.`, cta: "Allowed connections…", ctaTarget: "general", Icon: Lock };
}

const PhraseGrid = ({ words }: { words: string[] }) => (
  <ol aria-label="Recovery phrase words" className="grid grid-cols-2 sm:grid-cols-3 gap-2 rounded-[8px] bg-subtle border border-hairline p-3">
    {words.map((word, idx) => <li key={`${idx}-${word}`} className="flex items-center gap-2 rounded-[6px] bg-card border border-hairline px-2.5 py-1.5"><span className="w-5 text-right text-[11px] tabular-nums text-muted">{idx + 1}</span><span className="font-mono-cloak text-[12.5px] font-medium">{word}</span></li>)}
  </ol>
);
const AddressRow = ({ label, address, badge, onCopy }: { label: string; address: string; badge?: string; onCopy: () => void }) => (
  <div className="flex items-center justify-between gap-3 rounded-[7px] bg-subtle border border-hairline px-3 py-2">
    <div className="min-w-0">
      <div className="flex items-center gap-1.5"><p className="text-[11.5px] text-sec">{label}</p>{badge && <span className="rounded bg-card border border-hairline px-1.5 py-0.5 text-[10px] font-medium text-muted">{badge}</span>}</div>
      <code className="font-mono-cloak text-[12.5px]" title={address}>{shortShieldedAddress(address)}</code>
    </div>
    <button type="button" aria-label={`Copy ${label} address`} className="cloak-btn-secondary inline-flex items-center gap-1.5 shrink-0" onClick={onCopy}><Copy aria-hidden="true" className="h-3.5 w-3.5" /><span>Copy</span></button>
  </div>
);

export function ShieldedWalletView({
  platform, termsAccepted, termsAcceptedAt, onStateUpdated, onOpenPrivateCloud, onOpenGeneral, onAnnounce,
}: {
  platform: CloakPlatform; termsAccepted: boolean; termsAcceptedAt: string | null;
  onStateUpdated: (next: AppStateSnapshot) => void; onOpenPrivateCloud: () => void; onOpenGeneral: () => void; onAnnounce: (msg: string) => void;
}) {
  const [status, setStatus] = useState<ShieldedWalletStatusDto | null>(null);
  const [phase2, setPhase2] = useState<{ pool: PoolStatsResponseDto | null; notes: NotesAndUtxosResponseDto | null; activity: ActivityHistoryResponseDto | null; chains: SupportedChainsResponseDto | null }>({ pool: null, notes: null, activity: null, chains: null });
  const [phase2Error, setPhase2Error] = useState<string | null>(null);
  const [stealth, setStealth] = useState<StealthAddressInfoDto | null>(null);
  const [advisory, setAdvisory] = useState<Bn254AdvisoryDto | null>(null);
  const [advisoryOpen, setAdvisoryOpen] = useState(false);
  const [subTab, setSubTab] = useState<SubTab>("overview");
  const [fundsRail, setFundsRail] = useState<"evm" | "zcash">("evm");
  const [syncing, setSyncing] = useState(false);
  const [syncSeq, setSyncSeq] = useState(0);
  const [syncProgress, setSyncProgress] = useState<{ block: number; target: number } | null>(null);
  const [prewarming, setPrewarming] = useState(false);
  const [artifactProg, setArtifactProg] = useState<{ circuit: string; done: number; total: number } | null>(null);
  const [loadingPhase2, setLoadingPhase2] = useState(false), [errorMsg, setErrorMsg] = useState<string | null>(null), [notesDrawerOpen, setNotesDrawerOpen] = useState(false);
  const [actionModal, setActionModal] = useState<{ kind: ShieldedActionKind; initialAmount?: string } | null>(null), [modal, setModal] = useState<ActiveModal>(null);
  const [create, setCreate] = useState<{ active: boolean; phrase: string | null; confirmed: boolean; busy: boolean }>({ active: false, phrase: null, confirmed: false, busy: false });
  const [imp, setImp] = useState<{ kind: "phrase" | "viewingKey"; secret: string; busy: boolean; error: string | null }>({ kind: "phrase", secret: "", busy: false, error: null });
  const [revealedPhrase, setRevealedPhrase] = useState<string | null>(null), [phraseBusy, setPhraseBusy] = useState(false);
  const [activityFilter, setActivityFilter] = useState<"all" | "deposit" | "send" | "withdraw">("all");
  const [exp, setExp] = useState<{ format: "csv" | "json"; unredacted: boolean; busy: boolean }>({ format: "csv", unredacted: false, busy: false });
  const tabRefs = useRef<Array<HTMLButtonElement | null>>([]), phase2SeqRef = useRef(0), importInputId = useId(), importErrorId = useId();

  const dev = deviceNoun(platform), vaultName = secretBackingName(platform), acctLabel = secretAccountLabel(platform);

  const refreshPhase2 = useCallback(async () => {
    const seq = ++phase2SeqRef.current;
    setLoadingPhase2(true); setPhase2Error(null);
    try {
      const [poolR, notesR, actR, chainsR, stealthR, advR] = await Promise.allSettled([
        shieldedWalletIpc.poolStats(), shieldedWalletIpc.notesAndUtxos(),
        shieldedWalletIpc.activityHistory(), shieldedWalletIpc.supportedChains(),
        shieldedWalletIpc.stealthAddress(), shieldedWalletIpc.bn254Advisory(),
      ]);
      if (phase2SeqRef.current !== seq) return;
      const errs: string[] = [];
      setPhase2((p) => ({
        pool: poolR.status === "fulfilled" ? poolR.value : (errs.push(`Pool stats: ${errText(poolR.reason)}`), p.pool),
        notes: notesR.status === "fulfilled" ? notesR.value : (errs.push(`Notes: ${errText(notesR.reason)}`), p.notes),
        activity: actR.status === "fulfilled" ? actR.value : (errs.push(`Activity: ${errText(actR.reason)}`), p.activity),
        chains: chainsR.status === "fulfilled" ? chainsR.value : (errs.push(`Chains: ${errText(chainsR.reason)}`), p.chains),
      }));
      if (stealthR.status === "fulfilled" && stealthR.value?.stealthMetaAddressUri) setStealth(stealthR.value);
      if (advR.status === "fulfilled" && advR.value?.title) setAdvisory(advR.value);
      if (errs.length > 0) setPhase2Error(errs.join(" · "));
    } finally { if (phase2SeqRef.current === seq) setLoadingPhase2(false); }
  }, []);

  const refreshStatus = useCallback(async () => {
    if (!termsAccepted) return;
    try {
      setErrorMsg(null);
      let next = await shieldedWalletIpc.status();
      if (next.hasWallet && !next.isOpen && next.sidecarVerified) { try { next = await shieldedWalletIpc.open(); } catch (e) { setErrorMsg(errText(e)); } }
      setStatus(next);
      if (next.hasWallet && next.isOpen) void refreshPhase2();
    } catch (err) { setErrorMsg(errText(err)); }
  }, [termsAccepted, refreshPhase2]);

  useEffect(() => {
    if (termsAccepted) void refreshStatus();
    return () => { setRevealedPhrase(null); void shieldedWalletIpc.clearClipboard().catch(() => {}); };
  }, [termsAccepted, refreshStatus]);
  useTauriEvent(shieldedWalletIpc.onProgress, (evt) => {
    if (evt.kind === "block") setSyncProgress({ block: evt.block, target: evt.target });
    if (evt.kind === "artifact") setArtifactProg({ circuit: evt.circuit, done: evt.done, total: evt.total });
  });

  const runSafe = async (fn: () => Promise<void>) => { setErrorMsg(null); try { await fn(); } catch (err) { setErrorMsg(errText(err)); } };
  const handleSelectNetwork = (network: ShieldedWalletNetwork) => void runSafe(async () => {
    phase2SeqRef.current += 1;
    setRevealedPhrase(null); setStealth(null); setSyncing(false); setSyncProgress(null); setPrewarming(false); setArtifactProg(null);
    let next = await shieldedWalletIpc.setNetwork(network); setStatus(next);
    if (next.hasWallet && next.sidecarVerified) {
      try { next = await shieldedWalletIpc.open(); } catch (e) { setErrorMsg(errText(e)); }
      setStatus(next); if (next.isOpen) void refreshPhase2();
    }
    onAnnounce(`Cloak Private Funds network switched to ${network}`);
  });
  const handleSync = async () => {
    if (syncing) return;
    setSyncing(true); setSyncProgress(null);
    await runSafe(async () => { setStatus(await shieldedWalletIpc.sync()); await refreshPhase2(); setSyncSeq((n) => n + 1); onAnnounce("Cloak Private Funds synced"); });
    setSyncing(false); setSyncProgress(null);
  };
  const handleCancelSync = async () => { await shieldedWalletIpc.close().catch(() => {}); setSyncing(false); setSyncProgress(null); onAnnounce("Paused sync (checkpoint preserved)"); void refreshStatus(); };
  const handlePrewarm = async () => {
    if (prewarming) return;
    setPrewarming(true); setArtifactProg(null);
    await runSafe(async () => { await shieldedWalletIpc.prewarmArtifacts(); await refreshStatus(); onAnnounce("ZK prover artifacts verified & cached"); });
    setPrewarming(false); setArtifactProg(null);
  };
  const handleStartCreate = async () => {
    setCreate({ active: true, phrase: null, confirmed: false, busy: false }); setErrorMsg(null);
    try { setCreate({ active: true, phrase: await shieldedWalletIpc.newPhrase(), confirmed: false, busy: false }); }
    catch (err) { setErrorMsg(errText(err)); setCreate({ active: false, phrase: null, confirmed: false, busy: false }); }
  };
  const handleFinishCreate = async () => {
    if (!create.phrase || !create.confirmed || create.busy) return;
    setCreate((p) => ({ ...p, busy: true }));
    await runSafe(async () => {
      const next = await shieldedWalletIpc.create(create.phrase!);
      setCreate({ active: false, phrase: null, confirmed: false, busy: false });
      setStatus(next); if (next.isOpen) void refreshPhase2(); onAnnounce(`Wallet saved to ${vaultName}`);
    });
    setCreate((p) => (p.active ? { ...p, busy: false } : p));
  };
  const handleImportSubmit = async (e: React.FormEvent) => {
    e.preventDefault(); if (imp.busy) return;
    if (!imp.secret.trim()) return setImp((p) => ({ ...p, error: p.kind === "phrase" ? "Enter your 12-word recovery phrase." : "Enter your viewing key." }));
    setImp((p) => ({ ...p, busy: true, error: null }));
    try {
      const next = await shieldedWalletIpc.importSecret(imp.kind, imp.secret);
      setImp({ kind: imp.kind, secret: "", busy: false, error: null }); setModal(null); setStatus(next);
      if (next.isOpen) void refreshPhase2(); onAnnounce("Cloak Private Funds wallet imported");
    } catch (err) { setImp((p) => ({ ...p, busy: false, error: errText(err) })); }
  };
  const handleRevealPhrase = async () => {
    if (revealedPhrase) return setRevealedPhrase(null);
    setPhraseBusy(true); await runSafe(async () => setRevealedPhrase(await shieldedWalletIpc.revealPhrase())); setPhraseBusy(false);
  };
  const handleCopyWithAutoClear = async (value: string, label: string, sensitive: boolean) => {
    try { onAnnounce(`${label} copied (auto-clears in ${await shieldedWalletIpc.copySecret(value, sensitive)}s)`); } catch (err) { onAnnounce(errText(err)); }
  };
  const handleForgetWallet = () => {
    setModal(null); setRevealedPhrase(null); setStealth(null);
    return runSafe(async () => { setStatus(await shieldedWalletIpc.forget()); setPhase2((p) => ({ ...p, pool: null, notes: null, activity: null })); onAnnounce(`Wallet removed from this ${dev}`); });
  };
  const handleExportActivity = async () => {
    setExp((p) => ({ ...p, busy: true }));
    await runSafe(async () => {
      if (await shieldedWalletIpc.exportActivity(exp.format, exp.unredacted, phase2.activity?.entries ?? [])) {
        setModal(null); setExp((p) => ({ ...p, unredacted: false })); onAnnounce(`Saved ${exp.unredacted ? "unredacted" : "redacted"} ${exp.format.toUpperCase()} export`);
      }
    });
    setExp((p) => ({ ...p, busy: false }));
  };
  const handleTabKeyDown = (index: number, e: React.KeyboardEvent) => {
    const next = e.key === "ArrowRight" ? (index + 1) % SUB_TABS.length : e.key === "ArrowLeft" ? (index - 1 + SUB_TABS.length) % SUB_TABS.length : e.key === "Home" ? 0 : e.key === "End" ? SUB_TABS.length - 1 : -1;
    if (next >= 0) { e.preventDefault(); setSubTab(SUB_TABS[next].id); tabRefs.current[next]?.focus(); }
  };

  const lockedNotesCount = useMemo(() => (phase2.notes?.notes ?? []).filter((n) => n.lockState !== "spendable").length, [phase2.notes]);
  const filteredActivity = useMemo(() => { const all = phase2.activity?.entries ?? []; return activityFilter === "all" ? all : all.filter((e) => e.kind === activityFilter); }, [phase2.activity, activityFilter]);

  if (!termsAccepted) {
    return (
      <div className="mx-auto max-w-[880px] space-y-5 pb-16">
        <header className="space-y-1">
          <div className="flex flex-wrap items-center gap-2"><h1 className="text-[22px] font-semibold tracking-tight">Cloak Private Funds</h1><StatusPill tone="amber">Beta</StatusPill></div>
          <p className="text-[12.5px] text-sec">Self-custodial RAILGUN v2 and Privacy Pools v2 shielded balances over Tor.</p>
        </header>
        <AnonFundsTermsGateCard platform={platform} onAccepted={onStateUpdated} onAnnounce={onAnnounce} />
      </div>
    );
  }

  if (!status && fundsRail === "evm") return <div role="status" className="mx-auto flex max-w-[880px] items-center gap-2 py-12 text-[13px] text-sec"><Loader2 aria-hidden="true" className="h-4 w-4 animate-spin" /><span>Loading Cloak Private Funds…</span></div>;

  if (fundsRail === "zcash") {
    return (
      <div className="mx-auto max-w-[880px] space-y-5 pb-16">
        <header className="flex flex-wrap items-center justify-between gap-3">
          <div className="flex items-center gap-2"><h1 className="text-[22px] font-semibold tracking-tight">Cloak Private Funds</h1><StatusPill tone="amber">Beta</StatusPill></div>
          <SegmentedControl<"evm" | "zcash"> ariaLabel="Private Funds rail" value={fundsRail} onChange={setFundsRail} options={[{ value: "evm", label: "EVM Shielded" }, { value: "zcash", label: "Zcash (ZEC)" }]} />
        </header>
        <ZcashWalletView platform={platform} onOpenPrivateCloud={onOpenPrivateCloud} onOpenGeneral={onOpenGeneral} onAnnounce={onAnnounce} />
      </div>
    );
  }
  if (!status) return null;

  const chains = phase2.chains?.chains ?? FALLBACK_SHIELDED_CHAINS;
  const selectableChains = chains.filter((c) => c.chainId !== 31337 && (c.hasNativeRailgunPool || PPV2_CHAINS.has(c.chainId)));
  const bridgeChains = chains.filter((c) => !c.hasNativeRailgunPool && !PPV2_CHAINS.has(c.chainId));
  const onlineAllowed = status.transportMode === "tor" || status.transportMode === "directDegraded", activeChainId = networkKeyToChainId(status.network);
  const tMeta = status.transportMode === "tor" ? null : transportMeta(status.transportMode, platform);
  const TransportIcon = tMeta?.Icon ?? null;
  const checkpointBlock = status.opened?.syncedCheckpointBlock ?? null;
  const isSynced = Boolean(status.snapshot);
  const hasPausedCheckpoint = !isSynced && checkpointBlock !== null && checkpointBlock > 0;
  const syncButtonLabel = hasPausedCheckpoint ? "Resume" : "Sync";
  const artifacts = status.opened?.artifacts ?? null;
  const clipboardCopy = platform === "windows"
    ? "Hidden by default. Copied secrets are excluded from Windows Clipboard History and cleared after 30 seconds."
    : "Hidden by default. Copied secrets are automatically cleared from your clipboard after 30 seconds.";

  return (
    <div className="mx-auto max-w-[880px] space-y-5 pb-16">
      <header className="flex flex-wrap items-start justify-between gap-3">
        <div className="space-y-1">
          <div className="flex flex-wrap items-center gap-2">
            <h1 className="text-[22px] font-semibold tracking-tight">Cloak Private Funds</h1>
            <StatusPill tone="amber">Beta</StatusPill>
            {status.network === "testChain" && <StatusPill tone="amber">Test funds</StatusPill>}
          </div>
          <p className="text-[12.5px] text-sec">{status.transportMode === "tor" ? "Private shielded balances routed through Tor (RAILGUN v2 & Privacy Pools v2)." : `Private shielded balances sealed locally in ${vaultName}.`}</p>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <SegmentedControl<"evm" | "zcash"> ariaLabel="Private Funds rail" value={fundsRail} onChange={setFundsRail} options={[{ value: "evm", label: "EVM Shielded" }, { value: "zcash", label: "Zcash (ZEC)" }]} />
          <button type="button" className="cloak-btn-secondary text-[12px]" onClick={() => setModal("terms")}>Beta Terms…</button>
          {tMeta && TransportIcon && <StatusPill tone={tMeta.pillTone} icon={<TransportIcon aria-hidden="true" className="h-3 w-3" />}>{tMeta.pillLabel}</StatusPill>}
          {status.hasWallet && (syncing ? <button type="button" className="cloak-btn-secondary" onClick={() => void handleCancelSync()}>Pause sync</button>
            : <button type="button" className="cloak-btn-primary inline-flex items-center gap-1.5" disabled={!onlineAllowed || !status.sidecarVerified} onClick={() => void handleSync()}><RefreshCw aria-hidden="true" className="h-3.5 w-3.5" /><span>{syncButtonLabel}</span></button>)}
        </div>
      </header>
      {tMeta && TransportIcon && (
        <AlertBanner tone={tMeta.bannerTone} role={tMeta.role} icon={<TransportIcon aria-hidden="true" className="h-4 w-4" />} title={tMeta.title}
          actions={<button type="button" className="cloak-btn-secondary" onClick={tMeta.ctaTarget === "cloud" ? onOpenPrivateCloud : onOpenGeneral}>{tMeta.cta}</button>}>
          <p className="text-sec">{tMeta.body}</p>
        </AlertBanner>
      )}
      {!status.sidecarVerified && status.sidecarMessage && <AlertBanner tone="warn" role="alert" title="Engine binary not staged or SHA-256 unverified"><p className="text-sec">{status.sidecarMessage}</p></AlertBanner>}
      <TechnicalErrorBanner error={errorMsg} />

      <section className="cloak-card p-4 space-y-3" aria-label="Multi-chain network switcher">
        <div>
          <p className="text-[13px] font-semibold">Network &amp; Multi-Chain Rails</p>
          <p className="text-[12px] tabular-nums text-sec">
            {syncing && syncProgress ? `Syncing block ${syncProgress.block.toLocaleString()} of ${syncProgress.target.toLocaleString()}…`
              : syncing ? "Syncing shielded Merkle tree…"
              : status.snapshot ? `Block ${status.snapshot.block.toLocaleString()}${status.savedAt ? ` · Saved ${new Date(status.savedAt).toLocaleTimeString()}` : ""}`
              : hasPausedCheckpoint ? `Paused at block ${checkpointBlock!.toLocaleString()} — click Resume to continue` : "Not synced yet"}
          </p>
        </div>
        <div role="radiogroup" aria-label="Cloak Private Funds chain" className="flex flex-wrap items-center gap-1.5">
          {selectableChains.map((chain) => {
            const netKey = chainIdToNetworkKey(chain.chainId), selected = status.network === netKey;
            const hasRailgun = chain.hasNativeRailgunPool, hasPpv2 = PPV2_CHAINS.has(chain.chainId);
            const railTag = hasRailgun && hasPpv2 ? "RAILGUN · PPv2" : hasRailgun ? "RAILGUN" : "Privacy Pools v2";
            return (
              <button key={chain.chainId} type="button" role="radio" aria-checked={selected} onClick={() => handleSelectNetwork(netKey)}
                className={`inline-flex items-center gap-1.5 rounded-[7px] px-2.5 py-1.5 text-[12px] font-medium cursor-pointer transition-colors duration-150 ${selected ? "bg-cta text-cta-text" : "bg-subtle border border-hairline text-ink"}`}>
                <span>{chain.name}</span><span className={`rounded px-1 py-0.5 text-[10px] font-semibold ${selected ? "bg-white/20 text-cta-text" : hasPpv2 && !hasRailgun ? "bg-info-bg text-info" : "bg-ok-bg text-ok"}`}>{railTag}</span>
              </button>
            );
          })}
          <button type="button" role="radio" aria-checked={status.network === "testChain"} onClick={() => handleSelectNetwork("testChain")}
            className={`inline-flex items-center gap-1 rounded-[7px] px-2.5 py-1.5 text-[12px] font-medium cursor-pointer transition-colors duration-150 ${status.network === "testChain" ? "bg-cta text-cta-text" : "bg-subtle border border-hairline text-sec"}`}><span>Test chain</span></button>
        </div>
        {bridgeChains.length > 0 && (
          <div className="flex flex-wrap items-center gap-1.5 text-[11.5px] text-sec">
            <span>Bridge &amp; Private AI destinations:</span>
            {bridgeChains.map((c) => {
              const tags = c.availableRails.filter((r) => r !== "direct").slice(0, 2).map(railBadgeLabel);
              return <span key={c.chainId} className="inline-flex items-center gap-1 rounded-[6px] bg-subtle border border-hairline px-2 py-0.5 text-[11px]"><strong className="text-ink">{c.name}</strong>{tags.length > 0 && <span>({tags.join(" · ")})</span>}</span>;
            })}
          </div>
        )}
      </section>

      <Disclosure title={advisory?.title ?? "BN254 cryptography advisory (Dec 6, 2026)"} subtitle="Keep shielded balances modest while non-BN254 and post-quantum proving matures" open={advisoryOpen} onToggle={() => setAdvisoryOpen((v) => !v)}>
        <div className="space-y-2 text-[12px] leading-relaxed text-sec">
          <p>{advisory?.summary ?? "Ethereum Foundation researchers noted reduced classical security margin on the BN254 curve used by RAILGUN v2 and Privacy Pools v2. No exploit is known and modest deposits remain low-risk."}</p>
          <p>{advisory?.guidance ?? "Keep shielded balances modest. Standard ETH/ERC-20, Base x402, and Tempo MPP rails are unaffected."}</p>
          {advisory?.migrationStatus && <p className="text-[11.5px] text-muted">{advisory.migrationStatus}</p>}
        </div>
      </Disclosure>

      {!status.hasWallet ? (
        create.active ? (
          <SectionCard title="Back up your 12-word recovery phrase" subtitle="Write these words down offline. Anyone who has them can spend from this wallet, and Regents Cloak cannot recover them." className="p-5 space-y-4">
            {create.phrase ? (
              <>
                <PhraseGrid words={create.phrase.split(" ")} />
                <div className="flex flex-wrap items-center justify-between gap-3">
                  <label className="inline-flex items-center gap-2 text-[13px] cursor-pointer"><input type="checkbox" checked={create.confirmed} onChange={(e) => setCreate((p) => ({ ...p, confirmed: e.target.checked }))} /><span>I wrote these 12 words down safely</span></label>
                  <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5" onClick={() => void handleCopyWithAutoClear(create.phrase!, "Recovery phrase", true)}><Copy aria-hidden="true" className="h-3.5 w-3.5" /><span>Copy (clears in 30s)</span></button>
                </div>
                <ConfirmActionBar confirmLabel={create.busy ? "Saving…" : "Save to local vault"} disabled={!create.confirmed || create.busy} onCancel={() => { if (!create.busy) setCreate({ active: false, phrase: null, confirmed: false, busy: false }); }} onConfirm={() => void handleFinishCreate()} />
              </>
            ) : <div role="status" className="flex items-center gap-2 py-6 text-[13px] text-sec"><Loader2 aria-hidden="true" className="h-4 w-4 animate-spin" /><span>Generating recovery phrase inside isolated engine…</span></div>}
          </SectionCard>
        ) : (
          <div className="space-y-4">
            <section className="cloak-card p-8 text-center space-y-4">
              <div className="mx-auto inline-flex h-12 w-12 items-center justify-center rounded-[12px] bg-subtle border border-hairline"><Lock aria-hidden="true" className="h-6 w-6" /></div>
              <div className="mx-auto max-w-md space-y-1.5"><h2 className="text-[16px] font-semibold tracking-tight">Hold and send USDC and ETH privately</h2><p className="text-[13px] text-sec">Keys stay sealed to {acctLabel} ({vaultName}) and never leave this {dev}.</p></div>
              <div className="flex flex-wrap items-center justify-center gap-2.5 pt-1">
                <button type="button" className="cloak-btn-primary" disabled={!status.sidecarVerified} onClick={() => void handleStartCreate()}>Create wallet</button>
                <button type="button" className="cloak-btn-secondary" disabled={!status.sidecarVerified} onClick={() => { setImp((p) => ({ ...p, error: null })); setModal("import"); }}>Add existing</button>
              </div>
            </section>
            <ShieldedHardwareCustodyCard platform={platform} hasWallet={false} sidecarVerified={status.sidecarVerified} onCopyText={(v, l, s) => void handleCopyWithAutoClear(v, l, s)} onDerived={() => void refreshStatus()} onAnnounce={onAnnounce} />
          </div>
        )
      ) : (
        <>
          <SectionCard title="Private balance" subtitle="Spendable shielded balance vs. funds awaiting Private Proof of Innocence"
            badge={status.opened && !status.opened.canSend ? <StatusPill tone="neutral">View only</StatusPill> : undefined}
            actions={<button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5" onClick={() => setNotesDrawerOpen(true)}><Layers aria-hidden="true" className="h-3.5 w-3.5" /><span>UTXOs &amp; Locked Notes</span>{lockedNotesCount > 0 && <span className="rounded-full bg-warn-bg px-1.5 py-0.5 text-[10.5px] font-semibold tabular-nums text-warn">{lockedNotesCount} locked</span>}</button>}
            className="p-5 space-y-4">
            {status.snapshot && status.snapshot.private.length > 0 ? (
              <div className="grid gap-3 sm:grid-cols-2">
                {status.snapshot.private.map((bal, idx) => (
                  <div key={bal.token} className={`rounded-[8px] border border-hairline p-3.5 space-y-1.5 ${idx === 0 ? "bg-subtle" : "bg-card"}`}>
                    <p className="text-[11.5px] font-medium text-sec">{bal.symbol} · Spendable</p>
                    <p className="text-[20px] font-semibold tracking-tight tabular-nums">{formatShieldedUnits(bal.available, bal.decimals, bal.symbol)}</p>
                    {bal.pending !== "0" && <div className="flex flex-wrap items-center gap-2 pt-1 text-[12px]"><StatusPill tone="amber" icon={<Clock aria-hidden="true" className="h-3 w-3" />}>POI pending</StatusPill><span className="tabular-nums text-sec">+{formatShieldedUnits(bal.pending, bal.decimals, bal.symbol)}</span></div>}
                  </div>
                ))}
              </div>
            ) : (
              <div className="flex flex-wrap items-center justify-between gap-3 rounded-[8px] bg-subtle border border-hairline p-3.5">
                <p className="text-[13px] text-sec">{hasPausedCheckpoint ? `Sync paused at block ${checkpointBlock!.toLocaleString()}. Resume to reveal private balances.` : "Sync to reveal private balances on this network."}</p>
                {!syncing && <button type="button" className="cloak-btn-primary inline-flex items-center gap-1.5 shrink-0" disabled={!onlineAllowed || !status.sidecarVerified} onClick={() => void handleSync()}><RefreshCw aria-hidden="true" className="h-3.5 w-3.5" /><span>{hasPausedCheckpoint ? "Resume sync" : "Sync now"}</span></button>}
              </div>
            )}
            {status.opened?.canSend && (
              <div className="flex flex-wrap items-center gap-2 pt-1">
                {([["deposit", "Shield", ArrowDownLeft, isSynced], ["send", "Private send", Send, false], ["withdraw", "Unshield", ArrowUpRight, false]] as const).map(([kind, label, Icon, primary]) => (
                  <button key={kind} type="button" className={`${primary ? "cloak-btn-primary" : "cloak-btn-secondary"} inline-flex items-center gap-1.5`} disabled={!onlineAllowed} onClick={() => setActionModal({ kind })}><Icon aria-hidden="true" className="h-3.5 w-3.5" /><span>{label}</span></button>
                ))}
                {status.network === "testChain" && <button type="button" className="cloak-btn-secondary ml-auto" disabled={!onlineAllowed} onClick={() => void runSafe(async () => { setStatus(await shieldedWalletIpc.faucet()); onAnnounce("Added test funds"); })}>Add test funds</button>}
              </div>
            )}
          </SectionCard>

          <div role="tablist" aria-label="Cloak Private Funds sections" className="flex max-w-full overflow-x-auto items-center gap-1 rounded-[8px] bg-subtle border border-hairline p-1">
            {SUB_TABS.map((tab, idx) => {
              const Icon = tab.icon, active = subTab === tab.id;
              return (
                <button key={tab.id} ref={(el) => { tabRefs.current[idx] = el; }} type="button" role="tab" id={`shielded-tab-${tab.id}`} aria-selected={active} aria-controls={`shielded-panel-${tab.id}`} tabIndex={active ? 0 : -1} onKeyDown={(e) => handleTabKeyDown(idx, e)} onClick={() => setSubTab(tab.id)}
                  className={`inline-flex shrink-0 whitespace-nowrap items-center gap-1.5 rounded-[6px] px-3 py-1.5 text-[12.5px] font-medium cursor-pointer transition-colors duration-150 ${active ? "bg-cta text-cta-text" : "bg-transparent text-sec"}`}>
                  <Icon aria-hidden="true" className="h-3.5 w-3.5" /><span>{tab.label}</span>
                </button>
              );
            })}
          </div>

          {subTab === "overview" && (
            <div role="tabpanel" id="shielded-panel-overview" aria-labelledby="shielded-tab-overview" className="space-y-4">
              {status.opened?.canSend && status.snapshot && status.snapshot.public.length > 0 && (
                <SectionCard title="Public funding balances"><div className="flex flex-wrap gap-3">{status.snapshot.public.map((pub) => <div key={pub.token ?? "ETH"} className="rounded-[7px] bg-subtle border border-hairline px-3 py-2 text-[13px] font-medium tabular-nums">{formatShieldedUnits(pub.amount, pub.decimals, pub.symbol)}</div>)}</div></SectionCard>
              )}
              {status.opened && (
                <SectionCard title="Addresses">
                  <div className="space-y-2">
                    <AddressRow label="Private (0zk)" address={status.opened.privateAddress} onCopy={() => void handleCopyWithAutoClear(status.opened!.privateAddress, "Private address", false)} />
                    {status.opened.publicAddress && <AddressRow label="Public (0x)" address={status.opened.publicAddress} onCopy={() => void handleCopyWithAutoClear(status.opened!.publicAddress!, "Public address", false)} />}
                    {stealth?.stealthMetaAddressUri && <AddressRow label="Stealth meta-address" badge="ERC-5564" address={stealth.stealthMetaAddressUri} onCopy={() => void handleCopyWithAutoClear(stealth.stealthMetaAddressUri!, "Stealth meta-address", false)} />}
                  </div>
                </SectionCard>
              )}
              <SectionCard title="ZK Prover Artifacts" subtitle="SHA-256 verified Groth16 proving keys downloaded on demand or pre-warmed ahead of time."
                badge={artifacts ? <StatusPill tone={artifacts.ready ? "green" : "neutral"}>{artifacts.ready ? "Ready" : `${artifacts.cachedCircuits.length}/${artifacts.cachedCircuits.length + artifacts.missingCircuits.length} cached`}</StatusPill> : undefined}
                actions={<button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5" disabled={prewarming || !onlineAllowed || !status.sidecarVerified} onClick={() => void handlePrewarm()}>
                  {prewarming ? <Loader2 aria-hidden="true" className="h-3.5 w-3.5 animate-spin" /> : <Download aria-hidden="true" className="h-3.5 w-3.5" />}
                  <span>{prewarming ? (artifactProg ? `Downloading ${artifactProg.done}/${artifactProg.total}…` : "Pre-warming…") : artifacts?.ready ? "Re-verify" : "Pre-warm"}</span>
                </button>}>
                <p className="text-[12px] text-sec">Pre-warming downloads and SHA-256 verifies proving keys locally so Shield, Private send, and Unshield prove immediately without waiting for downloads.</p>
              </SectionCard>
              <SectionCard title="Recovery phrase & vault" icon={<KeyRound aria-hidden="true" className="h-4 w-4" />} subtitle={clipboardCopy}
                actions={<>
                  {status.opened?.canSend && <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5" disabled={phraseBusy} onClick={() => void handleRevealPhrase()}>{revealedPhrase ? <><EyeOff aria-hidden="true" className="h-3.5 w-3.5" /><span>Hide phrase</span></> : <><Eye aria-hidden="true" className="h-3.5 w-3.5" /><span>{phraseBusy ? "Unlocking…" : "Reveal phrase"}</span></>}</button>}
                  <button type="button" className="cloak-btn-danger inline-flex items-center gap-1.5" onClick={() => setModal("forget")}><Trash2 aria-hidden="true" className="h-3.5 w-3.5" /><span>Forget wallet</span></button>
                </>}>
                {revealedPhrase && (
                  <div className="space-y-3 pt-1">
                    <PhraseGrid words={revealedPhrase.split(" ")} />
                    <div className="flex flex-wrap items-center gap-2">
                      <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5" onClick={() => void handleCopyWithAutoClear(revealedPhrase, "Recovery phrase", true)}><Copy aria-hidden="true" className="h-3.5 w-3.5" /><span>Copy phrase (clears in 30s)</span></button>
                      <button type="button" className="cloak-btn-secondary" onClick={async () => { await shieldedWalletIpc.clearClipboard(); onAnnounce("Cleared wallet clipboard entry"); }}>Clear clipboard now</button>
                    </div>
                  </div>
                )}
              </SectionCard>
              <ShieldedHardwareCustodyCard platform={platform} hasWallet={true} sidecarVerified={status.sidecarVerified} onCopyText={(v, l, s) => void handleCopyWithAutoClear(v, l, s)} onDerived={() => void refreshStatus()} onAnnounce={onAnnounce} />
            </div>
          )}

          {subTab === "privacyPools" && (
            <div role="tabpanel" id="shielded-panel-privacyPools" aria-labelledby="shielded-tab-privacyPools">
              <PrivacyPoolsPanel network={status.network} transportMode={status.transportMode} onlineAllowed={onlineAllowed}
                sidecarVerified={status.sidecarVerified} canSend={Boolean(status.opened?.canSend)}
                syncing={syncing} syncSeq={syncSeq}
                onSwitchNetwork={handleSelectNetwork} onAnnounce={onAnnounce} />
            </div>
          )}

          {subTab === "pool" && (
            <div role="tabpanel" id="shielded-panel-pool" aria-labelledby="shielded-tab-pool" className="space-y-3">
              <TechnicalErrorBanner error={phase2Error} />
              <PoolExplorerSection title="Shielded Pool Explorer" data={phase2.pool} loading={loadingPhase2}
                canSelectAmount={Boolean(status.opened?.canSend)} onlineAllowed={onlineAllowed}
                onRefresh={() => void refreshPhase2()} onSyncNow={() => void handleSync()}
                onSelectAmount={(amt) => setActionModal({ kind: "deposit", initialAmount: amt })} />
            </div>
          )}

          {subTab === "activity" && (
            <section role="tabpanel" id="shielded-panel-activity" aria-labelledby="shielded-tab-activity" className="cloak-card p-5 space-y-4">
              <div className="flex flex-wrap items-center justify-between gap-3">
                <div><h3 className="text-[15px] font-semibold tracking-tight">Activity</h3><p className="text-[12px] text-sec">Exports redact addresses, tx hashes, and memos by default and neutralize CSV spreadsheet formulas.</p></div>
                <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5" disabled={!phase2.activity || phase2.activity.entries.length === 0} onClick={() => { setExp((p) => ({ ...p, unredacted: false })); setModal("export"); }}><Download aria-hidden="true" className="h-3.5 w-3.5" /><span>Export…</span></button>
              </div>
              <div className="flex flex-wrap items-center gap-1.5" role="group" aria-label="Filter activity">
                {ACTIVITY_FILTERS.map(([f, label]) => <button key={f} type="button" aria-pressed={activityFilter === f} onClick={() => setActivityFilter(f)} className={`rounded-[5px] px-2.5 py-1 text-[12px] font-medium cursor-pointer transition-colors duration-150 ${activityFilter === f ? "bg-cta text-cta-text" : "bg-hover text-sec"}`}>{label}</button>)}
              </div>
              {phase2.activity?.status === "unavailable" ? <SubtlePanel className="text-[12.5px] text-sec">{phase2.activity.reason}</SubtlePanel>
                : filteredActivity.length === 0 ? <p className="py-4 text-[13px] text-sec">No activity entries match this filter.</p> : (
                <ul className="divide-y divide-hairline">
                  {filteredActivity.map((e) => {
                    const tone = e.status === "confirmed" ? "green" : e.status === "failed" ? "red" : "amber", Icon = e.kind === "deposit" ? ArrowDownLeft : e.kind === "send" ? Send : ArrowUpRight;
                    return (
                      <li key={e.id} className="flex flex-wrap items-center justify-between gap-3 py-3">
                        <div className="flex items-start gap-2.5 min-w-0">
                          <span className="mt-0.5 inline-flex h-7 w-7 shrink-0 items-center justify-center rounded-[7px] bg-subtle border border-hairline"><Icon aria-hidden="true" className="h-3.5 w-3.5" /></span>
                          <div className="min-w-0"><p className="text-[13px] font-semibold">{e.kind === "deposit" ? "Shield" : e.kind === "withdraw" ? "Unshield" : "Private send"}</p><p className="text-[11.5px] tabular-nums text-sec">{new Date(e.timestamp).toLocaleString()}{e.blockNumber !== null ? ` · Block ${e.blockNumber.toLocaleString()}` : ""}{e.txHash ? ` · ${shortShieldedAddress(e.txHash)}` : ""}</p></div>
                        </div>
                        <div className="flex items-center gap-3">
                          {e.status === "confirmed" ? <span className="text-[11.5px] text-sec">Confirmed</span> : <StatusPill tone={tone} icon={<Clock aria-hidden="true" className="h-3 w-3" />}>{ENTRY_STATUS_LABEL[e.status] ?? e.status}</StatusPill>}
                          <span className="text-[13.5px] font-semibold tabular-nums">{formatShieldedUnits(e.amountUnits, e.decimals, e.symbol)}</span>
                        </div>
                      </li>
                    );
                  })}
                </ul>
              )}
            </section>
          )}
          {subTab === "swaps" && <div role="tabpanel" id="shielded-panel-swaps" aria-labelledby="shielded-tab-swaps"><ShieldedPrivateSwapPanel chains={chains} activeChainId={activeChainId} transportMode={status.transportMode} onlineAllowed={onlineAllowed} sidecarVerified={status.sidecarVerified} canSend={Boolean(status.opened?.canSend)} onCompleted={() => void refreshStatus()} onAnnounce={onAnnounce} /></div>}
          {subTab === "fundAi" && <div role="tabpanel" id="shielded-panel-fundAi" aria-labelledby="shielded-tab-fundAi"><ShieldedFundAiPanel chains={chains} activeChainId={activeChainId} transportMode={status.transportMode} onlineAllowed={onlineAllowed} sidecarVerified={status.sidecarVerified} canSend={Boolean(status.opened?.canSend)} onCopyAddress={(a, l) => void handleCopyWithAutoClear(a, l, false)} onCompleted={() => void refreshStatus()} onAnnounce={onAnnounce} /></div>}
          {subTab === "vaultsAudit" && <div role="tabpanel" id="shielded-panel-vaultsAudit" aria-labelledby="shielded-tab-vaultsAudit"><ShieldedVaultAuditPanel ownPrivateAddress={status.opened?.privateAddress ?? null} onlineAllowed={onlineAllowed} canSend={Boolean(status.opened?.canSend)} onCopyAddress={(a, l) => void handleCopyWithAutoClear(a, l, false)} onCompleted={() => void refreshStatus()} onAnnounce={onAnnounce} /></div>}
        </>
      )}

      <Modal open={modal === "import"} onClose={() => !imp.busy && setModal(null)} title="Add existing wallet" subtitle={`Validated locally before saving to ${vaultName}.`}>
        <form onSubmit={(e) => void handleImportSubmit(e)} className="space-y-4" noValidate>
          <SegmentedControl<"phrase" | "viewingKey"> ariaLabel="Import credential type" value={imp.kind} onChange={(kind) => setImp({ kind, secret: "", busy: false, error: null })} options={[{ value: "phrase", label: "Recovery phrase" }, { value: "viewingKey", label: "Viewing key (read-only)" }]} />
          <FormRow label={imp.kind === "phrase" ? "12-word recovery phrase" : "Viewing key"} htmlFor={importInputId}>
            <input id={importInputId} type="password" autoComplete="off" data-autofocus="true" value={imp.secret} onChange={(e) => setImp((p) => ({ ...p, secret: e.target.value, error: null }))} aria-invalid={imp.error ? "true" : undefined} aria-describedby={imp.error ? importErrorId : undefined} placeholder={imp.kind === "phrase" ? "word1 word2 …" : "0zk…"} className="cloak-input font-mono-cloak w-full" />
            {imp.error && <p id={importErrorId} role="alert" className="text-[12px] text-err">{imp.error}</p>}
          </FormRow>
          <ConfirmActionBar confirmLabel="Add wallet" busyLabel="Validating…" busy={imp.busy} submitType="submit" onCancel={() => setModal(null)} />
        </form>
      </Modal>
      <Modal open={modal === "forget"} onClose={() => setModal(null)} title="Forget this wallet?" subtitle={`Removes local chain state files and the ${vaultName} entry from this ${dev}.`} maxWidth="max-w-md">
        <div className="space-y-4 text-[13px]">
          <p className="text-sec">You will need your 12-word recovery phrase or viewing key to restore this wallet later. On-chain funds are unaffected.</p>
          <div className="flex justify-end gap-2 pt-2"><button type="button" className="cloak-btn-secondary" onClick={() => setModal(null)}>Cancel</button><HoldToConfirmButton className="cloak-btn-danger" onConfirm={handleForgetWallet} holdingLabel="Keep holding…">Hold to Forget Wallet</HoldToConfirmButton></div>
        </div>
      </Modal>
      <Modal open={modal === "export"} onClose={() => !exp.busy && setModal(null)} title="Export activity" subtitle="Redacted by default — sensitive addresses, tx hashes, and memos are masked." maxWidth="max-w-md">
        <div className="space-y-4">
          <SegmentedControl<"csv" | "json"> ariaLabel="Export format" value={exp.format} onChange={(format) => setExp((p) => ({ ...p, format }))} options={[{ value: "csv", label: "CSV spreadsheet" }, { value: "json", label: "JSON receipt" }]} />
          <SubtlePanel className="text-[12px] space-y-1.5 text-sec"><p className="font-medium text-ink">Spreadsheet safety &amp; privacy</p><p>Cells beginning with <code className="font-mono-cloak">=</code>, <code className="font-mono-cloak">+</code>, <code className="font-mono-cloak">-</code>, or <code className="font-mono-cloak">@</code> are neutralized automatically so opening in Excel cannot execute formulas.</p></SubtlePanel>
          <label className="flex items-start gap-2.5 text-[12.5px] cursor-pointer"><input type="checkbox" className="mt-0.5" checked={exp.unredacted} onChange={(e) => setExp((p) => ({ ...p, unredacted: e.target.checked }))} /><span>Include full addresses, transaction hashes, and memos (unredacted)</span></label>
          <div className="flex justify-end gap-2 pt-1">
            <button type="button" className="cloak-btn-secondary" disabled={exp.busy} onClick={() => setModal(null)}>Cancel</button>
            <button type="button" className="cloak-btn-primary inline-flex items-center gap-1.5" disabled={exp.busy} onClick={() => void handleExportActivity()}><Download aria-hidden="true" className="h-3.5 w-3.5" /><span>{exp.busy ? "Saving…" : exp.unredacted ? `Export unredacted ${exp.format.toUpperCase()}` : `Export redacted ${exp.format.toUpperCase()}`}</span></button>
          </div>
        </div>
      </Modal>
      <AnonFundsTermsModal open={modal === "terms"} platform={platform} acceptedAt={termsAcceptedAt} onClose={() => setModal(null)} />
      {actionModal && status.opened && (
        <ShieldedWalletActionModal open={true} kind={actionModal.kind} network={status.network} transportMode={status.transportMode} opened={status.opened} snapshot={status.snapshot}
          buckets={phase2.pool?.buckets ?? []} recentActivity={phase2.activity?.entries ?? []} notes={phase2.notes?.notes ?? []} initialAmount={actionModal.initialAmount}
          syncing={syncing} onSyncNow={() => void handleSync()}
          onClose={() => setActionModal(null)} onCompleted={(nextSnapshot) => { setStatus((p) => (p ? { ...p, snapshot: nextSnapshot } : p)); void refreshPhase2(); }} onAnnounce={onAnnounce} />
      )}
      <ShieldedNotesDrawer open={notesDrawerOpen} data={phase2.notes} loading={loadingPhase2} onRefresh={() => void refreshPhase2()} onClose={() => setNotesDrawerOpen(false)} />
    </div>
  );
}
export default ShieldedWalletView;
