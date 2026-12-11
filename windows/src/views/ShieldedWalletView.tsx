import { lazy, Suspense, useCallback, useEffect, useId, useMemo, useRef, useState, type ReactNode } from "react";
import {
  AlertTriangle, ArrowDownLeft, ArrowLeftRight, ArrowUpRight, BarChart3, Clock, Copy, Download,
  Eye, EyeOff, History, KeyRound, Layers, Loader2, Lock, RefreshCw, Send, Shield, ShieldAlert,
  ShieldCheck, Sparkles, Trash2, Vault,
} from "lucide-react";
import { Disclosure, HoldToConfirmButton, Modal, SegmentedControl, StatusPill } from "../components/Controls";
import { AlertBanner, ConfirmActionBar, FormRow, SectionCard, ShowMoreFooter, SubtlePanel, TechnicalErrorBanner } from "../components/primitives";
import { AnonFundsTermsGateCard, AnonFundsTermsModal } from "../components/TermsGate";
import { SendToPrivateModal } from "../components/SendToPrivateModal";
import { cloakIpc } from "../lib/ipc";
import { formatMicroUsd, type AppStateSnapshot, type CloakBaseWalletDto, type SecretBackingDto } from "../types/cloak";
import type {
  ActivityHistoryResponseDto, Bn254AdvisoryDto, NotesAndUtxosResponseDto, PoolStatsResponseDto,
  ShieldedActionKind, ShieldedActivityEntryDto, ShieldedWalletNetwork, ShieldedWalletStatusDto,
  StealthAddressInfoDto, SupportedChainsResponseDto, TransportMode,
} from "../types/shieldedWallet";
import { FALLBACK_SHIELDED_CHAINS, chainIdToNetworkKey, formatShieldedUnits, networkKeyToChainId, railBadgeLabel, shortShieldedAddress } from "../lib/shieldedWallet";
import { shieldedWalletIpc } from "../lib/shieldedWalletIpc";
import { deviceNoun, secretAccountLabel, secretBackingName, type CloakPlatform } from "../lib/platform";
import { errText, formatDateTime, formatInt } from "../lib/format";
import { useAsyncAction, useTauriEvent } from "../lib/hooks";
import { shouldAutoOpenShieldedWallet } from "../lib/stateHelpers";

const loadSwaps = () => import("../components/ShieldedPrivateSwapPanel");
const PoolExplorerSection = lazy(() => import("../components/PoolExplorerSection").then((m) => ({ default: m.PoolExplorerSection })));
const PrivacyPoolsPanel = lazy(() => import("../components/PrivacyPoolsPanel").then((m) => ({ default: m.PrivacyPoolsPanel })));
const ShieldedWalletActionModal = lazy(() => import("../components/ShieldedWalletActionModal").then((m) => ({ default: m.ShieldedWalletActionModal })));
const ShieldedNotesDrawer = lazy(() => import("../components/ShieldedNotesDrawer").then((m) => ({ default: m.ShieldedNotesDrawer })));
const ShieldedPrivateSwapPanel = lazy(() => loadSwaps().then((m) => ({ default: m.ShieldedPrivateSwapPanel })));
const ShieldedFundAiPanel = lazy(() => loadSwaps().then((m) => ({ default: m.ShieldedFundAiPanel })));
const ShieldedVaultAuditPanel = lazy(() => import("../components/ShieldedVaultAuditPanel").then((m) => ({ default: m.ShieldedVaultAuditPanel })));
const ShieldedHardwareCustodyCard = lazy(() => import("../components/ShieldedHardwareCustodyCard").then((m) => ({ default: m.ShieldedHardwareCustodyCard })));
const ZcashWalletView = lazy(() => import("./ZcashWalletView").then((m) => ({ default: m.ZcashWalletView })));

type SubTab = "overview" | "privacyPools" | "swaps" | "fundAi" | "vaultsAudit" | "pool" | "activity";
type ActiveModal = null | "import" | "forget" | "export" | "terms";
const SUB_TABS: Array<{ id: SubTab; label: string; icon: typeof ShieldCheck }> = [
  { id: "overview", label: "Overview", icon: ShieldCheck }, { id: "privacyPools", label: "Privacy Pools v2", icon: Shield },
  { id: "swaps", label: "Private Swaps", icon: ArrowLeftRight }, { id: "fundAi", label: "Fund Private AI", icon: Sparkles },
  { id: "vaultsAudit", label: "Vaults & Audit", icon: Vault }, { id: "pool", label: "Pool", icon: BarChart3 }, { id: "activity", label: "Activity", icon: History },
];
const PPV2_CHAINS = new Set<number>([1, 8453, 11155111]);
const ACTIVITY_FILTERS = [["all", "All"], ["deposit", "Shielded"], ["send", "Private sends"], ["withdraw", "Unshielded"]] as const;
const ENTRY_STATUS: Record<string, string> = { poi_standby: "POI standby", confirmed: "Confirmed", pending: "Pending", failed: "Failed" };
const RAIL_OPTIONS = [{ value: "evm" as const, label: "EVM Shielded" }, { value: "zcash" as const, label: "Zcash (ZEC)" }];
const TRANSPORT_META: Record<Exclude<TransportMode, "tor">, { pillTone: "amber" | "red" | "neutral"; pillLabel: string; bannerTone: "warn" | "err" | "neutral"; role?: "alert" | "status"; title?: string; body: (dev: string) => string; cta: string; ctaTarget: "cloud" | "general"; Icon: typeof ShieldAlert }> = {
  directDegraded: { pillTone: "amber", pillLabel: "Direct · Degraded", bannerTone: "warn", role: "status", title: "Running without Tor (degraded metadata privacy)", body: () => "Allowlisted RPC, ASP, and POI endpoints can see your IP address while Tor is off.", cta: "Start Tor in Cloud AI", ctaTarget: "cloud", Icon: ShieldAlert },
  torRequiredUnavailable: { pillTone: "red", pillLabel: "Tor required", bannerTone: "err", role: "alert", title: "Network blocked until Tor is running", body: () => "Your security profile requires Tor SOCKS5 routing before Cloak Private Funds can connect.", cta: "Open Cloud AI", ctaTarget: "cloud", Icon: AlertTriangle },
  offline: { pillTone: "neutral", pillLabel: "Offline · Local Only", bannerTone: "neutral", body: (dev) => `Allowed connections is set to Local ${dev} only. Network actions are hard-blocked; saved balances stay readable offline.`, cta: "Allowed connections…", ctaTarget: "general", Icon: Lock },
};

const PhraseBlock = ({ phrase, copyLabel, onCopy, left, extra }: { phrase: string; copyLabel: string; onCopy: () => void; left?: ReactNode; extra?: ReactNode }) => (
  <div className="space-y-3">
    <ol aria-label="Recovery phrase words" className="grid grid-cols-2 sm:grid-cols-3 gap-2 rounded-[8px] bg-subtle border border-hairline p-3">
      {phrase.trim().split(/\s+/).filter(Boolean).map((w, i) => <li key={`${i}-${w}`} className="flex items-center gap-2 rounded-[6px] bg-card border border-hairline px-2.5 py-1.5"><span className="w-5 text-right text-[11px] tabular-nums text-muted">{i + 1}</span><span className="font-mono-cloak text-[12.5px] font-medium">{w}</span></li>)}
    </ol>
    <div className="flex flex-wrap items-center justify-between gap-2">{left}<div className="flex flex-wrap items-center gap-2"><button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5" onClick={onCopy}><Copy aria-hidden="true" className="h-3.5 w-3.5" /><span>{copyLabel}</span></button>{extra}</div></div>
  </div>
);

