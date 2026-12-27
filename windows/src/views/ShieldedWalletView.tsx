import { lazy, Suspense, useCallback, useEffect, useId, useMemo, useRef, useState } from "react";
import {
  ArrowDownLeft, ArrowLeftRight, ArrowUpRight, BarChart3, Clock, Download,
  Eye, EyeOff, History, KeyRound, Layers, Loader2, Send, Shield,
  ShieldCheck, Sparkles, Trash2, Vault,
} from "lucide-react";
import { ChoicePills, Disclosure, Modal, SegmentedControl, StatusPill } from "../components/Controls";
import { OutsideLink } from "../components/Feedback";
import { IntegrationLogo } from "../components/ProviderLogos";
import { AlertBanner, ConfirmActionBar, CopyButton, FormRow, ItemRow, PaginatedList, RefreshButton, SectionCard, SeedPhraseGrid, SubtlePanel, TechnicalErrorBanner } from "../components/primitives";
import { ForgetWalletModal, SeedBackupBlock, TransportStatusBanners, WalletEmptyOrLockedCard } from "../components/WalletPrimitives";
import { AnonFundsTermsGateCard, AnonFundsTermsModal } from "../components/TermsGate";
import { SendToPrivateModal } from "../components/SendToPrivateModal";
import { cloakIpc } from "../lib/ipc";
import { moveRovingFocus } from "../lib/navigation";
import { formatMicroUsd, type AppStateSnapshot, type CloakBaseWalletDto, type SecretBackingDto } from "../types/cloak";
import type {
  ActivityHistoryResponseDto, Bn254AdvisoryDto, NotesAndUtxosResponseDto, PoolStatsResponseDto,
  ShieldedActionKind, ShieldedActivityEntryDto, ShieldedWalletNetwork, ShieldedWalletStatusDto,
  StealthAddressInfoDto, SupportedChainsResponseDto,
} from "../types/shieldedWallet";
import { FALLBACK_SHIELDED_CHAINS, chainIdToNetworkKey, formatShieldedUnits, networkKeyToChainId, railBadgeLabel, shortShieldedAddress } from "../lib/shieldedWallet";
import { shieldedWalletIpc } from "../lib/shieldedWalletIpc";
import { deviceNoun, secretAccountLabel, secretBackingName, type CloakPlatform } from "../lib/platform";
import { errText, formatDateTime, formatInt } from "../lib/format";
import { useActiveScope, useAsyncAction, useGuardedAsync, useSeqGuard, useTauriEvent } from "../lib/hooks";
import { shouldAutoOpenShieldedWallet } from "../lib/stateHelpers";
import { settleAll } from "../lib/uiHelpers";

const loadSwaps = () => import("../components/ShieldedPrivateSwapPanel");
const PoolExplorerSection = lazy(() => import("../components/PoolExplorerSection").then((m) => ({ default: m.PoolExplorerSection })));
const PrivacyPoolsPanel = lazy(() => import("../components/PrivacyPoolsPanel").then((m) => ({ default: m.PrivacyPoolsPanel })));
const ShieldedWalletActionModal = lazy(() => import("../components/ShieldedWalletActionModal").then((m) => ({ default: m.ShieldedWalletActionModal })));
const ShieldedNotesDrawer = lazy(() => import("../components/ShieldedNotesDrawer").then((m) => ({ default: m.ShieldedNotesDrawer })));
const ShieldedPrivateSwapPanel = lazy(() => loadSwaps().then((m) => ({ default: m.ShieldedPrivateSwapPanel })));
const ShieldedFundAiPanel = lazy(() => loadSwaps().then((m) => ({ default: m.ShieldedFundAiPanel })));
const ShieldedVaultAuditPanel = lazy(() => import("../components/ShieldedVaultAuditPanel").then((m) => ({ default: m.ShieldedVaultAuditPanel })));
const ShieldedHardwareCustodyCard = lazy(() => import("../components/ShieldedHardwareCustodyCard").then((m) => ({ default: m.ShieldedHardwareCustodyCard })));
const WalletSignerToolsPanel = lazy(() => import("../components/WalletSignerToolsPanel").then((m) => ({ default: m.WalletSignerToolsPanel })));
const ZcashWalletView = lazy(() => import("./ZcashWalletView").then((m) => ({ default: m.ZcashWalletView })));

type SubTab = "overview" | "privacyPools" | "swaps" | "fundAi" | "signerDeFi" | "vaultsAudit" | "pool" | "activity";
type ActiveModal = null | "import" | "forget" | "export" | "terms";
const SUB_TABS: Array<{ id: SubTab; label: string; icon: typeof ShieldCheck }> = [
  { id: "overview", label: "Overview", icon: ShieldCheck }, { id: "privacyPools", label: "Privacy Pools v2", icon: Shield },
  { id: "swaps", label: "Private Swaps", icon: ArrowLeftRight }, { id: "fundAi", label: "Fund Private AI", icon: Sparkles },
  { id: "signerDeFi", label: "Signer & DeFi", icon: KeyRound }, { id: "vaultsAudit", label: "Vaults & Audit", icon: Vault },
  { id: "pool", label: "Pool", icon: BarChart3 }, { id: "activity", label: "Activity", icon: History },
];
const PPV2_CHAINS = new Set<number>([1, 8453, 11155111]);
const ACTIVITY_FILTERS = [{ value: "all" as const, label: "All" }, { value: "deposit" as const, label: "Shielded" }, { value: "send" as const, label: "Private sends" }, { value: "withdraw" as const, label: "Unshielded" }];
const ENTRY_STATUS: Record<string, string> = { poi_standby: "Pending check", confirmed: "Confirmed", pending: "Pending", failed: "Failed" };
const RAIL_OPTIONS = [{ value: "evm" as const, label: "EVM Shielded" }, { value: "zcash" as const, label: "Zcash (ZEC)" }];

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
    <ForgetWalletModal open title="Forget this wallet?" body={<>Removes local chain state files and the {vaultName} entry from this {dev}. You will need your 12-word recovery phrase or viewing key to restore this wallet later. On-chain funds are unaffected.</>} onConfirm={onForget} onClose={onClose} />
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