function WalletModals({ modal, vaultName, dev, entries, onClose, onImported, onForget, onError, onAnnounce }: {
  modal: "import" | "forget" | "export"; vaultName: string; dev: string; entries: ShieldedActivityEntryDto[];
  onClose: () => void; onImported: (next: ShieldedWalletStatusDto) => void; onForget: () => Promise<void>; onError: (m: string) => void; onAnnounce: (m: string) => void;
}) {
  const [imp, setImp] = useState<{ kind: "phrase" | "viewingKey"; secret: string }>({ kind: "phrase", secret: "" });
  const [exp, setExp] = useState<{ format: "csv" | "json"; unredacted: boolean }>({ format: "csv", unredacted: false });
  const id = useId(), errId = useId();
  const impAct = useAsyncAction(async () => {
    if (!imp.secret.trim()) throw new Error(imp.kind === "phrase" ? "Enter your 12-word recovery phrase." : "Enter your viewing key.");
    onImported(await shieldedWalletIpc.importSecret(imp.kind, imp.secret)); onClose(); onAnnounce("Cloak Private Funds wallet imported");
  });
  const expAct = useAsyncAction(async () => { if (await shieldedWalletIpc.exportActivity(exp.format, exp.unredacted, entries)) { onClose(); onAnnounce(`Saved ${exp.unredacted ? "unredacted" : "redacted"} ${exp.format.toUpperCase()} export`); } }, onError);
  if (modal === "import") return (
    <Modal open onClose={() => !impAct.busy && onClose()} title="Add existing wallet" subtitle={`Validated locally before saving to ${vaultName}.`}>
      <form onSubmit={(e) => { e.preventDefault(); if (!impAct.busy) void impAct.run(); }} className="space-y-4" noValidate>
        <SegmentedControl<"phrase" | "viewingKey"> ariaLabel="Import credential type" value={imp.kind} onChange={(kind) => { setImp({ kind, secret: "" }); impAct.clearError(); }} options={[{ value: "phrase", label: "Recovery phrase" }, { value: "viewingKey", label: "Viewing key (read-only)" }]} />
        <FormRow label={imp.kind === "phrase" ? "12-word recovery phrase" : "Viewing key"} htmlFor={id}>
          <input id={id} type="password" autoComplete="off" data-autofocus="true" value={imp.secret} onChange={(e) => { setImp((p) => ({ ...p, secret: e.target.value })); impAct.clearError(); }} aria-invalid={impAct.error ? "true" : undefined} aria-describedby={impAct.error ? errId : undefined} placeholder={imp.kind === "phrase" ? "word1 word2 …" : "0zk…"} className="cloak-input font-mono-cloak w-full" />
          {impAct.error && <p id={errId} role="alert" className="text-[12px] text-err">{impAct.error}</p>}
        </FormRow>
        <ConfirmActionBar confirmLabel="Add wallet" busyLabel="Validating…" busy={impAct.busy} submitType="submit" onCancel={onClose} />
      </form>
    </Modal>
  );
  if (modal === "forget") return (
    <Modal open onClose={onClose} title="Forget this wallet?" subtitle={`Removes local chain state files and the ${vaultName} entry from this ${dev}.`} maxWidth="max-w-md">
      <div className="space-y-4 text-[13px]"><p className="text-sec">You will need your 12-word recovery phrase or viewing key to restore this wallet later. On-chain funds are unaffected.</p><div className="flex justify-end gap-2 pt-2"><button type="button" className="cloak-btn-secondary" onClick={onClose}>Cancel</button><HoldToConfirmButton className="cloak-btn-danger" holdingLabel="Keep holding…" onConfirm={onForget}>Hold to Forget Wallet</HoldToConfirmButton></div></div>
    </Modal>
  );
  return (
    <Modal open onClose={() => !expAct.busy && onClose()} title="Export activity" subtitle="Redacted by default — sensitive addresses, tx hashes, and memos are masked." maxWidth="max-w-md">
      <div className="space-y-4">
        <SegmentedControl<"csv" | "json"> ariaLabel="Export format" value={exp.format} onChange={(format) => setExp((p) => ({ ...p, format }))} options={[{ value: "csv", label: "CSV spreadsheet" }, { value: "json", label: "JSON receipt" }]} />
        <SubtlePanel className="text-[12px] space-y-1.5 text-sec"><p className="font-medium text-ink">Spreadsheet safety &amp; privacy</p><p>Cells beginning with <code className="font-mono-cloak">=</code>, <code className="font-mono-cloak">+</code>, <code className="font-mono-cloak">-</code>, or <code className="font-mono-cloak">@</code> are neutralized automatically so opening in Excel cannot execute formulas.</p></SubtlePanel>
        <label className="flex items-start gap-2.5 text-[12.5px] cursor-pointer"><input type="checkbox" className="mt-0.5" checked={exp.unredacted} onChange={(e) => setExp((p) => ({ ...p, unredacted: e.target.checked }))} /><span>Include full addresses, transaction hashes, and memos (unredacted)</span></label>
        <ConfirmActionBar confirmLabel={exp.unredacted ? `Export unredacted ${exp.format.toUpperCase()}` : `Export redacted ${exp.format.toUpperCase()}`} busyLabel="Saving…" busy={expAct.busy} onCancel={onClose} onConfirm={() => void expAct.run()} />
      </div>
    </Modal>
  );
}