type WalletProps = {
  platform: CloakPlatform;
  secretBacking?: SecretBackingDto | null;
  termsAcceptedAt: string | null;
  onOpenPrivateCloud: () => void;
  onStartTor?: () => void;
  onOpenGeneral: () => void;
  onAnnounce: (msg: string) => void;
};

type FundsRail = "evm" | "zcash";

export function ShieldedWalletView({ rail, onSelectRail, termsAccepted, onStateUpdated, ...wallet }: WalletProps & {
  rail: FundsRail | null;
  onSelectRail: (rail: FundsRail) => void;
  termsAccepted: boolean;
  onStateUpdated: (next: AppStateSnapshot) => void;
}) {
  const { platform, onOpenPrivateCloud, onStartTor, onOpenGeneral, onAnnounce } = wallet;
  if (!termsAccepted) return (
    <div className="mx-auto max-w-[880px] space-y-5 pb-16">
      <header className="space-y-1"><div className="flex flex-wrap items-center gap-2"><h1 className="text-[22px] font-semibold tracking-tight">Cloak Private Funds</h1><StatusPill tone="amber">Beta</StatusPill></div><p className="text-[12.5px] text-sec" title="RAILGUN v2 and Privacy Pools v2">Self-custodial private balances over Tor.</p></header>
      <AnonFundsTermsGateCard platform={platform} onAccepted={onStateUpdated} onAnnounce={onAnnounce} />
    </div>
  );

  return (
    <div className="mx-auto max-w-[880px] space-y-5 pb-16">
      <header className="flex flex-wrap items-center justify-between gap-3">
        <div className="flex flex-wrap items-center gap-2">
          <h1 className="text-[22px] font-semibold tracking-tight">Cloak Private Funds</h1>
          <StatusPill tone="amber">Beta</StatusPill>
        </div>
        <SegmentedControl ariaLabel="Private Funds rail" value={rail} onChange={onSelectRail} options={RAIL_OPTIONS} />
      </header>
      {rail === null && (
        <div className="space-y-3">
          <p className="text-sm text-sec"><span dir="auto">Choose a wallet to view its status.</span></p>
          <div className="grid gap-3 sm:grid-cols-2">
            <button type="button" onClick={() => onSelectRail("evm")} className="cloak-card flex flex-col gap-2 p-4 text-start cursor-pointer hover:bg-hover">
              <div className="flex items-center gap-2"><IntegrationLogo id="railgun" className="h-5 w-5 shrink-0" /><IntegrationLogo id="privacyPools" className="h-5 w-5 shrink-0" /></div>
              <span className="text-[14px] font-semibold">EVM Shielded</span>
              <span className="text-[12px] text-sec">RAILGUN and Privacy Pools v2 over Tor</span>
            </button>
            <button type="button" onClick={() => onSelectRail("zcash")} className="cloak-card flex flex-col gap-2 p-4 text-start cursor-pointer hover:bg-hover">
              <IntegrationLogo id="zcash" className="h-5 w-5 shrink-0" />
              <span className="text-[14px] font-semibold">Zcash (ZEC)</span>
              <span className="text-[12px] text-sec">Shielded ZEC on the Zcash testnet</span>
            </button>
          </div>
        </div>
      )}
      {rail === "evm" && <EvmWalletView {...wallet} />}
      {rail === "zcash" && (
        <Suspense fallback={<p role="status">Loading Zcash Private Funds…</p>}>
          <ZcashWalletView onOpenPrivateCloud={onOpenPrivateCloud} onStartTor={onStartTor} onOpenGeneral={onOpenGeneral} onAnnounce={onAnnounce} />
        </Suspense>
      )}
    </div>
  );
}

function EvmWalletView({
  platform,
  secretBacking,
  termsAcceptedAt,
  onOpenPrivateCloud,
  onStartTor,
  onOpenGeneral,
  onAnnounce: announce,
}: WalletProps) {
  const statusSeq = useSeqGuard();
  const { active, onAnnounce } = useActiveScope(announce, statusSeq);
  const [status, setStatus] = useState<ShieldedWalletStatusDto | null>(null);
  const [phase2, setPhase2] = useState<{ pool: PoolStatsResponseDto | null; notes: NotesAndUtxosResponseDto | null; activity: ActivityHistoryResponseDto | null; chains: SupportedChainsResponseDto | null }>({ pool: null, notes: null, activity: null, chains: null });
  const [stealth, setStealth] = useState<StealthAddressInfoDto | null>(null), [advisory, setAdvisory] = useState<Bn254AdvisoryDto | null>(null), [advisoryOpen, setAdvisoryOpen] = useState(false), [proverOpen, setProverOpen] = useState(false);
  const [subTab, setSubTab] = useState<SubTab>("overview");
  const [syncing, setSyncing] = useState(false), [syncSeq, setSyncSeq] = useState(0);
  const [syncProg, setSyncProg] = useState<{ block: number; target: number } | null>(null), [artifactProg, setArtifactProg] = useState<{ circuit: string; done: number; total: number } | null>(null);
  const [errorMsg, setErrorMsg] = useState<string | null>(null), [notesOpen, setNotesOpen] = useState(false), [modal, setModal] = useState<ActiveModal>(null);
  const [actionModal, setActionModal] = useState<{ kind: ShieldedActionKind; initialAmount?: string } | null>(null);
  const [create, setCreate] = useState<{ active: boolean; phrase: string | null; confirmed: boolean }>({ active: false, phrase: null, confirmed: false });
  const [revealedPhrase, setRevealedPhrase] = useState<string | null>(null), [revealedViewingKey, setRevealedViewingKey] = useState<string | null>(null), [activityFilter, setActivityFilter] = useState<"all" | "deposit" | "send" | "withdraw">("all");
  const [fundedWallets, setFundedWallets] = useState<CloakBaseWalletDto[]>([]), [depositModalKind, setDepositModalKind] = useState<CloakBaseWalletDto["kind"] | null>(null);
  const loadFundedWallets = useCallback(() => { void cloakIpc.taskmarketAction<{ wallets: CloakBaseWalletDto[] }>("cloak_base_wallets", {}).then((r) => setFundedWallets((r.wallets ?? []).filter((w) => w.stableMicroUsd > 0 || (w.nativeWei && w.nativeWei !== "0"))), () => {}); }, []);
  useEffect(() => { if (status?.transportMode === "tor") loadFundedWallets(); }, [status?.transportMode, loadFundedWallets]);
  const netSwitchRef = useRef(false);
  const [switchingNet, setSwitchingNet] = useState(false);
  const dev = deviceNoun(platform), sb = status?.secretBacking ?? secretBacking ?? null, vaultDegraded = Boolean(sb?.degradedFallback);
  const vaultName = sb?.backingLabel || secretBackingName(platform), acctLabel = vaultDegraded ? vaultName : secretAccountLabel(platform);

  const phase2Act = useGuardedAsync(async (isCurrent) => {
    if (!active.current || !isCurrent()) return;
    const stealthPromise: Promise<StealthAddressInfoDto | null> = import.meta.env.DEV ? shieldedWalletIpc.stealthAddress() : Promise.resolve(null);
    const { values: [pool, notes, activity, chains, st, adv], errors } = await settleAll([
      ["Pool stats", shieldedWalletIpc.poolStats()], ["Notes", shieldedWalletIpc.notesAndUtxos()],
      ["Activity", shieldedWalletIpc.activityHistory()], ["Chains", shieldedWalletIpc.supportedChains()],
      ["Stealth", stealthPromise], ["Advisory", shieldedWalletIpc.bn254Advisory()],
    ] as const);
    if (!isCurrent()) return;
    setPhase2((p) => ({ pool: pool ?? p.pool, notes: notes ?? p.notes, activity: activity ?? p.activity, chains: chains ?? p.chains }));
    if (st?.stealthMetaAddressUri) setStealth(st);
    if (adv?.title) setAdvisory(adv);
    if (errors.length) phase2Act.setError(errors.join(" · "));
  });
  const refreshPhase2 = phase2Act.run;
  const applyStatus = useCallback((next: ShieldedWalletStatusDto) => {
    setStatus(next);
    if (next.hasWallet && !next.locked && next.isOpen) void refreshPhase2();
  }, [refreshPhase2]);

  const openAndSync = useCallback(async (next: ShieldedWalletStatusDto, seq: number, forceOpen = false) => {
    if (!statusSeq.isCurrent(seq)) return;
    if (shouldAutoOpenShieldedWallet(next, forceOpen)) {
      try { next = await shieldedWalletIpc.open(); } catch (e) { if (statusSeq.isCurrent(seq)) setErrorMsg(errText(e)); }
      if (!statusSeq.isCurrent(seq)) return;
    }
    applyStatus(next);
  }, [applyStatus, statusSeq]);

  const refreshStatus = useCallback(async (autoOpen = true) => {
    if (!active.current) return;
    const seq = statusSeq.next();
    try {
      setErrorMsg(null);
      const next = await shieldedWalletIpc.status();
      if (!statusSeq.isCurrent(seq)) return;
      if (autoOpen) await openAndSync(next, seq); else setStatus(next);
    } catch (err) { if (statusSeq.isCurrent(seq)) setErrorMsg(errText(err)); }
  }, [openAndSync, statusSeq]);

  useEffect(() => {
    void refreshStatus();
    return () => { void shieldedWalletIpc.clearClipboard().catch(() => {}); };
  }, [refreshStatus]);
  useTauriEvent(shieldedWalletIpc.onProgress, (e) => {
    if (e.kind === "block") setSyncProg({ block: e.block, target: e.target });
    if (e.kind === "artifact") setArtifactProg({ circuit: e.circuit, done: e.done, total: e.total });
    if (e.kind === "locked") {
      setRevealedPhrase(null);
      setRevealedViewingKey(null);
      setSyncing(false);
      setSyncProg(null);
      setArtifactProg(null);
      void refreshStatus(false);
    }
  });
  const unlockAct = useAsyncAction(async () => { const seq = statusSeq.next(); const n = await shieldedWalletIpc.unlock(); if (!statusSeq.isCurrent(seq)) return; applyStatus(n); onAnnounce("Cloak Private Funds unlocked"); }, setErrorMsg);

  const runSafe = async (fn: () => Promise<void>) => { setErrorMsg(null); try { await fn(); } catch (err) { setErrorMsg(errText(err)); } };
  const prewarmAct = useAsyncAction(async () => { setArtifactProg(null); try { await shieldedWalletIpc.prewarmArtifacts(); await refreshStatus(); onAnnounce("Privacy proof files verified & cached"); } finally { setArtifactProg(null); } }, setErrorMsg);
  const newPhraseAct = useAsyncAction(async () => {
    setCreate({ active: true, phrase: null, confirmed: false });
    try { setCreate({ active: true, phrase: await shieldedWalletIpc.newPhrase(), confirmed: false }); }
    catch (err) { setCreate({ active: false, phrase: null, confirmed: false }); throw err; }
  }, setErrorMsg);
  const createAct = useAsyncAction(async () => {
    if (!create.phrase || !create.confirmed) return;
    const seq = statusSeq.next();
    const n = await shieldedWalletIpc.create(create.phrase);
    setCreate({ active: false, phrase: null, confirmed: false });
    if (!statusSeq.isCurrent(seq)) return;
    applyStatus(n); onAnnounce(`Wallet saved to ${vaultName}`);
  }, setErrorMsg);
  const phraseAct = useAsyncAction(async () => { setRevealedPhrase(await shieldedWalletIpc.revealPhrase()); }, setErrorMsg);
  const viewingKeyAct = useAsyncAction(async () => { setRevealedViewingKey((await shieldedWalletIpc.exportViewingKey()).viewingKey); }, setErrorMsg);

  const handleSelectNet = (net: ShieldedWalletNetwork) => {
    if (netSwitchRef.current) return;
    netSwitchRef.current = true; setSwitchingNet(true);
    const seq = statusSeq.next(); phase2Act.invalidate();
    setRevealedPhrase(null); setRevealedViewingKey(null); setStealth(null); setSyncing(false); setSyncProg(null); setArtifactProg(null);
    void runSafe(async () => {
      try {
        const next = await shieldedWalletIpc.setNetwork(net);
        await openAndSync(next, seq, true);
        if (statusSeq.isCurrent(seq)) onAnnounce(`Cloak Private Funds network switched to ${net}`);
      } finally { netSwitchRef.current = false; setSwitchingNet(false); }
    });
  };
  const handleSync = async () => {
    if (!active.current || syncing || netSwitchRef.current) return;
    const seq = statusSeq.next();
    setSyncing(true);
    setSyncProg(null);
    try {
      await runSafe(async () => {
        const next = await shieldedWalletIpc.sync();
        if (!statusSeq.isCurrent(seq)) return;
        setStatus(next);
        await refreshPhase2();
        if (!statusSeq.isCurrent(seq)) return;
        setSyncSeq((n) => n + 1);
        onAnnounce("Cloak Private Funds synced");
      });
    } finally {
      if (statusSeq.isCurrent(seq)) { setSyncing(false); setSyncProg(null); }
    }
  };
  const copySecret = (v: string, l: string, sens: boolean) => void shieldedWalletIpc.copySecret(v, sens).then((s) => onAnnounce(`${l} copied (auto-clears in ${s}s)`), (e) => onAnnounce(errText(e)));
  const clearClipBtn = <button type="button" className="cloak-btn-secondary" onClick={async () => { await shieldedWalletIpc.clearClipboard(); onAnnounce("Cleared wallet clipboard entry"); }}>Clear clipboard now</button>;

  const lockedNotes = useMemo(() => (phase2.notes?.notes ?? []).filter((n) => n.lockState !== "spendable").length, [phase2.notes]);
  const filteredActivity = useMemo(() => { const all = phase2.activity?.entries ?? []; return activityFilter === "all" ? all : all.filter((e) => e.kind === activityFilter); }, [phase2.activity, activityFilter]);

  if (!status) return errorMsg ? (
    <div className="space-y-2">
      <TechnicalErrorBanner error={errorMsg} />
      <button type="button" className="cloak-btn-secondary" onClick={() => void refreshStatus()}>Retry EVM Shielded</button>
    </div>
  ) : (
    <div role="status" className="flex items-center gap-2 py-8 text-sec">
      <Loader2 aria-hidden="true" className="h-4 w-4 motion-safe:animate-spin" />
      Loading EVM Shielded…
    </div>
  );
  if (status.locked) return (
    <div className="mx-auto max-w-[640px] space-y-4 py-8">
      <WalletEmptyOrLockedCard mode="locked" title="Private Funds Locked" subtitle={status.lockReason ?? "Locked after sleep or 60 minutes of inactivity."} primaryLabel={platform === "windows" ? "Unlock with Windows Hello" : "Unlock with System Authentication"} busy={unlockAct.busy} onPrimary={() => void unlockAct.run()}>
        <p className="text-[12px] text-muted">Your keys remain sealed in {vaultName} — no seed phrase or viewing key needed.</p>
        <TechnicalErrorBanner error={errorMsg} />
      </WalletEmptyOrLockedCard>
    </div>
  );

  const chains = phase2.chains?.chains ?? FALLBACK_SHIELDED_CHAINS;
  const selectableChains = chains.filter((c) => c.chainId !== 31337 && (c.hasNativeRailgunPool || PPV2_CHAINS.has(c.chainId)));
  const bridgeChains = chains.filter((c) => !c.hasNativeRailgunPool && !PPV2_CHAINS.has(c.chainId));
  const onlineAllowed = status.transportMode === "tor" || status.transportMode === "directDegraded", activeChainId = networkKeyToChainId(status.network);
  const cpBlock = status.opened?.syncedCheckpointBlock ?? null, isSynced = Boolean(status.snapshot), hasPaused = !isSynced && cpBlock !== null && cpBlock > 0, artifacts = status.opened?.artifacts ?? null;
  const addressItems = status.opened ? ([["Private (0zk)", "Private address", status.opened.privateAddress], status.opened.publicAddress ? ["Public (0x)", "Public address", status.opened.publicAddress] : null, import.meta.env.DEV && stealth?.stealthMetaAddressUri ? ["Stealth address", "Stealth address", stealth.stealthMetaAddressUri, "ERC-5564 stealth meta-address"] : null].filter(Boolean) as Array<[string, string, string, string?]>) : [];
  const networkOptions = [
    ...selectableChains.map((c) => ({ value: chainIdToNetworkKey(c.chainId), label: c.name, title: `${c.name} (${c.hasNativeRailgunPool && PPV2_CHAINS.has(c.chainId) ? "RAILGUN v2 & Privacy Pools v2" : c.hasNativeRailgunPool ? "RAILGUN v2" : "Privacy Pools v2"})`, disabled: switchingNet })),
    { value: "testChain" as ShieldedWalletNetwork, label: "Test chain", disabled: switchingNet },
  ];

  return (
    <div className="space-y-5">
      <header className="flex flex-wrap items-center justify-between gap-3">
        <div className="space-y-1">
          {status.network === "testChain" && <StatusPill tone="amber">Test funds</StatusPill>}
          <p className="text-[12.5px] text-sec" title="RAILGUN v2 & Privacy Pools v2">{status.transportMode === "tor" ? "Private balances routed through Tor." : `Private balances sealed locally in ${vaultName}.`}</p>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <button type="button" className="cloak-btn-secondary text-[12px]" onClick={() => setModal("terms")}>Beta Terms…</button>
          {status.hasWallet && (syncing
            ? <button type="button" className="cloak-btn-secondary" onClick={async () => {
                const seq = statusSeq.next();
                setSyncing(false);
                setSyncProg(null);
                const closed = await shieldedWalletIpc.close().catch(() => null);
                if (!statusSeq.isCurrent(seq)) return;
                if (closed) {
                  setStatus(closed);
                  onAnnounce("Paused sync (checkpoint preserved)");
                } else void refreshStatus(false);
              }}>Pause sync</button>
            : <RefreshButton disabled={!onlineAllowed || !status.sidecarVerified || switchingNet} label={hasPaused ? "Resume" : "Sync"} className="cloak-btn-primary" onClick={() => void handleSync()} />)}
        </div>
      </header>
      <TransportStatusBanners transportMode={status.transportMode} sidecarVerified={status.sidecarVerified} sidecarMessage={status.sidecarMessage} sidecarTitle="Engine binary not staged or SHA-256 unverified" onStartTor={onStartTor ?? onOpenPrivateCloud} onOpenGeneral={onOpenGeneral} />
      {vaultDegraded && <AlertBanner tone="warn" role="alert" title={vaultName}><p className="text-sec">{sb?.warning || "OS keyring is unavailable; your recovery phrase is sealed with an owner-only local key file rather than your system keyring."}</p></AlertBanner>}
      <TechnicalErrorBanner error={errorMsg} />

      <section className="cloak-card p-4 space-y-3" aria-label="Network switcher">
        <div>
          <p className="text-[13px] font-semibold">Network</p>
          <p className="text-[12px] tabular-nums text-sec" title={syncing ? "Syncing shielded Merkle tree" : undefined}>{syncing && syncProg ? `Syncing block ${formatInt(syncProg.block)} of ${formatInt(syncProg.target)}…` : syncing ? "Syncing private balance…" : status.snapshot ? `Block ${formatInt(status.snapshot.block)}${status.savedAt ? ` · Saved ${formatDateTime(status.savedAt)}` : ""}` : hasPaused ? `Paused at block ${formatInt(cpBlock!)} — click Resume to continue` : "Not synced yet"}</p>
        </div>
        <ChoicePills ariaLabel="Cloak Private Funds chain" role="radiogroup" itemRole="radio" value={status.network} onChange={handleSelectNet} options={networkOptions} />
        {bridgeChains.length > 0 && <div className="flex flex-wrap items-center gap-1.5 text-[11.5px] text-sec"><span>Bridge destinations:</span>{bridgeChains.map((c) => { const tags = c.availableRails.filter((r) => r !== "direct").slice(0, 2).map(railBadgeLabel); return <span key={c.chainId} className="inline-flex items-center gap-1 rounded-[6px] bg-subtle border border-hairline px-2 py-0.5 text-[11px]"><strong className="text-ink">{c.name}</strong>{tags.length > 0 && <span>({tags.join(" · ")})</span>}</span>; })}</div>}
      </section>

      <Disclosure title="Cryptography advisory" subtitle="Keep private balances modest while next-gen proving matures" open={advisoryOpen} onToggle={() => setAdvisoryOpen((v) => !v)}>
        <div className="space-y-2 text-[12px] leading-relaxed text-sec">
          <p className="font-medium text-ink">{advisory?.title ?? "BN254 cryptography advisory (Dec 6, 2026)"}</p>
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
                <SeedPhraseGrid phrase={create.phrase} ariaLabel="Recovery phrase words" />
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <label className="inline-flex items-center gap-2 text-[13px] cursor-pointer"><input type="checkbox" checked={create.confirmed} onChange={(e) => setCreate((p) => ({ ...p, confirmed: e.target.checked }))} /><span>I wrote these 12 words down safely</span></label>
                  <CopyButton value={create.phrase} label="Copy (clears in 30s)" size="sm" onCopy={() => copySecret(create.phrase!, "Recovery phrase", true)} />
                </div>
                <ConfirmActionBar confirmLabel="Save to local vault" busyLabel="Saving…" busy={createAct.busy} disabled={!create.confirmed || createAct.busy} onCancel={() => !createAct.busy && setCreate({ active: false, phrase: null, confirmed: false })} onConfirm={() => { if (!createAct.busy) void createAct.run(); }} />
              </> : <div role="status" className="flex items-center gap-2 py-6 text-[13px] text-sec"><Loader2 aria-hidden="true" className="h-4 w-4 animate-spin" /><span>Generating recovery phrase inside isolated engine…</span></div>}
            </SectionCard>
          ) : (
            <div className="space-y-4">
              <WalletEmptyOrLockedCard mode="empty" title="Hold and send USDC and ETH privately" subtitle={vaultDegraded ? `OS keyring unavailable — keys use ${vaultName} on this ${dev}.` : `Keys stay sealed to ${acctLabel} (${vaultName}) and never leave this ${dev}.`} primaryLabel="Create wallet" secondaryLabel="Add existing" busy={newPhraseAct.busy || create.active} disabled={!status.sidecarVerified} onPrimary={() => { if (!newPhraseAct.busy && !create.active) void newPhraseAct.run(); }} onSecondary={() => setModal("import")} />
              <ShieldedHardwareCustodyCard platform={platform} hasWallet={false} sidecarVerified={status.sidecarVerified} onCopyText={copySecret} onDerived={() => void refreshStatus()} onAnnounce={onAnnounce} />
            </div>
          )
        ) : (
          <>
            <SectionCard title="Private balance" subtitle="Spendable private balance vs. deposits awaiting verification" className="p-5 space-y-4"
              badge={status.opened && !status.opened.canSend ? <StatusPill tone="neutral">View only</StatusPill> : undefined}
              actions={<button type="button" title="UTXOs and locked private notes" className="cloak-btn-secondary inline-flex items-center gap-1.5" onClick={() => setNotesOpen(true)}><Layers aria-hidden="true" className="h-3.5 w-3.5" /><span>Notes &amp; Locks</span>{lockedNotes > 0 && <span className="rounded-full bg-warn-bg px-1.5 py-0.5 text-[10.5px] font-semibold tabular-nums text-warn">{formatInt(lockedNotes)} locked</span>}</button>}>
              {status.snapshot?.private.length ? (
                <div className="grid gap-3 sm:grid-cols-2">{status.snapshot.private.map((b, i) => <div key={b.token} className={`min-w-0 rounded-[8px] border border-hairline p-3.5 space-y-1.5 ${i === 0 ? "bg-subtle" : "bg-card"}`}><p className="text-[11.5px] font-medium text-sec [overflow-wrap:anywhere]">{b.symbol} · Spendable</p><p className="text-[20px] font-semibold tracking-tight tabular-nums [overflow-wrap:anywhere]">{formatShieldedUnits(b.available, b.decimals, b.symbol)}</p>{b.pending !== "0" && <div className="flex flex-wrap items-center gap-1.5 pt-1 text-[12px]" title="Funds awaiting Private Proof of Innocence (POI) check"><Clock aria-hidden="true" className="h-3 w-3 text-warn" /><span className="font-medium text-warn">Pending check</span><span className="tabular-nums text-sec [overflow-wrap:anywhere]">+{formatShieldedUnits(b.pending, b.decimals, b.symbol)}</span></div>}</div>)}</div>
              ) : (
                <SubtlePanel className="flex flex-wrap items-center justify-between gap-3 p-3.5">
                  <p className="text-[13px] text-sec">
                    {hasPaused
                      ? `Sync paused at block ${formatInt(cpBlock!)}. Resume to reveal private balances.`
                      : "Sync to reveal private balances on this network."}
                  </p>
                  {!syncing && (
                    <RefreshButton
                      disabled={!onlineAllowed || !status.sidecarVerified}
                      label={hasPaused ? "Resume sync" : "Sync now"}
                      className="cloak-btn-primary"
                      onClick={() => void handleSync()}
                    />
                  )}
                </SubtlePanel>
              )}
              {status.opened?.canSend && (
                <div className="flex flex-wrap items-center gap-2 pt-1">
                  {([["deposit", "Shield", ArrowDownLeft, isSynced], ["send", "Private send", Send, false], ["withdraw", "Unshield", ArrowUpRight, false]] as const).map(([kind, label, Icon, primary]) => <button key={kind} type="button" className={`${primary ? "cloak-btn-primary" : "cloak-btn-secondary"} inline-flex items-center gap-1.5`} disabled={!onlineAllowed} onClick={() => setActionModal({ kind })}><Icon aria-hidden="true" className="h-3.5 w-3.5" /><span>{label}</span></button>)}
                  {status.network === "testChain" && (
                    <button
                      type="button"
                      className="cloak-btn-secondary ml-auto"
                      disabled={!onlineAllowed}
                      onClick={() =>
                        void runSafe(async () => {
                          setStatus(await shieldedWalletIpc.faucet());
                          onAnnounce("Added test funds");
                        })
                      }
                    >
                      Add test funds
                    </button>
                  )}
                </div>
              )}
            </SectionCard>

            <div role="tablist" aria-label="Cloak Private Funds sections" onKeyDown={(e) => moveRovingFocus(e, "tab", (idx) => setSubTab(SUB_TABS[idx].id))} className="flex max-w-full overflow-x-auto items-center gap-1 rounded-[8px] bg-subtle border border-hairline p-1">
              {SUB_TABS.map((t) => { const Icon = t.icon, active = subTab === t.id; return <button key={t.id} type="button" role="tab" id={`shielded-tab-${t.id}`} aria-selected={active} aria-controls={`shielded-panel-${t.id}`} tabIndex={active ? 0 : -1} onClick={() => setSubTab(t.id)} className={`inline-flex shrink-0 whitespace-nowrap items-center gap-1.5 rounded-[6px] px-3 py-1.5 text-[12.5px] font-medium cursor-pointer ${active ? "bg-cta text-cta-text shadow-[0_1px_2px_rgba(0,0,0,0.14)]" : "bg-transparent text-sec hover:bg-hover hover:text-ink"}`}><Icon aria-hidden="true" className="h-3.5 w-3.5" /><span>{t.label}</span></button>; })}
            </div>

            <div key={subTab} role="tabpanel" id={`shielded-panel-${subTab}`} aria-labelledby={`shielded-tab-${subTab}`} className="cloak-tab-panel space-y-4">
              {subTab === "overview" && <>
                {status.opened?.canSend && status.snapshot?.public.length ? <SectionCard title="Public funding balances"><div className="flex flex-wrap gap-3">{status.snapshot.public.map((p) => <div key={p.token ?? "ETH"} className="rounded-[7px] bg-subtle border border-hairline px-3 py-2 text-[13px] font-medium tabular-nums">{formatShieldedUnits(p.amount, p.decimals, p.symbol)}</div>)}</div></SectionCard> : null}
                {status.opened?.canSend && fundedWallets.length > 0 && (
                  <SectionCard title="Deposit from Work & Cloud Wallets" subtitle="2-step deposit over Tor: first moves funds to your staging address, then shields them into your private balance." actions={<RefreshButton onClick={loadFundedWallets} />}>
                    <div className="space-y-2">{fundedWallets.map((w) => (
                      <ItemRow key={w.kind} primary={<>{w.label} <span className="text-[11.5px] font-normal text-sec">· {w.group === "work" ? "Work" : "Cloud"}</span></>} secondary={<code className="font-mono-cloak">{shortShieldedAddress(w.address)}</code>} actions={<><span className="font-semibold tabular-nums text-[12.5px]">{formatMicroUsd(w.stableMicroUsd)} USDC</span><button type="button" className="cloak-btn-primary text-[12px]" onClick={() => setDepositModalKind(w.kind)}>Deposit…</button></>} />
                    ))}</div>
                  </SectionCard>
                )}
                {addressItems.length > 0 && (
                  <SectionCard title="Addresses"><div className="space-y-2">{addressItems.map(([label, copyLbl, addr, tip]) => (
                    <ItemRow key={label} mono primary={<span title={addr}>{shortShieldedAddress(addr)}</span>} secondary={<span title={tip}>{label}</span>} actions={<CopyButton value={addr} label="Copy" size="sm" ariaLabel={`Copy ${label} address`} onCopy={() => copySecret(addr, copyLbl, false)} />} />
                  ))}</div></SectionCard>
                )}
                <Disclosure title="Privacy proof files" subtitle={artifacts ? (artifacts.ready ? "Verified & ready" : `${artifacts.cachedCircuits.length}/${artifacts.cachedCircuits.length + artifacts.missingCircuits.length} cached`) : "Downloaded on demand"} open={proverOpen} onToggle={() => setProverOpen((v) => !v)}>
                  <p className="text-[12px] text-sec">Pre-loading downloads and verifies Groth16 proving keys (SHA-256) locally so Shield, Private send, and Unshield run immediately without waiting.</p>
                  <div className="flex flex-wrap items-center gap-2">
                    <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5" disabled={prewarmAct.busy || !onlineAllowed || !status.sidecarVerified} onClick={() => void prewarmAct.run()}>{prewarmAct.busy ? <Loader2 aria-hidden="true" className="h-3.5 w-3.5 animate-spin" /> : <Download aria-hidden="true" className="h-3.5 w-3.5" />}<span>{prewarmAct.busy ? (artifactProg ? `Downloading ${artifactProg.done}/${artifactProg.total}…` : "Pre-loading…") : artifacts?.ready ? "Re-verify" : "Pre-load"}</span></button>
                    <OutsideLink href="https://github.com/kassandraoftroy/kohaku-artifacts/tree/98e6a5255ae4a12bcc1fdaa8ba3bfcf2e805166d/artifacts" label="View artifact source" />
                  </div>
                </Disclosure>
                <SectionCard title="Recovery phrase & vault" icon={<KeyRound aria-hidden="true" className="h-4 w-4" />} subtitle={platform === "windows" ? "Hidden by default. Copied secrets are excluded from Windows Clipboard History and cleared after 30 seconds." : "Hidden by default. Copied secrets are automatically cleared from your clipboard after 30 seconds."}
                  actions={<>{status.opened?.canSend && <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5" disabled={phraseAct.busy} onClick={() => revealedPhrase ? setRevealedPhrase(null) : void phraseAct.run()}>{revealedPhrase ? <><EyeOff aria-hidden="true" className="h-3.5 w-3.5" /><span>Hide phrase</span></> : <><Eye aria-hidden="true" className="h-3.5 w-3.5" /><span>{phraseAct.busy ? "Unlocking…" : "Reveal phrase"}</span></>}</button>}{status.opened && <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5" disabled={viewingKeyAct.busy} onClick={() => revealedViewingKey ? setRevealedViewingKey(null) : void viewingKeyAct.run()}>{revealedViewingKey ? <><EyeOff aria-hidden="true" className="h-3.5 w-3.5" /><span>Hide viewing key</span></> : <><Eye aria-hidden="true" className="h-3.5 w-3.5" /><span>{viewingKeyAct.busy ? "Exporting…" : "Viewing key"}</span></>}</button>}<button type="button" className="cloak-btn-danger inline-flex items-center gap-1.5" onClick={() => setModal("forget")}><Trash2 aria-hidden="true" className="h-3.5 w-3.5" /><span>Forget wallet</span></button></>}>
                  {revealedPhrase && <div className="pt-1"><SeedBackupBlock phrase={revealedPhrase} ariaLabel="Recovery phrase words" onCopySecret={() => copySecret(revealedPhrase, "Recovery phrase", true)} onHide={() => setRevealedPhrase(null)} extra={clearClipBtn} /></div>}
                  {revealedViewingKey && (
                    <SubtlePanel className="pt-1 space-y-2">
                      <p className="text-[12px] font-medium">Read-only viewing key (cannot spend funds)</p>
                      <code className="block font-mono-cloak text-[11.5px] leading-relaxed [overflow-wrap:anywhere] select-all">{revealedViewingKey}</code>
                      <div className="flex flex-wrap items-center gap-2"><CopyButton value={revealedViewingKey} label="Copy viewing key (clears in 30s)" size="sm" onCopy={() => copySecret(revealedViewingKey, "Viewing key", true)} />{clearClipBtn}</div>
                    </SubtlePanel>
                  )}
                </SectionCard>
                <ShieldedHardwareCustodyCard platform={platform} hasWallet sidecarVerified={status.sidecarVerified} onCopyText={copySecret} onDerived={() => void refreshStatus()} onAnnounce={onAnnounce} />
              </>}
              {subTab === "privacyPools" && (
                <PrivacyPoolsPanel
                  network={status.network}
                  transportMode={status.transportMode}
                  onlineAllowed={onlineAllowed}
                  sidecarVerified={status.sidecarVerified}
                  canSend={Boolean(status.opened?.canSend)}
                  ownDepositAddress={status.opened?.publicAddress ?? null}
                  syncing={syncing}
                  syncSeq={syncSeq}
                  onSwitchNetwork={handleSelectNet}
                  onAnnounce={onAnnounce}
                />
              )}
              {subTab === "pool" && <><TechnicalErrorBanner error={phase2Act.error} /><PoolExplorerSection title="Shielded Pool Explorer" data={phase2.pool} loading={phase2Act.busy} canSelectAmount={Boolean(status.opened?.canSend)} onlineAllowed={onlineAllowed} onRefresh={() => void refreshPhase2()} onSyncNow={() => void handleSync()} onSelectAmount={(amt) => setActionModal({ kind: "deposit", initialAmount: amt })} /></>}
              {subTab === "activity" && (
                <SectionCard title="Activity" subtitle="Exports redact addresses, tx hashes, and memos by default and neutralize CSV spreadsheet formulas." className="p-5 space-y-4"
                  actions={<button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5" disabled={!phase2.activity?.entries.length} onClick={() => setModal("export")}><Download aria-hidden="true" className="h-3.5 w-3.5" /><span>Export…</span></button>}>
                  <ChoicePills ariaLabel="Filter activity" value={activityFilter} onChange={setActivityFilter} options={ACTIVITY_FILTERS} />
                  {phase2.activity?.status === "unavailable" ? <SubtlePanel className="text-[12.5px] text-sec">{phase2.activity.reason}</SubtlePanel> : (
                    <PaginatedList items={filteredActivity} resetKey={activityFilter} className="divide-y divide-hairline" empty={<p className="py-4 text-[13px] text-sec">No activity entries match this filter.</p>} renderItem={(e) => {
                      const toneCls = e.status === "confirmed" ? "text-sec" : e.status === "failed" ? "text-err font-medium" : "text-warn font-medium", Icon = e.kind === "deposit" ? ArrowDownLeft : e.kind === "send" ? Send : ArrowUpRight;
                      return (
                        <li key={e.id} className="flex flex-wrap items-center justify-between gap-3 py-3">
                          <div className="flex items-start gap-2.5 min-w-0 flex-1"><span className="mt-0.5 inline-flex h-7 w-7 shrink-0 items-center justify-center rounded-[7px] bg-subtle border border-hairline"><Icon aria-hidden="true" className="h-3.5 w-3.5" /></span><div className="min-w-0"><p className="text-[13px] font-semibold">{e.kind === "deposit" ? "Shield" : e.kind === "withdraw" ? "Unshield" : "Private send"}</p><p className="text-[11.5px] tabular-nums text-sec [overflow-wrap:anywhere]">{formatDateTime(e.timestamp)}{e.blockNumber !== null ? ` · Block ${formatInt(e.blockNumber)}` : ""}{e.txHash ? ` · ${shortShieldedAddress(e.txHash)}` : ""}</p></div></div>
                          <div className="flex shrink-0 items-center gap-3"><span className={`text-[11.5px] ${toneCls}`} title={e.status === "poi_standby" ? "Awaiting Private Proof of Innocence (POI) check" : undefined}>{ENTRY_STATUS[e.status] ?? e.status}</span><span className="shrink-0 text-[13.5px] font-semibold tabular-nums">{formatShieldedUnits(e.amountUnits, e.decimals, e.symbol)}</span></div>
                        </li>
                      );
                    }} />
                  )}
                </SectionCard>
              )}
              {subTab === "swaps" && <ShieldedPrivateSwapPanel chains={chains} activeChainId={activeChainId} transportMode={status.transportMode} onlineAllowed={onlineAllowed} sidecarVerified={status.sidecarVerified} canSend={Boolean(status.opened?.canSend)} onCompleted={() => void refreshStatus()} onAnnounce={onAnnounce} />}
              {subTab === "fundAi" && <ShieldedFundAiPanel chains={chains} activeChainId={activeChainId} transportMode={status.transportMode} onlineAllowed={onlineAllowed} sidecarVerified={status.sidecarVerified} canSend={Boolean(status.opened?.canSend)} onCopyAddress={(a, l) => copySecret(a, l, false)} onCompleted={() => void refreshStatus()} onAnnounce={onAnnounce} />}
              {subTab === "signerDeFi" && <WalletSignerToolsPanel activeChainId={activeChainId} transportMode={status.transportMode} onlineAllowed={onlineAllowed} canSend={Boolean(status.opened?.canSend)} publicAddress={status.opened?.publicAddress ?? null} onCopyText={copySecret} onAnnounce={onAnnounce} />}
              {subTab === "vaultsAudit" && <ShieldedVaultAuditPanel ownPrivateAddress={status.opened?.privateAddress ?? null} activeChainId={activeChainId} onlineAllowed={onlineAllowed} canSend={Boolean(status.opened?.canSend)} onCopyAddress={(a, l) => copySecret(a, l, false)} onCompleted={() => void refreshStatus()} onAnnounce={onAnnounce} />}
            </div>
          </>
        )}
        {actionModal && status.opened && <ShieldedWalletActionModal open kind={actionModal.kind} network={status.network} transportMode={status.transportMode} opened={status.opened} snapshot={status.snapshot} buckets={phase2.pool?.buckets ?? []} recentActivity={phase2.activity?.entries ?? []} notes={phase2.notes?.notes ?? []} initialAmount={actionModal.initialAmount} syncing={syncing} onSyncNow={() => void handleSync()} onClose={() => setActionModal(null)} onCompleted={(s) => { setStatus((p) => (p ? { ...p, snapshot: s } : p)); void refreshPhase2(); }} onAnnounce={onAnnounce} />}
        {notesOpen && <ShieldedNotesDrawer open data={phase2.notes} loading={phase2Act.busy} onRefresh={() => void refreshPhase2()} onClose={() => setNotesOpen(false)} />}
      </Suspense>

      {modal && modal !== "terms" && (
        <WalletModals
          key={modal}
          modal={modal}
          vaultName={vaultName}
          dev={dev}
          entries={phase2.activity?.entries ?? []}
          onClose={() => setModal(null)}
          onImported={(n) => {
            statusSeq.invalidate();
            applyStatus(n);
          }}
          onForget={() => {
            const seq = statusSeq.next();
            phase2Act.invalidate();
            setModal(null);
            setRevealedPhrase(null);
            setRevealedViewingKey(null);
            setStealth(null);
            setSyncing(false);
            setSyncProg(null);
            return runSafe(async () => {
              const next = await shieldedWalletIpc.forget();
              if (!statusSeq.isCurrent(seq)) return;
              setStatus(next);
              setPhase2((p) => ({ ...p, pool: null, notes: null, activity: null }));
              onAnnounce(`Wallet removed from this ${dev}`);
            });
          }}
          onError={setErrorMsg}
          onAnnounce={onAnnounce}
        />
      )}
      <AnonFundsTermsModal open={modal === "terms"} platform={platform} acceptedAt={termsAcceptedAt} onClose={() => setModal(null)} />
      {depositModalKind !== null && (
        <SendToPrivateModal
          open
          initialSourceKind={depositModalKind}
          initialDest={status.opened?.publicAddress}
          torRunning={status.transportMode === "tor"}
          securityProfile={status.transportMode === "offline" ? "localOnly" : "privateCloud"}
          onClose={() => setDepositModalKind(null)}
          onStartTor={onOpenPrivateCloud}
          onOpenGeneral={onOpenGeneral}
          onCompleted={({ rail, network, amount }) => {
            if (!active.current) return;
            loadFundedWallets();
            handleSelectNet(network);
            if (rail === "ppv2") setSubTab("privacyPools");
            else setActionModal({ kind: "deposit", initialAmount: amount });
          }}
          onAnnounce={onAnnounce}
        />
      )}
    </div>
  );
}
export default ShieldedWalletView;