export function ShieldedWalletView({
  platform, secretBacking, termsAccepted, termsAcceptedAt, onStateUpdated, onOpenPrivateCloud, onStartTor, onOpenGeneral, onAnnounce,
}: {
  platform: CloakPlatform; secretBacking?: SecretBackingDto | null; termsAccepted: boolean; termsAcceptedAt: string | null;
  onStateUpdated: (next: AppStateSnapshot) => void; onOpenPrivateCloud: () => void; onStartTor?: () => void; onOpenGeneral: () => void; onAnnounce: (msg: string) => void;
}) {
  const [status, setStatus] = useState<ShieldedWalletStatusDto | null>(null);
  const [phase2, setPhase2] = useState<{ pool: PoolStatsResponseDto | null; notes: NotesAndUtxosResponseDto | null; activity: ActivityHistoryResponseDto | null; chains: SupportedChainsResponseDto | null }>({ pool: null, notes: null, activity: null, chains: null });
  const [phase2Error, setPhase2Error] = useState<string | null>(null), [loadingPhase2, setLoadingPhase2] = useState(false);
  const [stealth, setStealth] = useState<StealthAddressInfoDto | null>(null), [advisory, setAdvisory] = useState<Bn254AdvisoryDto | null>(null), [advisoryOpen, setAdvisoryOpen] = useState(false);
  const [subTab, setSubTab] = useState<SubTab>("overview"), [fundsRail, setFundsRail] = useState<"evm" | "zcash">(() => (import.meta.env.DEV && typeof window !== "undefined" && new URLSearchParams(window.location.search).get("rail") === "zcash" ? "zcash" : "evm")), [syncing, setSyncing] = useState(false), [syncSeq, setSyncSeq] = useState(0);
  const [syncProg, setSyncProg] = useState<{ block: number; target: number } | null>(null), [artifactProg, setArtifactProg] = useState<{ circuit: string; done: number; total: number } | null>(null);
  const [errorMsg, setErrorMsg] = useState<string | null>(null), [notesOpen, setNotesOpen] = useState(false), [modal, setModal] = useState<ActiveModal>(null);
  const [actionModal, setActionModal] = useState<{ kind: ShieldedActionKind; initialAmount?: string } | null>(null);
  const [create, setCreate] = useState<{ active: boolean; phrase: string | null; confirmed: boolean }>({ active: false, phrase: null, confirmed: false });
  const [revealedPhrase, setRevealedPhrase] = useState<string | null>(null), [activityFilter, setActivityFilter] = useState<"all" | "deposit" | "send" | "withdraw">("all"), [activityLimit, setActivityLimit] = useState(50);
  const [fundedWallets, setFundedWallets] = useState<CloakBaseWalletDto[]>([]), [depositModalKind, setDepositModalKind] = useState<CloakBaseWalletDto["kind"] | null>(null);
  const loadFundedWallets = useCallback(() => { void cloakIpc.taskmarketAction<{ wallets: CloakBaseWalletDto[] }>("cloak_base_wallets", {}).then((r) => setFundedWallets((r.wallets ?? []).filter((w) => w.stableMicroUsd > 0 || (w.nativeWei && w.nativeWei !== "0"))), () => {}); }, []);
  useEffect(() => { if (termsAccepted && status?.transportMode === "tor") loadFundedWallets(); }, [termsAccepted, status?.transportMode, loadFundedWallets]);
  const tabRefs = useRef<Array<HTMLButtonElement | null>>([]), phase2SeqRef = useRef(0), statusSeqRef = useRef(0), netSwitchRef = useRef(false);
  const [switchingNet, setSwitchingNet] = useState(false);
  const dev = deviceNoun(platform), sb = status?.secretBacking ?? secretBacking ?? null, vaultDegraded = Boolean(sb?.degradedFallback);
  const vaultName = sb?.backingLabel || secretBackingName(platform), acctLabel = vaultDegraded ? vaultName : secretAccountLabel(platform);

  const refreshPhase2 = useCallback(async () => {
    const seq = ++phase2SeqRef.current; setLoadingPhase2(true); setPhase2Error(null);
    try {
      const [poolR, notesR, actR, chainsR, stealthR, advR] = await Promise.allSettled([shieldedWalletIpc.poolStats(), shieldedWalletIpc.notesAndUtxos(), shieldedWalletIpc.activityHistory(), shieldedWalletIpc.supportedChains(), shieldedWalletIpc.stealthAddress(), shieldedWalletIpc.bn254Advisory()]);
      if (phase2SeqRef.current !== seq) return;
      const errs: string[] = [], take = <T,>(r: PromiseSettledResult<T>, l: string, p: T) => r.status === "fulfilled" ? r.value : (errs.push(`${l}: ${errText(r.reason)}`), p);
      setPhase2((p) => ({ pool: take(poolR, "Pool stats", p.pool), notes: take(notesR, "Notes", p.notes), activity: take(actR, "Activity", p.activity), chains: take(chainsR, "Chains", p.chains) }));
      if (stealthR.status === "fulfilled" && stealthR.value?.stealthMetaAddressUri) setStealth(stealthR.value);
      if (advR.status === "fulfilled" && advR.value?.title) setAdvisory(advR.value);
      if (errs.length) setPhase2Error(errs.join(" · "));
    } finally { if (phase2SeqRef.current === seq) setLoadingPhase2(false); }
  }, []);

  const openAndSync = useCallback(async (next: ShieldedWalletStatusDto, seq: number, forceOpen = false) => {
    if (statusSeqRef.current !== seq) return;
    if (shouldAutoOpenShieldedWallet(next, forceOpen)) {
      try { next = await shieldedWalletIpc.open(); } catch (e) { if (statusSeqRef.current === seq) setErrorMsg(errText(e)); }
      if (statusSeqRef.current !== seq) return;
    }
    setStatus(next); if (next.hasWallet && !next.locked && next.isOpen) void refreshPhase2();
  }, [refreshPhase2]);

  const refreshStatus = useCallback(async (autoOpen = true) => {
    if (!termsAccepted) return;
    const seq = ++statusSeqRef.current;
    try {
      setErrorMsg(null);
      const next = await shieldedWalletIpc.status();
      if (statusSeqRef.current !== seq) return;
      if (autoOpen) await openAndSync(next, seq); else setStatus(next);
    } catch (err) { if (statusSeqRef.current === seq) setErrorMsg(errText(err)); }
  }, [termsAccepted, openAndSync]);

  useEffect(() => { if (termsAccepted) void refreshStatus(); return () => { setRevealedPhrase(null); void shieldedWalletIpc.clearClipboard().catch(() => {}); }; }, [termsAccepted, refreshStatus]);
  useTauriEvent(shieldedWalletIpc.onProgress, (e) => {
    if (e.kind === "block") setSyncProg({ block: e.block, target: e.target });
    if (e.kind === "artifact") setArtifactProg({ circuit: e.circuit, done: e.done, total: e.total });
    if (e.kind === "locked") { setRevealedPhrase(null); setSyncing(false); setSyncProg(null); setArtifactProg(null); void refreshStatus(false); }
  });
  const unlockAct = useAsyncAction(async () => { const seq = ++statusSeqRef.current; const n = await shieldedWalletIpc.unlock(); if (statusSeqRef.current !== seq) return; setStatus(n); if (n.isOpen && !n.locked) void refreshPhase2(); onAnnounce("Cloak Private Funds unlocked"); }, setErrorMsg);

  const runSafe = async (fn: () => Promise<void>) => { setErrorMsg(null); try { await fn(); } catch (err) { setErrorMsg(errText(err)); } };
  const prewarmAct = useAsyncAction(async () => { setArtifactProg(null); try { await shieldedWalletIpc.prewarmArtifacts(); await refreshStatus(); onAnnounce("ZK prover artifacts verified & cached"); } finally { setArtifactProg(null); } }, setErrorMsg);
  const newPhraseAct = useAsyncAction(async () => {
    setCreate({ active: true, phrase: null, confirmed: false });
    try { setCreate({ active: true, phrase: await shieldedWalletIpc.newPhrase(), confirmed: false }); }
    catch (err) { setCreate({ active: false, phrase: null, confirmed: false }); throw err; }
  }, setErrorMsg);
  const createAct = useAsyncAction(async () => {
    if (!create.phrase || !create.confirmed) return;
    const seq = ++statusSeqRef.current;
    const n = await shieldedWalletIpc.create(create.phrase);
    setCreate({ active: false, phrase: null, confirmed: false });
    if (statusSeqRef.current !== seq) return;
    setStatus(n); if (n.isOpen && !n.locked) void refreshPhase2(); onAnnounce(`Wallet saved to ${vaultName}`);
  }, setErrorMsg);
  const phraseAct = useAsyncAction(async () => { setRevealedPhrase(await shieldedWalletIpc.revealPhrase()); }, setErrorMsg);

  const handleSelectNet = (net: ShieldedWalletNetwork) => {
    if (netSwitchRef.current) return;
    netSwitchRef.current = true; setSwitchingNet(true);
    const seq = ++statusSeqRef.current; phase2SeqRef.current += 1;
    setRevealedPhrase(null); setStealth(null); setSyncing(false); setSyncProg(null); setArtifactProg(null);
    void runSafe(async () => {
      try {
        const next = await shieldedWalletIpc.setNetwork(net);
        await openAndSync(next, seq, true);
        if (statusSeqRef.current === seq) onAnnounce(`Cloak Private Funds network switched to ${net}`);
      } finally { netSwitchRef.current = false; setSwitchingNet(false); }
    });
  };
  const handleSync = async () => {
    if (syncing || netSwitchRef.current) return;
    const seq = ++statusSeqRef.current; setSyncing(true); setSyncProg(null);
    try {
      await runSafe(async () => {
        const next = await shieldedWalletIpc.sync();
        if (statusSeqRef.current !== seq) return;
        setStatus(next); await refreshPhase2();
        if (statusSeqRef.current !== seq) return;
        setSyncSeq((n) => n + 1); onAnnounce("Cloak Private Funds synced");
      });
    } finally {
      if (statusSeqRef.current === seq) { setSyncing(false); setSyncProg(null); }
    }
  };
  const copySecret = (v: string, l: string, sens: boolean) => void shieldedWalletIpc.copySecret(v, sens).then((s) => onAnnounce(`${l} copied (auto-clears in ${s}s)`), (e) => onAnnounce(errText(e)));
  const onTabKey = (i: number, e: React.KeyboardEvent) => {
    const next = e.key === "ArrowRight" ? (i + 1) % SUB_TABS.length : e.key === "ArrowLeft" ? (i - 1 + SUB_TABS.length) % SUB_TABS.length : e.key === "Home" ? 0 : e.key === "End" ? SUB_TABS.length - 1 : -1;
    if (next >= 0) { e.preventDefault(); setSubTab(SUB_TABS[next].id); tabRefs.current[next]?.focus(); }
  };

  const lockedNotes = useMemo(() => (phase2.notes?.notes ?? []).filter((n) => n.lockState !== "spendable").length, [phase2.notes]);
  const filteredActivity = useMemo(() => { const all = phase2.activity?.entries ?? []; return activityFilter === "all" ? all : all.filter((e) => e.kind === activityFilter); }, [phase2.activity, activityFilter]);
  useEffect(() => { setActivityLimit(50); }, [activityFilter]);
  const railSwitcher = <SegmentedControl<"evm" | "zcash"> ariaLabel="Private Funds rail" value={fundsRail} onChange={setFundsRail} options={RAIL_OPTIONS} />;

  if (!termsAccepted) return (
    <div className="mx-auto max-w-[880px] space-y-5 pb-16">
      <header className="space-y-1"><div className="flex flex-wrap items-center gap-2"><h1 className="text-[22px] font-semibold tracking-tight">Cloak Private Funds</h1><StatusPill tone="amber">Beta</StatusPill></div><p className="text-[12.5px] text-sec">Self-custodial RAILGUN v2 and Privacy Pools v2 shielded balances over Tor.</p></header>
      <AnonFundsTermsGateCard platform={platform} onAccepted={onStateUpdated} onAnnounce={onAnnounce} />
    </div>
  );
  if (!status && fundsRail === "evm") return <div role="status" className="mx-auto flex max-w-[880px] items-center gap-2 py-12 text-[13px] text-sec"><Loader2 aria-hidden="true" className="h-4 w-4 animate-spin" /><span>Loading Cloak Private Funds…</span></div>;
  if (fundsRail === "zcash") return (
    <div className="mx-auto max-w-[880px] space-y-5 pb-16">
      <header className="flex flex-wrap items-center justify-between gap-3"><div className="flex items-center gap-2"><h1 className="text-[22px] font-semibold tracking-tight">Cloak Private Funds</h1><StatusPill tone="amber">Beta</StatusPill></div>{railSwitcher}</header>
      <Suspense fallback={null}><ZcashWalletView platform={platform} onOpenPrivateCloud={onOpenPrivateCloud} onStartTor={onStartTor} onOpenGeneral={onOpenGeneral} onAnnounce={onAnnounce} /></Suspense>
    </div>
  );
  if (!status) return null;
  if (status.locked) return (
    <div className="mx-auto max-w-[640px] space-y-4 py-8"><section className="cloak-card p-6 text-center space-y-3">
      <Lock aria-hidden="true" className="mx-auto h-8 w-8 text-sec" /><h1 className="text-[18px] font-semibold">Private Funds Locked</h1>
      <p className="text-[12.5px] text-sec">{status.lockReason ?? "Locked after sleep or 60 minutes of inactivity."}</p>
      <p className="text-[12px] text-muted">Your keys remain sealed in {vaultName} — no seed phrase or viewing key needed.</p>
      <TechnicalErrorBanner error={errorMsg} />
      <button type="button" className="cloak-btn-primary" disabled={unlockAct.busy} onClick={() => void unlockAct.run()}>{unlockAct.busy ? "Unlocking…" : platform === "windows" ? "Unlock with Windows Hello" : "Unlock with System Authentication"}</button>
    </section></div>
  );

  const chains = phase2.chains?.chains ?? FALLBACK_SHIELDED_CHAINS;
  const selectableChains = chains.filter((c) => c.chainId !== 31337 && (c.hasNativeRailgunPool || PPV2_CHAINS.has(c.chainId)));
  const bridgeChains = chains.filter((c) => !c.hasNativeRailgunPool && !PPV2_CHAINS.has(c.chainId));
  const onlineAllowed = status.transportMode === "tor" || status.transportMode === "directDegraded", activeChainId = networkKeyToChainId(status.network);
  const tMeta = status.transportMode === "tor" ? null : TRANSPORT_META[status.transportMode], TransportIcon = tMeta?.Icon ?? null;
  const cpBlock = status.opened?.syncedCheckpointBlock ?? null, isSynced = Boolean(status.snapshot), hasPaused = !isSynced && cpBlock !== null && cpBlock > 0, artifacts = status.opened?.artifacts ?? null;
  const addressItems = status.opened ? ([["Private (0zk)", "Private address", status.opened.privateAddress], status.opened.publicAddress ? ["Public (0x)", "Public address", status.opened.publicAddress] : null, stealth?.stealthMetaAddressUri ? ["Stealth meta-address", "Stealth meta-address", stealth.stealthMetaAddressUri, "ERC-5564"] : null].filter(Boolean) as Array<[string, string, string, string?]>) : [];

  return (
    <div className="mx-auto max-w-[880px] space-y-5 pb-16">
      <header className="flex flex-wrap items-start justify-between gap-3">
        <div className="space-y-1">
          <div className="flex flex-wrap items-center gap-2"><h1 className="text-[22px] font-semibold tracking-tight">Cloak Private Funds</h1><StatusPill tone="amber">Beta</StatusPill>{status.network === "testChain" && <StatusPill tone="amber">Test funds</StatusPill>}</div>
          <p className="text-[12.5px] text-sec">{status.transportMode === "tor" ? "Private shielded balances routed through Tor (RAILGUN v2 & Privacy Pools v2)." : `Private shielded balances sealed locally in ${vaultName}.`}</p>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          {railSwitcher}
          <button type="button" className="cloak-btn-secondary text-[12px]" onClick={() => setModal("terms")}>Beta Terms…</button>
          {tMeta && TransportIcon && <StatusPill tone={tMeta.pillTone} icon={<TransportIcon aria-hidden="true" className="h-3 w-3" />}>{tMeta.pillLabel}</StatusPill>}
          {status.hasWallet && (syncing
            ? <button type="button" className="cloak-btn-secondary" onClick={async () => { const seq = ++statusSeqRef.current; setSyncing(false); setSyncProg(null); const closed = await shieldedWalletIpc.close().catch(() => null); onAnnounce("Paused sync (checkpoint preserved)"); if (closed && statusSeqRef.current === seq) setStatus(closed); else void refreshStatus(false); }}>Pause sync</button>
            : <button type="button" className="cloak-btn-primary inline-flex items-center gap-1.5" disabled={!onlineAllowed || !status.sidecarVerified || switchingNet} onClick={() => void handleSync()}><RefreshCw aria-hidden="true" className="h-3.5 w-3.5" /><span>{hasPaused ? "Resume" : "Sync"}</span></button>)}
        </div>
      </header>
      {tMeta && TransportIcon && <AlertBanner tone={tMeta.bannerTone} role={tMeta.role} icon={<TransportIcon aria-hidden="true" className="h-4 w-4" />} title={tMeta.title} actions={<div className="flex flex-wrap items-center gap-1.5">{tMeta.ctaTarget === "cloud" && onStartTor && <button type="button" className="cloak-btn-primary" onClick={onStartTor}>Start Tor</button>}<button type="button" className="cloak-btn-secondary" onClick={tMeta.ctaTarget === "cloud" ? onOpenPrivateCloud : onOpenGeneral}>{tMeta.cta}</button></div>}><p className="text-sec">{tMeta.body(dev)}</p></AlertBanner>}
      {vaultDegraded && <AlertBanner tone="warn" role="alert" title={vaultName}><p className="text-sec">{sb?.warning || "OS keyring is unavailable; your recovery phrase is sealed with an owner-only local key file rather than your system keyring."}</p></AlertBanner>}
      {!status.sidecarVerified && status.sidecarMessage && <AlertBanner tone="warn" role="alert" title="Engine binary not staged or SHA-256 unverified"><p className="text-sec">{status.sidecarMessage}</p></AlertBanner>}
      <TechnicalErrorBanner error={errorMsg} />

      <section className="cloak-card p-4 space-y-3" aria-label="Multi-chain network switcher">
        <div>
          <p className="text-[13px] font-semibold">Network &amp; Multi-Chain Rails</p>
          <p className="text-[12px] tabular-nums text-sec">{syncing && syncProg ? `Syncing block ${formatInt(syncProg.block)} of ${formatInt(syncProg.target)}…` : syncing ? "Syncing shielded Merkle tree…" : status.snapshot ? `Block ${formatInt(status.snapshot.block)}${status.savedAt ? ` · Saved ${formatDateTime(status.savedAt)}` : ""}` : hasPaused ? `Paused at block ${formatInt(cpBlock!)} — click Resume to continue` : "Not synced yet"}</p>
        </div>
        <div role="radiogroup" aria-label="Cloak Private Funds chain" className="flex flex-wrap items-center gap-1.5">
          {selectableChains.map((c) => { const netKey = chainIdToNetworkKey(c.chainId), sel = status.network === netKey, ppv2 = PPV2_CHAINS.has(c.chainId); return <button key={c.chainId} type="button" role="radio" aria-checked={sel} disabled={switchingNet} onClick={() => handleSelectNet(netKey)} className={`inline-flex items-center gap-1.5 rounded-[7px] px-2.5 py-1.5 text-[12px] font-medium cursor-pointer transition-colors duration-150 disabled:opacity-50 ${sel ? "bg-cta text-cta-text" : "bg-subtle border border-hairline text-ink"}`}><span>{c.name}</span><span className={`rounded px-1 py-0.5 text-[10px] font-semibold ${sel ? "bg-cta-text/15 border border-cta-text/25 text-cta-text" : ppv2 && !c.hasNativeRailgunPool ? "bg-info-bg text-info" : "bg-ok-bg text-ok"}`}>{c.hasNativeRailgunPool && ppv2 ? "RAILGUN · PPv2" : c.hasNativeRailgunPool ? "RAILGUN" : "Privacy Pools v2"}</span></button>; })}
          <button type="button" role="radio" aria-checked={status.network === "testChain"} disabled={switchingNet} onClick={() => handleSelectNet("testChain")} className={`inline-flex items-center gap-1 rounded-[7px] px-2.5 py-1.5 text-[12px] font-medium cursor-pointer transition-colors duration-150 disabled:opacity-50 ${status.network === "testChain" ? "bg-cta text-cta-text" : "bg-subtle border border-hairline text-sec"}`}><span>Test chain</span></button>
        </div>
        {bridgeChains.length > 0 && <div className="flex flex-wrap items-center gap-1.5 text-[11.5px] text-sec"><span>Bridge &amp; Private AI destinations:</span>{bridgeChains.map((c) => { const tags = c.availableRails.filter((r) => r !== "direct").slice(0, 2).map(railBadgeLabel); return <span key={c.chainId} className="inline-flex items-center gap-1 rounded-[6px] bg-subtle border border-hairline px-2 py-0.5 text-[11px]"><strong className="text-ink">{c.name}</strong>{tags.length > 0 && <span>({tags.join(" · ")})</span>}</span>; })}</div>}
      </section>

      <Disclosure title={advisory?.title ?? "BN254 cryptography advisory (Dec 6, 2026)"} subtitle="Keep shielded balances modest while non-BN254 and post-quantum proving matures" open={advisoryOpen} onToggle={() => setAdvisoryOpen((v) => !v)}>
        <div className="space-y-2 text-[12px] leading-relaxed text-sec">
          <p>{advisory?.summary ?? "Ethereum Foundation researchers noted reduced classical security margin on the BN254 curve used by RAILGUN v2 and Privacy Pools v2. No exploit is known and modest deposits remain low-risk."}</p>
          <p>{advisory?.guidance ?? "Keep shielded balances modest. Standard ETH/ERC-20, Base x402, and Tempo MPP rails are unaffected."}</p>
          {advisory?.migrationStatus && <p className="text-[11.5px] text-muted">{advisory.migrationStatus}</p>}
        </div>
      </Disclosure>

      <Suspense fallback={null}>
        {!status.hasWallet ? (
          create.active ? (
            <SectionCard title="Back up your 12-word recovery phrase" subtitle="Write these words down offline. Anyone who has them can spend from this wallet, and Regents Cloak cannot recover them." className="p-5 space-y-4">
              {create.phrase ? <>
                <PhraseBlock phrase={create.phrase} copyLabel="Copy (clears in 30s)" onCopy={() => copySecret(create.phrase!, "Recovery phrase", true)} left={<label className="inline-flex items-center gap-2 text-[13px] cursor-pointer"><input type="checkbox" checked={create.confirmed} onChange={(e) => setCreate((p) => ({ ...p, confirmed: e.target.checked }))} /><span>I wrote these 12 words down safely</span></label>} />
                <ConfirmActionBar confirmLabel="Save to local vault" busyLabel="Saving…" busy={createAct.busy} disabled={!create.confirmed || createAct.busy} onCancel={() => !createAct.busy && setCreate({ active: false, phrase: null, confirmed: false })} onConfirm={() => { if (!createAct.busy) void createAct.run(); }} />
              </> : <div role="status" className="flex items-center gap-2 py-6 text-[13px] text-sec"><Loader2 aria-hidden="true" className="h-4 w-4 animate-spin" /><span>Generating recovery phrase inside isolated engine…</span></div>}
            </SectionCard>
          ) : (
            <div className="space-y-4">
              <section className="cloak-card p-8 text-center space-y-4">
                <div className="mx-auto inline-flex h-12 w-12 items-center justify-center rounded-[12px] bg-subtle border border-hairline"><Lock aria-hidden="true" className="h-6 w-6" /></div>
                <div className="mx-auto max-w-md space-y-1.5"><h2 className="text-[16px] font-semibold tracking-tight">Hold and send USDC and ETH privately</h2><p className="text-[13px] text-sec">{vaultDegraded ? `OS keyring unavailable — keys use ${vaultName} on this ${dev}.` : `Keys stay sealed to ${acctLabel} (${vaultName}) and never leave this ${dev}.`}</p></div>
                <div className="flex flex-wrap items-center justify-center gap-2.5 pt-1">
                  <button type="button" className="cloak-btn-primary" disabled={!status.sidecarVerified || newPhraseAct.busy || create.active} onClick={() => { if (!newPhraseAct.busy && !create.active) void newPhraseAct.run(); }}>Create wallet</button>
                  <button type="button" className="cloak-btn-secondary" disabled={!status.sidecarVerified} onClick={() => setModal("import")}>Add existing</button>
                </div>
              </section>
              <ShieldedHardwareCustodyCard platform={platform} hasWallet={false} sidecarVerified={status.sidecarVerified} onCopyText={copySecret} onDerived={() => void refreshStatus()} onAnnounce={onAnnounce} />
            </div>
          )
        ) : (
          <>
            <SectionCard title="Private balance" subtitle="Spendable shielded balance vs. funds awaiting Private Proof of Innocence" className="p-5 space-y-4"
              badge={status.opened && !status.opened.canSend ? <StatusPill tone="neutral">View only</StatusPill> : undefined}
              actions={<button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5" onClick={() => setNotesOpen(true)}><Layers aria-hidden="true" className="h-3.5 w-3.5" /><span>UTXOs &amp; Locked Notes</span>{lockedNotes > 0 && <span className="rounded-full bg-warn-bg px-1.5 py-0.5 text-[10.5px] font-semibold tabular-nums text-warn">{formatInt(lockedNotes)} locked</span>}</button>}>
              {status.snapshot?.private.length ? (
                <div className="grid gap-3 sm:grid-cols-2">{status.snapshot.private.map((b, i) => <div key={b.token} className={`min-w-0 rounded-[8px] border border-hairline p-3.5 space-y-1.5 ${i === 0 ? "bg-subtle" : "bg-card"}`}><p className="text-[11.5px] font-medium text-sec [overflow-wrap:anywhere]">{b.symbol} · Spendable</p><p className="text-[20px] font-semibold tracking-tight tabular-nums [overflow-wrap:anywhere]">{formatShieldedUnits(b.available, b.decimals, b.symbol)}</p>{b.pending !== "0" && <div className="flex flex-wrap items-center gap-2 pt-1 text-[12px]"><StatusPill tone="amber" icon={<Clock aria-hidden="true" className="h-3 w-3" />}>POI pending</StatusPill><span className="tabular-nums text-sec [overflow-wrap:anywhere]">+{formatShieldedUnits(b.pending, b.decimals, b.symbol)}</span></div>}</div>)}</div>
              ) : <SubtlePanel className="flex flex-wrap items-center justify-between gap-3 p-3.5"><p className="text-[13px] text-sec">{hasPaused ? `Sync paused at block ${formatInt(cpBlock!)}. Resume to reveal private balances.` : "Sync to reveal private balances on this network."}</p>{!syncing && <button type="button" className="cloak-btn-primary inline-flex items-center gap-1.5 shrink-0" disabled={!onlineAllowed || !status.sidecarVerified} onClick={() => void handleSync()}><RefreshCw aria-hidden="true" className="h-3.5 w-3.5" /><span>{hasPaused ? "Resume sync" : "Sync now"}</span></button>}</SubtlePanel>}
              {status.opened?.canSend && (
                <div className="flex flex-wrap items-center gap-2 pt-1">
                  {([["deposit", "Shield", ArrowDownLeft, isSynced], ["send", "Private send", Send, false], ["withdraw", "Unshield", ArrowUpRight, false]] as const).map(([kind, label, Icon, primary]) => <button key={kind} type="button" className={`${primary ? "cloak-btn-primary" : "cloak-btn-secondary"} inline-flex items-center gap-1.5`} disabled={!onlineAllowed} onClick={() => setActionModal({ kind })}><Icon aria-hidden="true" className="h-3.5 w-3.5" /><span>{label}</span></button>)}
                  {status.network === "testChain" && <button type="button" className="cloak-btn-secondary ml-auto" disabled={!onlineAllowed} onClick={() => void runSafe(async () => { setStatus(await shieldedWalletIpc.faucet()); onAnnounce("Added test funds"); })}>Add test funds</button>}
                </div>
              )}
            </SectionCard>

            <div role="tablist" aria-label="Cloak Private Funds sections" className="flex max-w-full overflow-x-auto items-center gap-1 rounded-[8px] bg-subtle border border-hairline p-1">
              {SUB_TABS.map((t, i) => { const Icon = t.icon, active = subTab === t.id; return <button key={t.id} ref={(el) => { tabRefs.current[i] = el; }} type="button" role="tab" id={`shielded-tab-${t.id}`} aria-selected={active} aria-controls={`shielded-panel-${t.id}`} tabIndex={active ? 0 : -1} onKeyDown={(e) => onTabKey(i, e)} onClick={() => setSubTab(t.id)} className={`inline-flex shrink-0 whitespace-nowrap items-center gap-1.5 rounded-[6px] px-3 py-1.5 text-[12.5px] font-medium cursor-pointer ${active ? "bg-cta text-cta-text shadow-[0_1px_2px_rgba(0,0,0,0.14)]" : "bg-transparent text-sec hover:bg-hover hover:text-ink"}`}><Icon aria-hidden="true" className="h-3.5 w-3.5" /><span>{t.label}</span></button>; })}
            </div>

            <div key={subTab} role="tabpanel" id={`shielded-panel-${subTab}`} aria-labelledby={`shielded-tab-${subTab}`} className="cloak-tab-panel space-y-4">
              {subTab === "overview" && <>
                {status.opened?.canSend && status.snapshot?.public.length ? <SectionCard title="Public funding balances"><div className="flex flex-wrap gap-3">{status.snapshot.public.map((p) => <div key={p.token ?? "ETH"} className="rounded-[7px] bg-subtle border border-hairline px-3 py-2 text-[13px] font-medium tabular-nums">{formatShieldedUnits(p.amount, p.decimals, p.symbol)}</div>)}</div></SectionCard> : null}
                {status.opened?.canSend && fundedWallets.length > 0 && (
                  <SectionCard title="Deposit from Work & Cloud Wallets" subtitle="2-step deposit over Tor: Step 1 transfers publicly to your staging 0x address; Step 2 shields into Privacy Pools v2 or RAILGUN (required for privacy)." actions={<button type="button" className="cloak-btn-secondary text-[12px]" onClick={loadFundedWallets}>Refresh</button>}>
                    <div className="space-y-2">{fundedWallets.map((w) => (
                      <div key={w.kind} className="flex flex-wrap items-center justify-between gap-2 rounded-[7px] bg-subtle border border-hairline px-3 py-2 text-[12.5px]">
                        <div className="min-w-0"><div className="flex items-center gap-1.5"><span className="font-medium">{w.label}</span><StatusPill tone={w.group === "work" ? "green" : "blue"}>{w.group === "work" ? "Work" : "Cloud"}</StatusPill></div><code className="font-mono-cloak text-[11.5px] text-sec">{shortShieldedAddress(w.address)}</code></div>
                        <div className="flex items-center gap-2.5"><span className="font-semibold tabular-nums">{formatMicroUsd(w.stableMicroUsd)} USDC</span><button type="button" className="cloak-btn-primary text-[12px]" onClick={() => setDepositModalKind(w.kind)}>Deposit…</button></div>
                      </div>
                    ))}</div>
                  </SectionCard>
                )}
                {addressItems.length > 0 && (
                  <SectionCard title="Addresses"><div className="space-y-2">{addressItems.map(([label, copyLbl, addr, badge]) => (
                    <div key={label} className="flex items-center justify-between gap-3 rounded-[7px] bg-subtle border border-hairline px-3 py-2">
                      <div className="min-w-0"><div className="flex items-center gap-1.5"><p className="text-[11.5px] text-sec">{label}</p>{badge && <span className="rounded bg-card border border-hairline px-1.5 py-0.5 text-[10px] font-medium text-muted">{badge}</span>}</div><code className="font-mono-cloak text-[12.5px]" title={addr}>{shortShieldedAddress(addr)}</code></div>
                      <button type="button" aria-label={`Copy ${label} address`} className="cloak-btn-secondary inline-flex items-center gap-1.5 shrink-0" onClick={() => copySecret(addr, copyLbl, false)}><Copy aria-hidden="true" className="h-3.5 w-3.5" /><span>Copy</span></button>
                    </div>
                  ))}</div></SectionCard>
                )}
                <SectionCard title="ZK Prover Artifacts" subtitle="SHA-256 verified Groth16 proving keys downloaded on demand or pre-warmed ahead of time." badge={artifacts ? <StatusPill tone={artifacts.ready ? "green" : "neutral"}>{artifacts.ready ? "Ready" : `${artifacts.cachedCircuits.length}/${artifacts.cachedCircuits.length + artifacts.missingCircuits.length} cached`}</StatusPill> : undefined}
                  actions={<button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5" disabled={prewarmAct.busy || !onlineAllowed || !status.sidecarVerified} onClick={() => void prewarmAct.run()}>{prewarmAct.busy ? <Loader2 aria-hidden="true" className="h-3.5 w-3.5 animate-spin" /> : <Download aria-hidden="true" className="h-3.5 w-3.5" />}<span>{prewarmAct.busy ? (artifactProg ? `Downloading ${artifactProg.done}/${artifactProg.total}…` : "Pre-warming…") : artifacts?.ready ? "Re-verify" : "Pre-warm"}</span></button>}>
                  <p className="text-[12px] text-sec">Pre-warming downloads and SHA-256 verifies proving keys locally so Shield, Private send, and Unshield prove immediately without waiting for downloads.</p>
                  <a href="https://github.com/kassandraoftroy/kohaku-artifacts/tree/98e6a5255ae4a12bcc1fdaa8ba3bfcf2e805166d/artifacts" target="_blank" rel="noreferrer" className="mt-1.5 block font-mono-cloak text-[11px] text-sec underline break-all hover:text-ink">https://github.com/kassandraoftroy/kohaku-artifacts/tree/98e6a5255ae4a12bcc1fdaa8ba3bfcf2e805166d/artifacts</a>
                </SectionCard>
                <SectionCard title="Recovery phrase & vault" icon={<KeyRound aria-hidden="true" className="h-4 w-4" />} subtitle={platform === "windows" ? "Hidden by default. Copied secrets are excluded from Windows Clipboard History and cleared after 30 seconds." : "Hidden by default. Copied secrets are automatically cleared from your clipboard after 30 seconds."}
                  actions={<>{status.opened?.canSend && <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5" disabled={phraseAct.busy} onClick={() => revealedPhrase ? setRevealedPhrase(null) : void phraseAct.run()}>{revealedPhrase ? <><EyeOff aria-hidden="true" className="h-3.5 w-3.5" /><span>Hide phrase</span></> : <><Eye aria-hidden="true" className="h-3.5 w-3.5" /><span>{phraseAct.busy ? "Unlocking…" : "Reveal phrase"}</span></>}</button>}<button type="button" className="cloak-btn-danger inline-flex items-center gap-1.5" onClick={() => setModal("forget")}><Trash2 aria-hidden="true" className="h-3.5 w-3.5" /><span>Forget wallet</span></button></>}>
                  {revealedPhrase && <div className="pt-1"><PhraseBlock phrase={revealedPhrase} copyLabel="Copy phrase (clears in 30s)" onCopy={() => copySecret(revealedPhrase, "Recovery phrase", true)} extra={<button type="button" className="cloak-btn-secondary" onClick={async () => { await shieldedWalletIpc.clearClipboard(); onAnnounce("Cleared wallet clipboard entry"); }}>Clear clipboard now</button>} /></div>}
                </SectionCard>
                <ShieldedHardwareCustodyCard platform={platform} hasWallet sidecarVerified={status.sidecarVerified} onCopyText={copySecret} onDerived={() => void refreshStatus()} onAnnounce={onAnnounce} />
              </>}
              {subTab === "privacyPools" && <PrivacyPoolsPanel network={status.network} transportMode={status.transportMode} onlineAllowed={onlineAllowed} sidecarVerified={status.sidecarVerified} canSend={Boolean(status.opened?.canSend)} ownDepositAddress={status.opened?.publicAddress ?? null} syncing={syncing} syncSeq={syncSeq} onSwitchNetwork={handleSelectNet} onAnnounce={onAnnounce} />}
              {subTab === "pool" && <><TechnicalErrorBanner error={phase2Error} /><PoolExplorerSection title="Shielded Pool Explorer" data={phase2.pool} loading={loadingPhase2} canSelectAmount={Boolean(status.opened?.canSend)} onlineAllowed={onlineAllowed} onRefresh={() => void refreshPhase2()} onSyncNow={() => void handleSync()} onSelectAmount={(amt) => setActionModal({ kind: "deposit", initialAmount: amt })} /></>}
              {subTab === "activity" && (
                <SectionCard title="Activity" subtitle="Exports redact addresses, tx hashes, and memos by default and neutralize CSV spreadsheet formulas." className="p-5 space-y-4"
                  actions={<button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5" disabled={!phase2.activity?.entries.length} onClick={() => setModal("export")}><Download aria-hidden="true" className="h-3.5 w-3.5" /><span>Export…</span></button>}>
                  <div className="flex flex-wrap items-center gap-1.5" role="group" aria-label="Filter activity">{ACTIVITY_FILTERS.map(([f, l]) => <button key={f} type="button" aria-pressed={activityFilter === f} onClick={() => setActivityFilter(f)} className={`rounded-[5px] px-2.5 py-1 text-[12px] font-medium cursor-pointer transition-colors duration-150 ${activityFilter === f ? "bg-cta text-cta-text" : "bg-hover text-sec"}`}>{l}</button>)}</div>
                  {phase2.activity?.status === "unavailable" ? <SubtlePanel className="text-[12.5px] text-sec">{phase2.activity.reason}</SubtlePanel> : !filteredActivity.length ? <p className="py-4 text-[13px] text-sec">No activity entries match this filter.</p> : (
                    <>
                      <ul className="divide-y divide-hairline">{filteredActivity.slice(0, activityLimit).map((e) => { const tone = e.status === "confirmed" ? "green" : e.status === "failed" ? "red" : "amber", Icon = e.kind === "deposit" ? ArrowDownLeft : e.kind === "send" ? Send : ArrowUpRight; return (
                        <li key={e.id} className="flex flex-wrap items-center justify-between gap-3 py-3">
                          <div className="flex items-start gap-2.5 min-w-0 flex-1"><span className="mt-0.5 inline-flex h-7 w-7 shrink-0 items-center justify-center rounded-[7px] bg-subtle border border-hairline"><Icon aria-hidden="true" className="h-3.5 w-3.5" /></span><div className="min-w-0"><p className="text-[13px] font-semibold">{e.kind === "deposit" ? "Shield" : e.kind === "withdraw" ? "Unshield" : "Private send"}</p><p className="text-[11.5px] tabular-nums text-sec [overflow-wrap:anywhere]">{formatDateTime(e.timestamp)}{e.blockNumber !== null ? ` · Block ${formatInt(e.blockNumber)}` : ""}{e.txHash ? ` · ${shortShieldedAddress(e.txHash)}` : ""}</p></div></div>
                          <div className="flex shrink-0 items-center gap-3">{e.status === "confirmed" ? <span className="text-[11.5px] text-sec">Confirmed</span> : <StatusPill tone={tone} icon={<Clock aria-hidden="true" className="h-3 w-3" />}>{ENTRY_STATUS[e.status] ?? e.status}</StatusPill>}<span className="shrink-0 text-[13.5px] font-semibold tabular-nums">{formatShieldedUnits(e.amountUnits, e.decimals, e.symbol)}</span></div>
                        </li>
                      ); })}</ul>
                      <ShowMoreFooter shown={activityLimit} total={filteredActivity.length} onMore={() => setActivityLimit((n) => n + 50)} />
                    </>
                  )}
                </SectionCard>
              )}
              {subTab === "swaps" && <ShieldedPrivateSwapPanel chains={chains} activeChainId={activeChainId} transportMode={status.transportMode} onlineAllowed={onlineAllowed} sidecarVerified={status.sidecarVerified} canSend={Boolean(status.opened?.canSend)} onCompleted={() => void refreshStatus()} onAnnounce={onAnnounce} />}
              {subTab === "fundAi" && <ShieldedFundAiPanel chains={chains} activeChainId={activeChainId} transportMode={status.transportMode} onlineAllowed={onlineAllowed} sidecarVerified={status.sidecarVerified} canSend={Boolean(status.opened?.canSend)} onCopyAddress={(a, l) => copySecret(a, l, false)} onCompleted={() => void refreshStatus()} onAnnounce={onAnnounce} />}
              {subTab === "vaultsAudit" && <ShieldedVaultAuditPanel ownPrivateAddress={status.opened?.privateAddress ?? null} activeChainId={activeChainId} onlineAllowed={onlineAllowed} canSend={Boolean(status.opened?.canSend)} onCopyAddress={(a, l) => copySecret(a, l, false)} onCompleted={() => void refreshStatus()} onAnnounce={onAnnounce} />}
            </div>
          </>
        )}
        {actionModal && status.opened && <ShieldedWalletActionModal open kind={actionModal.kind} network={status.network} transportMode={status.transportMode} opened={status.opened} snapshot={status.snapshot} buckets={phase2.pool?.buckets ?? []} recentActivity={phase2.activity?.entries ?? []} notes={phase2.notes?.notes ?? []} initialAmount={actionModal.initialAmount} syncing={syncing} onSyncNow={() => void handleSync()} onClose={() => setActionModal(null)} onCompleted={(s) => { setStatus((p) => (p ? { ...p, snapshot: s } : p)); void refreshPhase2(); }} onAnnounce={onAnnounce} />}
        {notesOpen && <ShieldedNotesDrawer open data={phase2.notes} loading={loadingPhase2} onRefresh={() => void refreshPhase2()} onClose={() => setNotesOpen(false)} />}
      </Suspense>

      {modal && modal !== "terms" && <WalletModals key={modal} modal={modal} vaultName={vaultName} dev={dev} entries={phase2.activity?.entries ?? []} onClose={() => setModal(null)} onImported={(n) => { statusSeqRef.current += 1; setStatus(n); if (n.isOpen && !n.locked) void refreshPhase2(); }} onForget={() => { const seq = ++statusSeqRef.current; phase2SeqRef.current += 1; setModal(null); setRevealedPhrase(null); setStealth(null); setSyncing(false); setSyncProg(null); return runSafe(async () => { const next = await shieldedWalletIpc.forget(); if (statusSeqRef.current !== seq) return; setStatus(next); setPhase2((p) => ({ ...p, pool: null, notes: null, activity: null })); onAnnounce(`Wallet removed from this ${dev}`); }); }} onError={setErrorMsg} onAnnounce={onAnnounce} />}
      <AnonFundsTermsModal open={modal === "terms"} platform={platform} acceptedAt={termsAcceptedAt} onClose={() => setModal(null)} />
      <SendToPrivateModal open={depositModalKind !== null} initialSourceKind={depositModalKind ?? "taskmarket"} initialDest={status.opened?.publicAddress} torRunning={status.transportMode === "tor"} securityProfile={status.transportMode === "offline" ? "localOnly" : "privateCloud"} onClose={() => setDepositModalKind(null)} onStartTor={onOpenPrivateCloud} onOpenGeneral={onOpenGeneral} onCompleted={({ rail, network, amount }) => { loadFundedWallets(); void handleSelectNet(network); if (rail === "ppv2") setSubTab("privacyPools"); else setActionModal({ kind: "deposit", initialAmount: amount }); }} onAnnounce={onAnnounce} />
    </div>
  );
}
export default ShieldedWalletView;
