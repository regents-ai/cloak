import { useEffect, useRef, useState, type MutableRefObject } from "react";
import { Loader2, Settings } from "lucide-react";
import { StatusPill } from "../components/Controls";
import { IntegrationLogo } from "../components/ProviderLogos";
import { AlertBanner, CopyButton, SectionCard, SubtlePanel, type Tone } from "../components/primitives";
import { errText } from "../lib/format";
import { useCopyText, useDeadlineTimer, useQuoteCountdown } from "../lib/hooks";
import { cloakIpc } from "../lib/ipc";
import {
  arkhaiNetworks, brief, canDismissDeal, cents, cleanDisplay, compare, createArkhaiEpochGate, DEFAULT_ARKHAI_REGISTRY_URL,
  formatBroadcastStatus, formatDealStage, getDealActionState, getNextArkhaiAction, gpus, grouped,
  guardedHardwareProbeCommand, initialDraft, isDeadlineExpired, mergeListingQuote, networkMeta,
  nextClientFlipMs, nextDealDeadlineMs, plural, quoteFormat, readDraft, requestIssue, sampleHardwareProbe,
  shortHash, tabs, usd, validHours,
  type AlkahestDealDto, type ArkhaiEpochDomain, type ArkhaiNetworkId, type ArkhaiSnapshotDto, type ArkhaiWalletStatusDto,
  type BountyMarginReportDto, type ComputeRouteRecommendationDto, type Draft, type EphemeralNodeSpecDto,
  type LiveOrderbookSnapshotDto, type NextActionKind, type Quote, type QuoteExtractionResultDto, type ShieldedFundingPlanDto,
} from "../lib/arkhai";
import { SECURITY_PROFILE_META, type AppStateSnapshot } from "../types/cloak";

interface InlineNote {
  tone: Tone;
  text: string;
  offerExamples?: boolean;
}

const MCP_TOOLS = [
  "cloak_arkhai_compare_quotes", "cloak_arkhai_route_intent", "cloak_arkhai_propose_deal",
  "cloak_arkhai_verify_hardware", "cloak_arkhai_deal_status", "cloak_arkhai_fetch_live_listings",
] as const;

const SAMPLE_SLACK = "rack-west: 1x H200 for 4h at $3.15/hr plus $1.50 fee, dedicated non-preemptible, valid 3h\ncluster-eu: 1x H200 4h $2.95/hr $4.00 fees auto-renew warning, expires in 2h";
const AGENT_PROMPT = "Use Cloak MCP tools cloak_arkhai_fetch_live_listings, cloak_arkhai_route_intent, and cloak_arkhai_compare_quotes to check whether my workload fits locally or needs an Arkhai H200 burst, then call cloak_arkhai_propose_deal (never spend autonomously) so I can approve before locking.";

interface Props {
  state: AppStateSnapshot;
  chatAvailable: boolean;
  openChat: (brief: string) => void;
  onAnnounce: (text: string) => void;
}

export function ArkhaiView(props: Props) {
  const { securityProfile, activeProjectId } = props.state;
  const storageKey = "cloak.arkhai.v1." + securityProfile + "." + (activeProjectId ?? "global");
  return <Planner key={storageKey} storageKey={storageKey} {...props} />;
}

function QuoteSummary({ quote }: { quote: Quote }) {
  return (
    <div className="min-w-0 space-y-1">
      {quote.id > 0 && <p dir="ltr" className="font-medium">Row {quote.id}{quote.reference && <> · <bdi>{quote.reference}</bdi></>}</p>}
      {quote.total !== undefined && <><p dir="ltr" className="font-semibold tabular-nums">{usd(quote.total)} total</p>
        <p dir="ltr" className="text-sec tabular-nums">{quote.detail}</p></>}
      {quote.reason && <p dir="auto" className="text-sec">Excluded · {quote.reason}</p>}
    </div>
  );
}

const fields = "grid gap-3 grid-cols-[repeat(auto-fit,minmax(min(100%,9rem),1fr))]";
const label = "flex min-w-0 flex-col gap-1 font-medium";
const row = "flex flex-wrap items-center justify-between gap-2";
const unknowns = "Availability, delivery, preemption and settlement are unverified.";

function syncCleanDraft(next: string, lastRef: MutableRefObject<string>, setDraft: (fn: (cur: string) => string) => void) {
  setDraft((cur) => {
    if (cur !== lastRef.current) return cur;
    lastRef.current = next;
    return next;
  });
}

function PagedFooter({
  total,
  limit,
  setLimit,
  singular,
}: {
  total: number;
  limit: number;
  setLimit: (fn: (n: number) => number) => void;
  singular: string;
}) {
  if (total <= 20) return null;
  return (
    <div className={row}>
      <span className="text-[12px] text-sec tabular-nums">Showing {grouped(Math.min(limit, total))} of {plural(total, singular)}</span>
      <div className="flex gap-2">
        {limit < total && <button className="cloak-btn-secondary" onClick={() => setLimit((n) => n + 20)}>Show more</button>}
        {limit > 20 && <button className="cloak-btn-secondary" onClick={() => setLimit(() => 20)}>Show fewer</button>}
      </div>
    </div>
  );
}

function Planner({ state, storageKey, chatAvailable, openChat, onAnnounce }: Props & { storageKey: string }) {
  const [saved, setSaved] = useState(() => {
    try { return { draft: readDraft(storageKey), error: "", unreadable: false }; }
    catch { return { draft: initialDraft, unreadable: true, error: "Cloak couldn’t load this draft. Clear it in Settings to start again." }; }
  });
  const [settings, setSettings] = useState(false);
  const [confirming, setConfirming] = useState(false);
  const [confirmingJournal, setConfirmingJournal] = useState(false);
  const activeTab = useRef<HTMLButtonElement>(null);
  const [pasteRejected, setPasteRejected] = useState(false);
  const [notice, setNotice] = useState("");
  const [snapshot, setSnapshot] = useState<ArkhaiSnapshotDto | null>(null);
  const [walletStatus, setWalletStatus] = useState<ArkhaiWalletStatusDto | null>(null);
  const [orderbook, setOrderbook] = useState<LiveOrderbookSnapshotDto | null>(null);
  const [routeRec, setRouteRec] = useState<ComputeRouteRecommendationDto | null>(null);
  const [extraction, setExtraction] = useState<QuoteExtractionResultDto | null>(null);
  const [ephemeralSpec, setEphemeralSpec] = useState<{ dealId: string; spec: EphemeralNodeSpecDto } | null>(null);
  const [fundingPlan, setFundingPlan] = useState<{ dealId: string; plan: ShieldedFundingPlanDto } | null>(null);
  const [bountyMargin, setBountyMargin] = useState<BountyMarginReportDto | null>(null);
  const [actionErr, setActionErr] = useState("");
  const [busy, setBusy] = useState(false);
  const [busyTags, setBusyTags] = useState<Set<string>>(() => new Set());
  const [walletNote, setWalletNote] = useState<InlineNote | null>(null);
  const [registryNote, setRegistryNote] = useState<InlineNote | null>(null);
  const [compareNote, setCompareNote] = useState<InlineNote | null>(null);
  const [routeNote, setRouteNote] = useState<InlineNote | null>(null);
  const [rpcNote, setRpcNote] = useState<InlineNote | null>(null);
  const [marginNote, setMarginNote] = useState<InlineNote | null>(null);
  const [dealNotes, setDealNotes] = useState<Record<string, InlineNote>>({});
  const comparisonRef = useRef<HTMLDivElement>(null);
  const inFlightRef = useRef(0);
  const mountedRef = useRef(true);
  const epochGateRef = useRef(createArkhaiEpochGate());
  const lastSyncedRegRef = useRef(DEFAULT_ARKHAI_REGISTRY_URL);
  const lastSyncedRpcRef = useRef("");
  const [rawPaste, setRawPaste] = useState("");
  const [registryUrl, setRegistryUrl] = useState(DEFAULT_ARKHAI_REGISTRY_URL);
  const [registryReadKey, setRegistryReadKey] = useState("");
  const [customRpcUrl, setCustomRpcUrl] = useState("");
  const [routerVramGb, setRouterVramGb] = useState(141);
  const [routerPrivateWeights, setRouterPrivateWeights] = useState(true);
  const [routerDedicatedVm, setRouterDedicatedVm] = useState(true);
  const [probeByDeal, setProbeByDeal] = useState<Record<string, string>>({});
  const [bountyPayout, setBountyPayout] = useState("500.00");
  const [bountyCompute, setBountyCompute] = useState("120.00");
  const [listingsLimit, setListingsLimit] = useState(20);
  const [dealsLimit, setDealsLimit] = useState(20);
  const [proposalsLimit, setProposalsLimit] = useState(20);
  const [, setClockTick] = useState(0);
  const { copy } = useCopyText(onAnnounce);
  const { draft, error } = saved;
  const project = state.projectProfiles.find((p) => p.id === state.activeProjectId);
  const nowMs = Date.now();
  const issue = requestIssue(draft);
  const quotes = compare(draft, nowMs);
  const selected = quotes.find((q) => q.id === draft.review);
  const text = brief(draft, quotes);
  const rate = cents(draft.floor);
  const nextExpiry = Math.min(...quotes.map((q) => q.expiry ?? Infinity));
  useQuoteCountdown(!settings && draft.tab !== "Sell" && Number.isFinite(nextExpiry) ? nextExpiry / 1000 : null);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      epochGateRef.current.invalidateAll();
    };
  }, []);

  useEffect(() => {
    let cancelled = false;
    epochGateRef.current.invalidateAll();
    if (state.offlineSessionEnforced || state.securityProfile !== "privateCloud") {
      setWalletStatus(null);
      setOrderbook(null);
    }
    const loadSnap = () => {
      const snapTok = epochGateRef.current.begin("snapshot");
      void cloakIpc.arkhaiAction<ArkhaiSnapshotDto>("snapshot")
        .then((snap) => {
          if (cancelled || !mountedRef.current || !epochGateRef.current.isCurrent("snapshot", snapTok)) return;
          setSnapshot(snap);
          syncCleanDraft(snap.config?.registryUrl?.trim() || DEFAULT_ARKHAI_REGISTRY_URL, lastSyncedRegRef, setRegistryUrl);
          syncCleanDraft(snap.config?.customRpcUrl ?? "", lastSyncedRpcRef, setCustomRpcUrl);
        })
        .catch(() => {});
    };
    loadSnap();
    if (!import.meta.env.DEV || typeof window === "undefined") return () => { cancelled = true; };
    const onPreset = () => {
      setListingsLimit(20);
      setDealsLimit(20);
      setProposalsLimit(20);
      loadSnap();
      const wTok = epochGateRef.current.begin("wallet");
      const oTok = epochGateRef.current.begin("orderbook");
      void cloakIpc
        .arkhaiAction<ArkhaiWalletStatusDto>("wallet_status", { network: "ethereumMainnet" })
        .then((w) => {
          if (!cancelled && mountedRef.current && epochGateRef.current.isCurrent("wallet", wTok))
            setWalletStatus(w);
        })
        .catch(() => {});
      void cloakIpc
        .arkhaiAction<LiveOrderbookSnapshotDto>("fetch_live_listings", {
          registryUrl: DEFAULT_ARKHAI_REGISTRY_URL,
          defaultHours: 4,
        })
        .then((b) => {
          if (!cancelled && mountedRef.current && epochGateRef.current.isCurrent("orderbook", oTok))
            setOrderbook(b);
        })
        .catch(() => {});
    };
    window.addEventListener("cloak-break-ui-preset-changed", onPreset);
    return () => { cancelled = true; window.removeEventListener("cloak-break-ui-preset-changed", onPreset); };
  }, [state.securityProfile, state.offlineSessionEnforced]);

  const activeNet = networkMeta(snapshot?.config?.network);
  const liveMode = Boolean(snapshot?.config?.liveMode);
  const isLiveArmed = liveMode && activeNet.liveEscrowSupported;
  const activeWallet = walletStatus?.hasWallet
    ? { label: walletStatus.walletLabel ?? "Arkhai Wallet", address: walletStatus.walletAddress ?? "" }
    : snapshot?.localWallet?.hasWallet && snapshot.localWallet.walletAddress
      ? { label: snapshot.localWallet.walletLabel ?? "Arkhai Wallet", address: snapshot.localWallet.walletAddress }
      : null;

  async function runAction<T>(
    action: string,
    params: Record<string, unknown>,
    onOk: (res: T) => void,
    refreshSnap = false,
    domain?: ArkhaiEpochDomain,
    opts?: { tag?: string; onErr?: (msg: string) => void },
  ): Promise<boolean> {
    const snapTok = refreshSnap ? epochGateRef.current.begin("snapshot") : 0;
    const domTok = domain ? epochGateRef.current.begin(domain) : 0;
    const tag = opts?.tag ?? action;
    inFlightRef.current += 1;
    setBusy(true);
    setBusyTags((prev) => {
      const n = new Set(prev);
      n.add(tag);
      return n;
    });
    setActionErr("");
    try {
      if (refreshSnap) {
        const env = await cloakIpc.arkhaiAction<{ result: T; snapshot: ArkhaiSnapshotDto }>(action, { ...params, includeSnapshot: true });
        if (!mountedRef.current || !epochGateRef.current.isCurrent("snapshot", snapTok)) return false;
        setSnapshot(env.snapshot);
        setEphemeralSpec((cur) => (cur && env.snapshot.deals.some((d) => d.dealId === cur.dealId && d.stage !== "reclaimed") ? cur : null));
        setFundingPlan((cur) => (cur && env.snapshot.deals.some((d) => d.dealId === cur.dealId && d.stage !== "reclaimed") ? cur : null));
        onOk(env.result);
      } else {
        const res = await cloakIpc.arkhaiAction<T>(action, params);
        if (!mountedRef.current || (domain && !epochGateRef.current.isCurrent(domain, domTok))) return false;
        onOk(res);
      }
      return true;
    } catch (e) {
      if (mountedRef.current && (!domain || epochGateRef.current.isCurrent(domain, domTok))) {
        const msg = errText(e);
        if (opts?.onErr) opts.onErr(msg);
        else setActionErr(msg);
      }
      return false;
    } finally {
      inFlightRef.current = Math.max(0, inFlightRef.current - 1);
      if (mountedRef.current) {
        setBusy(inFlightRef.current > 0);
        setBusyTags((prev) => {
          if (!prev.has(tag)) return prev;
          const n = new Set(prev);
          n.delete(tag);
          return n;
        });
      }
    }
  }

  const isBusyTag = (tag: string) => busyTags.has(tag);
  const setDealNote = (dealId: string, note: InlineNote) => setDealNotes((p) => ({ ...p, [dealId]: note }));
  function busyIcon(tag: string) {
    return isBusyTag(tag) ? <Loader2 aria-hidden="true" className="h-3.5 w-3.5 animate-spin" /> : null;
  }

  function scrollToComparison() {
    requestAnimationFrame(() => comparisonRef.current?.scrollIntoView({ behavior: "smooth", block: "start" }));
  }

  async function runCompareOffers(overrideRaw?: string) {
    const source = (overrideRaw ?? rawPaste).trim();
    if (!source) {
      setRawPaste(SAMPLE_SLACK);
      await runCompareOffers(SAMPLE_SLACK);
      return;
    }
    setCompareNote(null);
    const termsPatched = !draft.hours.trim() || !draft.ceiling.trim();
    const hoursStr = draft.hours.trim() || "4";
    const ceilingStr = draft.ceiling.trim() || "20.00";
    await runAction<QuoteExtractionResultDto>("extract_quotes", {
      rawInput: source, defaultGpu: draft.gpu, defaultCount: Number(draft.count) || 1, defaultHours: Number(hoursStr) || 4,
      privateTerms: project?.privateTerms ? project.privateTerms.split(/[,\n]/).map((s) => s.trim()).filter(Boolean) : [],
    }, (ex) => {
      setExtraction(ex);
      if (ex.canonicalQuotesText) {
        const lines = ex.canonicalQuotesText.split(/\r?\n/).filter((l) => l.trim()).length;
        const patch: Partial<Draft> = { quotes: ex.canonicalQuotesText };
        if (!draft.hours.trim()) patch.hours = hoursStr;
        if (!draft.ceiling.trim()) patch.ceiling = ceilingStr;
        edit(patch);
        const msg = `Compared ${plural(lines, "offer")} locally${termsPatched ? ` (applied ${hoursStr}h / $${ceilingStr} defaults)` : ""} — ready below.`;
        setCompareNote({ tone: "ok", text: msg });
        onAnnounce(msg);
        scrollToComparison();
      } else if (ex.injectionFlagged) {
        setCompareNote({ tone: "err", text: `Untrusted instructions blocked: ${ex.injectionReasons.join("; ")}` });
      } else if (ex.disclosureBlocked) {
        setCompareNote({ tone: "err", text: `Private details blocked: ${ex.disclosureFindings.join("; ")}` });
      } else {
        setCompareNote({ tone: "warn", text: "No GPU offers detected. Include a GPU (e.g. H200) and USD hourly price, or try the example offers.", offerExamples: true });
      }
    }, false, undefined, { tag: "extract_quotes", onErr: (m) => setCompareNote({ tone: "err", text: m }) });
  }

  async function refreshWalletBalances(createdBanner?: string) {
    if (!createdBanner) setWalletNote(null);
    await runAction<ArkhaiWalletStatusDto>("wallet_status", { network: activeNet.id }, (w) => {
      setWalletStatus(w);
      if (w.hasWallet && w.balanceChecked === false) {
        setWalletNote({
          tone: createdBanner ? "ok" : "warn",
          text: createdBanner ? `${createdBanner} ${w.message ?? ""}`.trim() : (w.message ?? "Switch to Private Cloud with Offline Session off to check balances."),
        });
      } else if (w.hasWallet) {
        const bal = `${w.usdcBalanceDisplay ?? "$0.00 USDC"} · ${w.ethBalanceDisplay ?? "0.0000 ETH"}`;
        setWalletNote({
          tone: "ok",
          text: createdBanner ? `${createdBanner} (${activeNet.label}: ${bal}).` : `${w.walletLabel ?? "Arkhai Wallet"} checked on ${activeNet.label}: ${bal}.`,
        });
      } else {
        setWalletNote({ tone: "info", text: w.message ?? "No Arkhai Wallet set up yet. Select Create Arkhai Wallet to create one." });
      }
    }, false, "wallet", {
      tag: "wallet_status",
      onErr: (m) => setWalletNote({
        tone: createdBanner ? "warn" : "err",
        text: createdBanner ? `${createdBanner} Balance check failed: ${m}` : m,
      }),
    });
  }

  async function createArkhaiWallet() {
    setWalletNote(null);
    await runAction<ArkhaiWalletStatusDto>("create_wallet", {}, (w) => {
      setWalletStatus(w);
      setSnapshot((cur) => (cur ? { ...cur, localWallet: { hasWallet: true, walletLabel: w.walletLabel ?? "Arkhai Wallet", walletAddress: w.walletAddress ?? null } } : cur));
      const banner = w.message ?? "Dedicated Arkhai Wallet created for Ethereum Mainnet and Base Sepolia.";
      setWalletNote({ tone: "ok", text: banner });
      if (state.securityProfile === "privateCloud" && !state.offlineSessionEnforced) void refreshWalletBalances(banner);
    }, false, "wallet", { tag: "create_wallet", onErr: (m) => setWalletNote({ tone: "err", text: m }) });
  }

  function renderInlineNote(note: InlineNote | null) {
    if (!note) return null;
    return (
      <AlertBanner tone={note.tone} role="status" title={note.text}
        actions={note.offerExamples ? (
          <button type="button" className="cloak-btn-secondary" disabled={busy} onClick={() => { setRawPaste(SAMPLE_SLACK); void runCompareOffers(SAMPLE_SLACK); }}>
            Try Example Offers
          </button>
        ) : undefined}
      />
    );
  }

  function stageDealParams(reference: string, gpu: string, gpuCount: number, hours: number, hourlyVmCents: number, feesCents: number) {
    const live = liveMode && activeNet.liveEscrowSupported;
    void runAction<AlkahestDealDto>("create_deal", {
      reference, gpu, gpuCount, hours, hourlyVmCents, feesCents,
      chainId: activeNet.chainId, liveBroadcast: live,
    }, (deal) => {
      setNotice(deal.liveBroadcast
        ? `Staged LIVE Alkahest deal ${deal.dealId} on ${networkMeta(deal.network).label}.`
        : `Staged Alkahest demand ${deal.dealId} (local simulation).`);
      show("My deals");
    }, true);
  }

  function stageQuoteDeal(q: Quote) {
    if (!q.rateCents) return;
    stageDealParams(
      q.reference || `quote-${q.id}`, q.gpuModel ?? draft.gpu,
      q.gpuCount ?? (Number(draft.count) || 1), q.termHours ?? (Number(draft.hours) || 1),
      q.rateCents, q.feeCents ?? 0,
    );
  }

  function save(next: Draft, clear = false) {
    try {
      if (clear) localStorage.removeItem(storageKey);
      else localStorage.setItem(storageKey, JSON.stringify(next));
      setSaved({ draft: next, error: "", unreadable: false });
      return true;
    } catch {
      if (clear) setSaved({ ...saved, error: "Couldn’t clear this draft. Check your storage and try again." });
      else setSaved({ ...saved, error: "Cloak couldn’t save this change. The previous draft is unchanged." });
      return false;
    }
  }

  function edit(patch: Partial<Draft>) {
    if (patch.quotes !== undefined && new TextEncoder().encode(patch.quotes).length > 4096) {
      setPasteRejected(true);
      return;
    }
    if (patch.quotes !== undefined) setPasteRejected(false);
    else if (Object.values(patch).some((v) => typeof v === "string" && new TextEncoder().encode(v).length > 16)) {
      setNotice("Entry rejected. Use up to 16 characters per number. Use digits 0–9 and a period for decimals.");
      return;
    }
    const reset = draft.review !== null && draft.tab === "Market";
    setNotice(reset ? "Terms changed. Choose a quote again to review it." : "");
    save({ ...draft, ...patch, review: reset ? null : draft.review });
  }

  function show(tab: Draft["tab"], review = draft.review) {
    setNotice("");
    setPasteRejected(false);
    save({ ...draft, tab, review });
    if (tab !== draft.tab) requestAnimationFrame(() => activeTab.current?.focus());
    onAnnounce("Arkhai SCM · " + tab);
  }

  function handoff(toChat: boolean) {
    if (text !== brief(draft, compare(draft, Date.now()))) {
      setNotice("A quote expired. Check the updated brief.");
      return;
    }
    if (toChat) openChat(text);
    else void copy(text, "review brief");
  }

  function numberField(key: "count" | "hours" | "ceiling" | "floor" | "sellHours", title: string, placeholder = "") {
    return <label className={label}>{title}
      <input className="cloak-input min-w-0 tabular-nums" dir="ltr" placeholder={placeholder}
        inputMode={key === "ceiling" || key === "floor" ? "decimal" : "numeric"}
        value={draft[key]} onChange={(event) => edit({ [key]: event.target.value })} />
    </label>;
  }

  const market = <button className="cloak-btn-secondary" onClick={() => show("Market")}>Open Market</button>;
  const prepare = <button className="cloak-btn-secondary" onClick={() => show("Agents & activity")}>Prepare review brief</button>;
  const pendingProps = (snapshot?.proposals ?? []).filter((p) => p.status === "pendingOwnerApproval");
  const livePendingProps = pendingProps.filter((p) => !isDeadlineExpired(p.reclaimDeadlineUtc, nowMs));
  const deals = snapshot?.deals ?? [];
  const dealStates = deals.map((d) => getDealActionState(d, nowMs));
  const nextDealDeadline = nextDealDeadlineMs(deals, nowMs);
  const nextClientFlip = nextClientFlipMs(deals, pendingProps, nowMs);
  useDeadlineTimer(nextDealDeadline, () => {
    const tok = epochGateRef.current.begin("snapshot");
    void cloakIpc.arkhaiAction<ArkhaiSnapshotDto>("snapshot")
      .then((snap) => {
        if (mountedRef.current && epochGateRef.current.isCurrent("snapshot", tok)) setSnapshot(snap);
      })
      .catch(() => {});
  });
  useDeadlineTimer(nextClientFlip, () => {
    if (mountedRef.current) setClockTick((t) => t + 1);
  });
  const postureAllowed = snapshot?.posture.allowed ?? (state.securityProfile === "privateCloud" && !state.offlineSessionEnforced);
  const postureText = snapshot?.posture.summary
    ?? (SECURITY_PROFILE_META[state.securityProfile].title + (state.offlineSessionEnforced ? " · Offline" : ""));
  const walletMatchesActiveNet = Boolean(walletStatus && walletStatus.balanceChecked !== false && (!walletStatus.network || walletStatus.network === activeNet.id));
  const hasUsdc = walletStatus?.usdcBalanceMicro !== undefined
    ? walletStatus.usdcBalanceMicro > 0
    : Boolean(walletStatus?.usdcBalanceDisplay && !/^\$?0(?:\.0+)?\s*USDC$/i.test(walletStatus.usdcBalanceDisplay.trim()));
  const nextAction = getNextArkhaiAction({
    liveMode, network: activeNet.id, postureAllowed, hasWallet: Boolean(activeWallet),
    walletChecked: walletMatchesActiveNet,
    hasMinGas: Boolean(walletMatchesActiveNet && walletStatus?.hasMinimumGas),
    hasUsdc: Boolean(walletMatchesActiveNet && hasUsdc),
    dealStates, pendingLiveProposals: livePendingProps.length, hasQuotes: quotes.some((q) => !q.reason),
  });
  function livePreflightFor(d: AlkahestDealDto): string | null {
    const dealNet = networkMeta(d.network ?? activeNet.id);
    if (!postureAllowed) return "Switch to Private Cloud (Offline off) or Simulation before locking.";
    if (!dealNet.liveEscrowSupported) return `${dealNet.label} is read-only — stage on Ethereum Mainnet or Base Sepolia.`;
    if (!activeWallet) return "Create your Arkhai Wallet in Market before locking live USDC.";
    if (walletStatus && walletStatus.balanceChecked !== false) {
      if (walletStatus.network && walletStatus.network !== dealNet.id) {
        return `Wallet balances shown are for ${
          networkMeta(walletStatus.network).label
        }; switch to ${dealNet.label} and select Refresh Balances before locking.`;
      }
      if (!walletStatus.hasMinimumGas) {
        return `Insufficient ETH gas on ${dealNet.label} (${walletStatus.ethBalanceDisplay ?? "0 ETH"}).`;
      }
      if (walletStatus.usdcBalanceMicro !== undefined && BigInt(walletStatus.usdcBalanceMicro) < BigInt(d.totalCents) * 10_000n) {
        return `Need ${usd(d.totalCents)} USDC on ${dealNet.label} (have ${walletStatus.usdcBalanceDisplay ?? "$0.00 USDC"}).`;
      }
    }
    return null;
  }
  async function restageExpiredDeal(d: AlkahestDealDto) {
    if (canDismissDeal(d)) {
      const ok = await runAction("dismiss_deal", { dealId: d.dealId }, () => {}, true, undefined, {
        tag: `dismiss:${d.dealId}`, onErr: (m) => setDealNote(d.dealId, { tone: "err", text: m }),
      });
      if (!ok) return;
    }
    stageDealParams(
      d.reference, d.gpu, d.gpuCount, d.hours,
      d.hourlyVmCents ?? Math.max(1, Math.floor(d.totalCents / Math.max(1, d.hours))), d.feesCents ?? 0,
    );
  }
  function runNextAction(kind: NextActionKind) {
    if (kind === "switchSim") void runAction("update_config", { liveMode: false }, () => setWalletNote({ tone: "info", text: "Switched to Simulation mode (no funds move)." }), true);
    else if (kind === "switchMainnet") { epochGateRef.current.begin("wallet"); setWalletStatus(null); void runAction("update_config", { network: "ethereumMainnet" }, () => setWalletNote({ tone: "info", text: "Switched network to Ethereum Mainnet." }), true); }
    else if (kind === "createWallet") { show("Market"); void createArkhaiWallet(); }
    else if (kind === "checkBalances") { show("Market"); void refreshWalletBalances(); }
    else if (kind === "copyAddress") { if (activeWallet?.address) void copy(activeWallet.address, "Arkhai Wallet address"); else show("Market"); }
    else if (kind === "openDeals") show("My deals");
    else if (kind === "openAgents") show("Agents & activity");
    else if (kind === "compareOffers") { show("Market"); if (quotes.some((q) => !q.reason)) scrollToComparison(); else { setRawPaste(SAMPLE_SLACK); void runCompareOffers(SAMPLE_SLACK); } }
  }
  const rawPasteBytes = new TextEncoder().encode(rawPaste).length;

  return (
    <div className="min-w-0 space-y-3 text-[13px] select-text [overflow-wrap:anywhere]">
      <div className="flex flex-wrap items-start justify-between gap-2">
        <div className="flex min-w-0 flex-1 items-start gap-2.5">
          <span className="mt-0.5 inline-flex h-[30px] w-[30px] shrink-0 items-center justify-center rounded-[8px] bg-subtle text-main">
            <IntegrationLogo id="arkhai" className="h-[18px] w-[18px]" />
          </span>
          <div className="min-w-0 space-y-0.5">
            <div className="flex flex-wrap items-center gap-2">
              <h2 className="text-[15px] font-semibold">Arkhai SCM</h2>
              <StatusPill tone={isLiveArmed ? "amber" : "neutral"}>{isLiveArmed ? `Live · ${activeNet.label}` : "Simulation"}</StatusPill>
            </div>
            <p className="text-sec">{isLiveArmed ? `${postureText} · Direct HTTPS escrow` : "Compare GPU offers, verify hardware, and lock Alkahest escrow."}</p>
          </div>
        </div>
        <button className="cloak-btn-secondary inline-flex items-center gap-1.5" aria-expanded={settings}
          onClick={() => { setSettings(!settings); setConfirming(false); setConfirmingJournal(false); setPasteRejected(false); setNotice(""); }}>
          <Settings aria-hidden="true" size={14} />{settings ? "Done" : "Settings"}
        </button>
      </div>
      {error && <AlertBanner tone="err" title={error} />}
      {actionErr && <AlertBanner tone="err" title={actionErr} />}
      {notice && <AlertBanner role="status" title={notice} />}
      {settings ? (
        <SectionCard title="Project, Network & Privacy">
          <p dir="auto">Drafts, offers, and deal history stay private on this device for <bdi className="font-medium">{project?.name || "Default"}</bdi>. Enter public offer terms only.</p>
          <p dir="auto" className="text-sec">Live Alkahest escrow supports Ethereum Mainnet and Base Sepolia over regular internet in Private Cloud. Base Mainnet is USDC balance read-only until Alkahest deploys there. Tor routing for Anon only is coming next.</p>
          <div className={row}>
            <span className="font-medium">Arkhai Wallet</span>
            {activeWallet ? (
              <div className="flex flex-wrap items-center gap-2">
                <StatusPill tone="green">{activeWallet.label} · {shortHash(activeWallet.address)}</StatusPill>
                <CopyButton
                  value={activeWallet.address} label="Copy" size="sm"
                  announceMsg="Copied Arkhai Wallet address" onAnnounce={onAnnounce}
                />
              </div>
            ) : (
              <button className="cloak-btn-secondary inline-flex items-center gap-1.5" disabled={busy} onClick={() => void createArkhaiWallet()}>{busyIcon("create_wallet")}{isBusyTag("create_wallet") ? "Creating…" : "Create Arkhai Wallet"}</button>
            )}
          </div>
          <div className={fields}>
            <label className={label}>Optional custom HTTPS RPC URL
              <input className="cloak-input" dir="ltr" placeholder="https://sepolia.base.org" value={customRpcUrl} onChange={(e) => setCustomRpcUrl(e.target.value)} />
            </label>
          </div>
          <div className="flex flex-wrap gap-2">
            <button className="cloak-btn-secondary inline-flex items-center gap-1.5" disabled={busy} onClick={() => {
              epochGateRef.current.begin("wallet");
              setWalletStatus(null);
              setRpcNote(null);
              void runAction("update_config", { customRpcUrl }, () => { lastSyncedRpcRef.current = customRpcUrl.trim(); setRpcNote({ tone: "ok", text: customRpcUrl.trim() ? "Saved custom HTTPS RPC override." : "Cleared custom RPC override (using network default)." }); }, true, undefined, { tag: "save_rpc", onErr: (m) => setRpcNote({ tone: "err", text: m }) });
            }}>{busyIcon("save_rpc")}{isBusyTag("save_rpc") ? "Saving…" : "Save RPC Override"}</button>
            <button className="cloak-btn-secondary" onClick={() => void copy("https://regents.sh/cloak/guides/arkhai-scm", "Arkhai SCM guide URL")}>Copy Guide URL</button>
            {draft === initialDraft && !error ? <p dir="auto" className="text-sec">No draft saved in this mode.</p>
              : confirming ? <SubtlePanel className="space-y-2">
                <p dir="auto">Clear this project’s draft in this mode? Copies in Chat and on the clipboard stay separate.</p>
                <div className="flex flex-wrap gap-2">
                  <button className="cloak-btn-secondary" onClick={() => setConfirming(false)}>Cancel</button>
                  <button className="cloak-btn-danger" onClick={() => { if (save(initialDraft, true)) { setConfirming(false); setSettings(false); onAnnounce("Local draft cleared."); } }}>Clear local draft</button>
                </div>
              </SubtlePanel> : <button className="cloak-btn-danger" onClick={() => setConfirming(true)}>Clear local draft…</button>}
            {deals.length === 0 && (snapshot?.proposals.length ?? 0) === 0 ? null : confirmingJournal ? (
              <SubtlePanel className="space-y-2">
                <p dir="auto">Clear all staged deals and pending agent proposals on this device?</p>
                <div className="flex flex-wrap gap-2">
                  <button className="cloak-btn-secondary" disabled={busy} onClick={() => setConfirmingJournal(false)}>Cancel</button>
                  <button className="cloak-btn-danger inline-flex items-center gap-1.5" disabled={busy} onClick={() => {
                    epochGateRef.current.invalidateNetworkBound();
                    void runAction("clear_journal", {}, () => {
                      setConfirmingJournal(false); setEphemeralSpec(null); setFundingPlan(null); setOrderbook(null);
                      setNotice("Local Alkahest journal and orderbook cache cleared."); onAnnounce("Local Alkahest journal cleared.");
                    }, true, undefined, { tag: "clear_journal" });
                  }}>{busyIcon("clear_journal")}{isBusyTag("clear_journal") ? "Clearing…" : "Clear journal"}</button>
                </div>
              </SubtlePanel>
            ) : <button className="cloak-btn-danger" disabled={busy} onClick={() => setConfirmingJournal(true)}>Clear journal…</button>}
          </div>
          {renderInlineNote(rpcNote)}
        </SectionCard>
      ) : saved.unreadable ? null : <>
        {nextAction && (
          <AlertBanner tone={nextAction.tone} title={nextAction.headline}
            actions={<button type="button" className={nextAction.tone === "warn" ? "cloak-btn-primary" : "cloak-btn-secondary"} disabled={busy} onClick={() => runNextAction(nextAction.kind)}>{nextAction.cta}</button>}>
            {nextAction.detail}
          </AlertBanner>
        )}
        <div role="group" aria-label="Arkhai SCM sections" className="flex w-full flex-wrap gap-1 rounded-[10px] border border-subtle bg-subtle p-1">
          {tabs.map((tab) => (
            <button key={tab} ref={draft.tab === tab ? activeTab : null} aria-pressed={draft.tab === tab} onClick={() => show(tab)}
              className={"flex-1 whitespace-nowrap rounded-[7px] px-3 py-1.5 text-[12px] font-medium "
                + (draft.tab === tab ? "bg-surface text-main shadow-sm" : "text-sec hover:text-main")}>{tab}</button>
          ))}
        </div>
        {draft.tab === "Market" && <>
          <SectionCard title="Network & Wallet" subtitle="Dedicated Arkhai Wallet · Direct HTTPS in Private Cloud · Tor for Anon coming next">
            <div className={fields}>
              <label className={label}>Mode
                <select className="cloak-input" value={liveMode ? "live" : "sim"} disabled={busy}
                  onChange={(e) => void runAction("update_config", { liveMode: e.target.value === "live" }, () => { setWalletStatus(null); setWalletNote({ tone: "info", text: e.target.value === "live" ? "Live On-Chain mode enabled." : "Simulation mode active (no funds move)." }); }, true)}>
                  <option value="sim">Simulation (No Funds)</option>
                  <option value="live">Live On-Chain</option>
                </select>
              </label>
              <label className={label}>Network
                <select className="cloak-input" value={activeNet.id} disabled={busy}
                  onChange={(e) => {
                    const nextNet = e.target.value as ArkhaiNetworkId;
                    epochGateRef.current.begin("wallet");
                    setWalletStatus(null);
                    void runAction("update_config", { network: nextNet }, () => { setWalletNote({ tone: "info", text: `Switched network to ${networkMeta(nextNet).label}.` }); }, true);
                  }}>
                  {arkhaiNetworks.map((n) => <option key={n.id} value={n.id}>{n.label}</option>)}
                </select>
              </label>
            </div>
            {liveMode && !activeNet.liveEscrowSupported && (
              <AlertBanner tone="warn" title="Alkahest escrow is not deployed on Base Mainnet yet. Choose Ethereum Mainnet or Base Sepolia to lock live USDC." />
            )}
            <div className="flex flex-wrap items-center gap-2">
              {!activeWallet && (
                <button className="cloak-btn-primary inline-flex items-center gap-1.5" disabled={busy} onClick={() => void createArkhaiWallet()}>
                  {busyIcon("create_wallet")}{isBusyTag("create_wallet") ? "Creating…" : "Create Arkhai Wallet"}
                </button>
              )}
              <button className="cloak-btn-secondary inline-flex items-center gap-1.5" disabled={busy} onClick={() => void refreshWalletBalances()}>
                {busyIcon("wallet_status")}{isBusyTag("wallet_status") ? "Refreshing…" : "Refresh Balances"}
              </button>
              {activeWallet && (
                <>
                  <StatusPill tone="green">{activeWallet.label} · {activeWallet.address.slice(0, 6)}…{activeWallet.address.slice(-4)}</StatusPill>
                  {activeWallet.address && (
                    <CopyButton
                      value={activeWallet.address} label="Copy" size="sm"
                      announceMsg="Copied Arkhai Wallet address" onAnnounce={onAnnounce}
                    />
                  )}
                  {walletStatus?.usdcBalanceDisplay && <span className="shrink-0 whitespace-nowrap tabular-nums"><StatusPill tone="green">{walletStatus.usdcBalanceDisplay}</StatusPill></span>}
                  {walletStatus?.ethBalanceDisplay && <span className="shrink-0 whitespace-nowrap tabular-nums"><StatusPill tone={walletStatus.hasMinimumGas ? "neutral" : "amber"}>{walletStatus.ethBalanceDisplay}</StatusPill></span>}
                </>
              )}
            </div>
            {renderInlineNote(walletNote)}
          </SectionCard>
          <SectionCard title="Arkhai SCM Inventory" subtitle="Connect a live SCM Registry or paste GPU offers to compare fixed-term Alkahest escrow">
            <SubtlePanel className="space-y-2.5">
              <div className={row}>
                <span className="font-semibold">Connect Live Registry</span>
                <button type="button" className="cloak-btn-secondary py-1 text-[11px]" disabled={busy} onClick={() => { setRegistryUrl(DEFAULT_ARKHAI_REGISTRY_URL); setRegistryNote({ tone: "info", text: `Set registry URL to ${DEFAULT_ARKHAI_REGISTRY_URL}.` }); }}>
                  Use Default Registry
                </button>
              </div>
              <div className={fields}>
                <label className={label}>Registry HTTPS URL
                  <input className="cloak-input" dir="ltr" placeholder={DEFAULT_ARKHAI_REGISTRY_URL} value={registryUrl} onChange={(e) => setRegistryUrl(e.target.value)} />
                </label>
                <label className={label}>Read API key (optional, never saved)
                  <input className="cloak-input" type="password" placeholder="Optional bearer token" value={registryReadKey} onChange={(e) => setRegistryReadKey(e.target.value)} />
                </label>
              </div>
              <div className="flex flex-wrap gap-2">
                <button className="cloak-btn-primary inline-flex items-center gap-1.5" disabled={busy} onClick={() => void (async () => {
                  const url = registryUrl.trim() || DEFAULT_ARKHAI_REGISTRY_URL;
                  if (!registryUrl.trim()) setRegistryUrl(url);
                  setRegistryNote(null);
                  epochGateRef.current.begin("orderbook");
                  setOrderbook(null);
                  const savedOk = await runAction("update_config", { registryUrl: url }, () => { lastSyncedRegRef.current = url; }, true, undefined, { tag: "fetch_live_listings", onErr: (m) => setRegistryNote({ tone: "err", text: m, offerExamples: true }) });
                  if (!savedOk) return;
                  await runAction<LiveOrderbookSnapshotDto>("fetch_live_listings", {
                    registryUrl: url, readApiKey: registryReadKey.trim() || undefined,
                    defaultHours: Number(draft.hours) || 4, forceRefresh: true,
                  }, (book) => {
                    setListingsLimit(20);
                    setOrderbook(book);
                    setRegistryNote(book.listings.length > 0
                      ? { tone: "ok", text: `Loaded ${plural(book.listings.length, "listing")}${book.droppedInjectionCount ? ` (${plural(book.droppedInjectionCount, "unsafe row")} filtered)` : ""}.` }
                      : { tone: "info", text: "Connected, but this registry returned 0 open GPU listings. Use Try Example Offers below to explore comparison and escrow.", offerExamples: true });
                  }, false, "orderbook", { tag: "fetch_live_listings", onErr: (m) => setRegistryNote({ tone: "warn", text: `${m} — You can still compare quotes or test escrow with example offers.`, offerExamples: true }) });
                })()}>{busyIcon("fetch_live_listings")}{isBusyTag("fetch_live_listings") ? "Fetching Listings…" : "Fetch Listings"}</button>
              </div>
              {renderInlineNote(registryNote)}
              {orderbook && orderbook.listings.length > 0 && (
                <div className="space-y-2">
                  {orderbook.descriptor && (
                    <p className="text-[12px] text-sec">
                      <bdi>
                        {cleanDisplay(orderbook.descriptor.name) ??
                          cleanDisplay(orderbook.descriptor.registryUrl) ??
                          "SCM Registry"}
                      </bdi> · {plural(orderbook.listings.length, "open listing")}
                    </p>
                  )}
                  {orderbook.listings.slice(0, listingsLimit).map((item) => {
                    const refLabel = cleanDisplay(item.reference) ?? "Provider";
                    return (
                      <SubtlePanel key={item.listingId} className="space-y-1.5">
                        <div className={row}>
                          <span className="min-w-0 font-semibold line-clamp-2">
                            <bdi>{refLabel}</bdi> · <span className="tabular-nums">
                              {grouped(item.gpuCount)} × {item.gpu}
                            </span>
                          </span>
                          <div className="flex shrink-0 flex-wrap items-center gap-1.5">
                            <span className="whitespace-nowrap tabular-nums">
                              <StatusPill tone="green">{usd(item.hourlyVmCents)}/hr</StatusPill>
                            </span>
                            {item.alkahestSupported && <StatusPill tone="green">Alkahest Escrow</StatusPill>}
                          </div>
                        </div>
                        {item.warnings.length > 0 && <p className="text-[11px] text-amber-500">{item.warnings.join(" · ")}</p>}
                        <div className="flex flex-wrap gap-2">
                          <button
                            className="cloak-btn-primary inline-flex items-center gap-1.5"
                            disabled={busy}
                            onClick={() =>
                              stageDealParams(
                                item.reference,
                                item.gpu,
                                item.gpuCount,
                                Math.min(Number(draft.hours) || 4, item.maxHours),
                                item.hourlyVmCents,
                                item.feesCents
                              )
                            }
                          >
                            Start Escrow
                          </button>
                          <button className="cloak-btn-secondary" onClick={() => {
                            const hrs = Math.min(Number(draft.hours) || 4, item.maxHours);
                            const needCents = item.hourlyVmCents * hrs + item.feesCents;
                            const curCeil = cents(draft.ceiling) ?? 0;
                            const patch: Partial<Draft> = {
                              quotes: mergeListingQuote(draft.quotes, item.canonicalQuoteLine),
                              hours: String(hrs),
                              ceiling:
                                curCeil < needCents
                                  ? (needCents / 100).toFixed(2)
                                  : draft.ceiling.trim() || "20.00",
                            };
                            if (!draft.quotes.trim()) {
                              if ((gpus as readonly string[]).includes(item.gpu)) patch.gpu = item.gpu as Draft["gpu"];
                              patch.count = String(item.gpuCount);
                            }
                            edit(patch);
                            setCompareNote({ tone: "ok", text: `Added ${refLabel} to comparison below.` });
                            scrollToComparison();
                          }}>Compare</button>
                        </div>
                      </SubtlePanel>
                    );
                  })}
                  <PagedFooter total={orderbook.listings.length} limit={listingsLimit} setLimit={setListingsLimit} singular="listing" />
                </div>
              )}
            </SubtlePanel>
            <div className="space-y-2">
              <div className={row}>
                <p className="text-sec">Paste offers from Slack, Discord, or JSON. Cloak strips private details locally before comparing.</p>
                {rawPasteBytes > 0 && <span className={`text-[11px] tabular-nums ${rawPasteBytes > 16_384 ? "text-red-500 font-medium" : "text-sec"}`}>{grouped(rawPasteBytes)} / 16,384 B</span>}
              </div>
              <textarea aria-label="Raw unstructured offers" rows={3} placeholder="Paste GPU quotes (or select Compare Offers / Try Example Offers)" className="cloak-input w-full font-mono-cloak text-[12px]" value={rawPaste} onChange={(e) => setRawPaste(e.target.value)} />
              <div className="flex flex-wrap gap-2">
                <button className="cloak-btn-primary inline-flex items-center gap-1.5" disabled={busy || rawPasteBytes > 16_384} onClick={() => void runCompareOffers()}>
                  {busyIcon("extract_quotes")}{isBusyTag("extract_quotes") ? "Comparing…" : "Compare Offers"}
                </button>
                <button className="cloak-btn-secondary" disabled={busy} onClick={() => { setRawPaste(SAMPLE_SLACK); void runCompareOffers(SAMPLE_SLACK); }}>Try Example Offers</button>
              </div>
              {renderInlineNote(compareNote)}
              {!compareNote && extraction?.injectionFlagged && <AlertBanner tone="err" title={`Untrusted instructions blocked: ${extraction.injectionReasons.join("; ")}`} />}
              {!compareNote && extraction?.disclosureBlocked && <AlertBanner tone="err" title={`Private details blocked: ${extraction.disclosureFindings.join("; ")}`} />}
            </div>
            <div className={fields}>
              <label className={label}>GPU
                <select className="cloak-input" value={draft.gpu} onChange={(event) => edit({ gpu: event.target.value as Draft["gpu"] })}>
                  {gpus.map((gpu) => <option key={gpu} value={gpu}>{gpu}</option>)}
                </select>
              </label>
              {numberField("count", "GPU count", "1")}
              {numberField("hours", "Hours", "4")}
              {numberField("ceiling", "Total limit (USD)", "20.00")}
            </div>
            {issue ? <div className="flex flex-wrap items-center gap-2"><p dir="auto" className="text-sec">{issue}</p><button type="button" className="cloak-btn-secondary" onClick={() => edit({ count: draft.count.trim() || "1", hours: draft.hours.trim() || "4", ceiling: draft.ceiling.trim() || "20.00" })}>Use Defaults (1 × {draft.gpu}, 4h, $20)</button></div> : prepare}
          </SectionCard>
          <SectionCard title="Public quotes" subtitle="Paste up to three normalized quotes, one per line. Use ? for unknown terms.">
            <p dir="ltr" className="font-mono-cloak text-[12px] text-sec">{quoteFormat}</p>
            <textarea aria-label="Public quotes" dir="ltr" rows={4} className="cloak-input min-h-[112px] w-full font-mono-cloak text-[12px]"
              value={draft.quotes} onChange={(event) => edit({ quotes: event.target.value })} />
            {pasteRejected && <AlertBanner tone="err" title="Paste rejected. Use at most 4,096 bytes. The previous draft remains unchanged." />}
          </SectionCard>
          {quotes.length > 0 && <div ref={comparisonRef}><SectionCard title="Offer Comparison" subtitle={"Sorted by total including fees. " + unknowns}>
            <div className="space-y-2">{quotes.map((quote) => (
              <SubtlePanel key={quote.id} className={row}>
                <QuoteSummary quote={quote} />
                {!quote.reason && <div className="flex flex-wrap gap-2">
                  <button className="cloak-btn-primary" disabled={busy || !quote.rateCents} onClick={() => stageQuoteDeal(quote)}>
                    {isLiveArmed ? "Stage Live Deal" : "Start Escrow"}
                  </button>
                  <button className="cloak-btn-secondary" onClick={() => show("My deals", quote.id)}>
                    {draft.review === quote.id ? "Reviewing" : "Review this quote"}
                  </button>
                </div>}
              </SubtlePanel>
            ))}</div>
          </SectionCard></div>}
          <SectionCard title="Local LLM Comparison" subtitle="Compare running your LLM locally vs. bursting to Arkhai SCM or cloud rails">
            <div className={fields}>
              <label className={label}>Required VRAM (GB)
                <input className="cloak-input tabular-nums" dir="ltr" type="number" min={1} max={2048} value={routerVramGb} onChange={(e) => setRouterVramGb(Math.max(1, Number(e.target.value) || 1))} />
              </label>
              <label className="flex items-center gap-2 pt-5"><input type="checkbox" checked={routerPrivateWeights} onChange={(e) => setRouterPrivateWeights(e.target.checked)} />Private weights</label>
              <label className="flex items-center gap-2 pt-5"><input type="checkbox" checked={routerDedicatedVm} onChange={(e) => setRouterDedicatedVm(e.target.checked)} />Dedicated VM</label>
            </div>
            <button className="cloak-btn-secondary inline-flex items-center gap-1.5" disabled={busy} onClick={() => {
              setRouteNote(null);
              void runAction<ComputeRouteRecommendationDto>("route_intent", {
                requiredVramGb: routerVramGb, hours: Number(draft.hours) || 4, maxBudgetCents: cents(draft.ceiling) ?? 0,
                preferPrivateWeights: routerPrivateWeights, needsDedicatedVm: routerDedicatedVm,
              }, (rec) => { setRouteRec(rec); setRouteNote({ tone: "ok", text: rec.headline }); }, false, "route", { tag: "route_intent", onErr: (m) => setRouteNote({ tone: "err", text: m }) });
            }}>{busyIcon("route_intent")}{isBusyTag("route_intent") ? "Comparing…" : "Compare Local vs. Arkhai"}</button>
            {renderInlineNote(routeNote)}
            {routeRec && (
              <div className="space-y-2">
                <p className="font-semibold">{routeRec.headline}</p>
                <p className="text-sec">{routeRec.rationale}</p>
                {routeRec.rails.map((r) => (
                  <SubtlePanel key={r.rail} className="space-y-0.5">
                    <div className={row}>
                      <span className="font-medium">{r.title}{r.recommended ? " ★" : ""}</span>
                      <span className="tabular-nums">{r.estimatedTotalCents === 0 ? "$0" : usd(r.estimatedTotalCents)}</span>
                    </div>
                    <p className="text-[12px] text-sec">{r.privacyPosture} · {r.summary}</p>
                    {r.blockReason && <p className="text-[12px] text-amber-500">{r.blockReason}</p>}
                  </SubtlePanel>
                ))}
              </div>
            )}
          </SectionCard>
        </>}
        {draft.tab === "My deals" && <>
          <SectionCard title="Escrow Deals" subtitle={snapshot?.honestyNotice ?? "Simulation mode — no funds leave your wallet."}>
            {deals.length === 0 ? <p className="text-sec">No deals yet. Compare an offer in Market and select Start Escrow.</p>
              : <>
                {deals.slice(0, dealsLimit).map((d) => {
                  const probe = probeByDeal[d.dealId] ?? "";
                  const live = Boolean(d.liveBroadcast);
                  const refLabel = cleanDisplay(d.reference) ?? d.dealId;
                  const act = getDealActionState(d, nowMs);
                  const canDismiss = canDismissDeal(d);
                  const dealPreflightHint = live ? livePreflightFor(d) : null;
                  const bsTone =
                    d.broadcastStatus === "confirmed" || d.broadcastStatus === "reclaimed"
                      ? "green"
                      : d.broadcastStatus === "reverted" ||
                          d.broadcastStatus === "approveReverted" ||
                          d.broadcastStatus === "reclaimReverted"
                        ? "red"
                        : "amber";
                  const checkBtn = (primary: boolean) => (
                    <button
                      className={`${primary ? "cloak-btn-primary" : "cloak-btn-secondary"} inline-flex items-center gap-1.5`}
                      disabled={busy}
                      onClick={() =>
                        void runAction<{ receipt: { status: string; txHash: string } }>(
                          "reconcile_onchain",
                          { dealId: d.dealId },
                          (r) =>
                            setDealNote(d.dealId, {
                              tone: "info",
                              text: `Transaction ${r.receipt.txHash.slice(0, 12)}… is ${r.receipt.status}.`,
                            }),
                          true,
                          undefined,
                          {
                            tag: `check:${d.dealId}`,
                            onErr: (m) => setDealNote(d.dealId, { tone: "err", text: m }),
                          }
                        )
                      }
                    >
                      {busyIcon(`check:${d.dealId}`)}
                      {isBusyTag(`check:${d.dealId}`) ? "Checking…" : "Check Status"}
                    </button>
                  );
                  return (
                    <SubtlePanel key={d.dealId} className="space-y-2">
                      <div className={row}>
                        <span className="min-w-0 font-semibold line-clamp-2"><bdi>{refLabel}</bdi></span>
                        <div className="flex shrink-0 flex-wrap items-center gap-1.5">
                          <StatusPill tone={live ? "amber" : "neutral"}>{live ? networkMeta(d.network).label : "Simulation"}</StatusPill>
                          {live && d.broadcastStatus && <StatusPill tone={bsTone}>{formatBroadcastStatus(d.broadcastStatus)}</StatusPill>}
                          {act.kind === "demandExpired" && <StatusPill tone="amber">Deadline Passed</StatusPill>}
                          <StatusPill tone="neutral">{formatDealStage(d.stage)}</StatusPill>
                          <span className="whitespace-nowrap font-semibold tabular-nums">{usd(d.totalCents)}</span>
                        </div>
                      </div>
                      <p className="text-[12px] text-sec tabular-nums">
                        {grouped(d.gpuCount)} × {d.gpu} · {plural(d.hours, "hour")}
                        {cleanDisplay(d.reclaimDeadlineUtc)
                          ? ` · Reclaim after ${d.reclaimDeadlineUtc}`
                          : ""}
                      </p>
                      <div className="flex flex-wrap gap-2 text-[11px] font-mono-cloak text-sec">
                        {([
                          ["Approve Tx", d.approveTxHash, "approve tx hash"],
                          ["Escrow Tx", d.escrowTxHash, "escrow tx hash"],
                          ["UID", d.escrowUid, "escrow UID"],
                          ["Reclaim Tx", d.reclaimTxHash, "reclaim tx hash"],
                        ] as const)
                          .filter(([, h]) => Boolean(h))
                          .map(([lbl, h, desc]) => (
                            <button
                              key={lbl}
                              type="button"
                              title={h!}
                              className="underline decoration-dotted"
                              onClick={() => void copy(h!, desc)}
                            >
                              {lbl}: {shortHash(h!)}
                            </button>
                          ))}
                      </div>
                      <details className="text-[11px] text-sec">
                        <summary className="cursor-pointer">Cryptographic details</summary>
                        <div className="mt-1 space-y-0.5 font-mono-cloak" dir="ltr">
                          {d.escrowContract && <p>Contract: {d.escrowContract}</p>}
                          <p>Step A: {d.approvalDigestA}</p>
                          <p>Step B: {d.approvalDigestB}</p>
                        </div>
                      </details>
                      {live && (act.kind === "readyToLock" || act.kind === "resumeLock") && dealPreflightHint && (
                        <AlertBanner tone="warn" title={dealPreflightHint} />
                      )}
                      <div className="flex flex-wrap items-center gap-2">
                        {act.kind === "demandExpired" && (
                          <button
                            className="cloak-btn-primary inline-flex items-center gap-1.5"
                            disabled={busy}
                            onClick={() => void restageExpiredDeal(d)}
                          >
                            Re-stage Fresh Terms
                          </button>
                        )}
                        {(act.kind === "readyToLock" || act.kind === "resumeLock") && !d.stepAApprovedAtUtc && (
                          <button
                            className="cloak-btn-secondary inline-flex items-center gap-1.5"
                            disabled={busy}
                            onClick={() =>
                              void runAction(
                                "approve_step_a",
                                { dealId: d.dealId, expectedDigestA: d.approvalDigestA },
                                () =>
                                  setDealNote(d.dealId, {
                                    tone: "ok",
                                    text: "Compute terms confirmed. Next: approve and lock escrow.",
                                  }),
                                true,
                                undefined,
                                {
                                  tag: `step_a:${d.dealId}`,
                                  onErr: (m) => setDealNote(d.dealId, { tone: "err", text: m }),
                                }
                              )
                            }
                          >
                            {busyIcon(`step_a:${d.dealId}`)}
                            {isBusyTag(`step_a:${d.dealId}`) ? "Confirming…" : "Confirm Terms"}
                          </button>
                        )}
                        {(act.kind === "readyToLock" || act.kind === "resumeLock") && d.stepAApprovedAtUtc && (
                          live ? (
                            <button
                              className="cloak-btn-primary inline-flex items-center gap-1.5"
                              disabled={busy || Boolean(dealPreflightHint)}
                              onClick={() =>
                                void runAction(
                                  "live_lock_escrow",
                                  { dealId: d.dealId, expectedDigestB: d.approvalDigestB },
                                  () =>
                                    setDealNote(d.dealId, {
                                      tone: "ok",
                                      text: `Escrow broadcast for ${d.dealId}.`,
                                    }),
                                  true,
                                  undefined,
                                  {
                                    tag: `lock:${d.dealId}`,
                                    onErr: (m) => setDealNote(d.dealId, { tone: "err", text: m }),
                                  }
                                )
                              }
                            >
                              {busyIcon(`lock:${d.dealId}`)}
                              {isBusyTag(`lock:${d.dealId}`)
                                ? "Locking…"
                                : act.kind === "resumeLock"
                                  ? "Resume Lock USDC"
                                  : "Approve & Lock USDC"}
                            </button>
                          ) : (
                            <button
                              className="cloak-btn-primary inline-flex items-center gap-1.5"
                              disabled={busy}
                              onClick={() =>
                                void runAction(
                                  "approve_step_b",
                                  {
                                    dealId: d.dealId,
                                    expectedDigestB: d.approvalDigestB,
                                    liveBroadcast: false,
                                  },
                                  () =>
                                    setDealNote(d.dealId, {
                                      tone: "ok",
                                      text: `Simulated escrow locked (${d.dealId}). No funds left your wallet.`,
                                    }),
                                  true,
                                  undefined,
                                  {
                                    tag: `lock:${d.dealId}`,
                                    onErr: (m) => setDealNote(d.dealId, { tone: "err", text: m }),
                                  }
                                )
                              }
                            >
                              {busyIcon(`lock:${d.dealId}`)}
                              {isBusyTag(`lock:${d.dealId}`)
                                ? "Locking…"
                                : "Approve & Lock Simulation"}
                            </button>
                          )
                        )}
                        {(act.kind === "awaitingApproveTx" || act.kind === "awaitingEscrowConfirm" || act.kind === "awaitingReclaimConfirm")
                          ? checkBtn(true)
                          : (live && (d.escrowTxHash || d.approveTxHash || d.reclaimTxHash) && checkBtn(false))}
                        {act.kind === "fulfilledSim" && (
                          <button
                            className="cloak-btn-primary inline-flex items-center gap-1.5"
                            disabled={busy}
                            onClick={() =>
                              void runAction(
                                "settle_or_reclaim",
                                { dealId: d.dealId, action: "settle" },
                                () =>
                                  setDealNote(d.dealId, {
                                    tone: "ok",
                                    text: "Simulated escrow settled.",
                                  }),
                                true,
                                undefined,
                                {
                                  tag: `settle:${d.dealId}`,
                                  onErr: (m) => setDealNote(d.dealId, { tone: "err", text: m }),
                                }
                              )
                            }
                          >
                            {busyIcon(`settle:${d.dealId}`)}
                            {isBusyTag(`settle:${d.dealId}`) ? "Settling…" : "Settle Escrow"}
                          </button>
                        )}
                        {act.kind === "fulfilledLive" && <StatusPill tone="green">Hardware Verified · On-Chain</StatusPill>}
                        {act.kind === "disputedWaiting" && <StatusPill tone="amber">Reclaim unlocks {act.remaining}</StatusPill>}
                        {act.kind === "readyToReclaim" && (
                          live ? (
                            <button
                              className="cloak-btn-primary inline-flex items-center gap-1.5"
                              disabled={busy || !d.escrowUid}
                              onClick={() =>
                                void runAction(
                                  "live_reclaim_escrow",
                                  { dealId: d.dealId },
                                  () =>
                                    setDealNote(d.dealId, {
                                      tone: "ok",
                                      text: `Reclaim broadcast for ${d.dealId}.`,
                                    }),
                                  true,
                                  undefined,
                                  {
                                    tag: `reclaim:${d.dealId}`,
                                    onErr: (m) => setDealNote(d.dealId, { tone: "err", text: m }),
                                  }
                                )
                              }
                            >
                              {busyIcon(`reclaim:${d.dealId}`)}
                              {isBusyTag(`reclaim:${d.dealId}`) ? "Reclaiming…" : "Reclaim USDC"}
                            </button>
                          ) : (
                            <button
                              className="cloak-btn-primary inline-flex items-center gap-1.5"
                              disabled={busy}
                              onClick={() =>
                                void runAction(
                                  "settle_or_reclaim",
                                  { dealId: d.dealId, action: "reclaim" },
                                  () =>
                                    setDealNote(d.dealId, {
                                      tone: "ok",
                                      text: "Simulated escrow reclaimed.",
                                    }),
                                  true,
                                  undefined,
                                  {
                                    tag: `reclaim:${d.dealId}`,
                                    onErr: (m) => setDealNote(d.dealId, { tone: "err", text: m }),
                                  }
                                )
                              }
                            >
                              {busyIcon(`reclaim:${d.dealId}`)}
                              {isBusyTag(`reclaim:${d.dealId}`)
                                ? "Reclaiming…"
                                : "Reclaim Full Escrow"}
                            </button>
                          )
                        )}
                        {canDismiss && (
                          <button
                            className="cloak-btn-secondary inline-flex items-center gap-1.5"
                            disabled={busy}
                            onClick={() =>
                              void runAction(
                                "dismiss_deal",
                                { dealId: d.dealId },
                                () => setNotice(`Dismissed staged deal ${d.dealId}.`),
                                true,
                                undefined,
                                {
                                  tag: `dismiss:${d.dealId}`,
                                  onErr: (m) => setDealNote(d.dealId, { tone: "err", text: m }),
                                }
                              )
                            }
                          >
                            {busyIcon(`dismiss:${d.dealId}`)}Dismiss
                          </button>
                        )}
                        <button
                          className="cloak-btn-secondary inline-flex items-center gap-1.5"
                          disabled={busy}
                          onClick={() =>
                            void runAction<EphemeralNodeSpecDto>(
                              "ephemeral_node_spec",
                              { dealId: d.dealId, modelId: "Qwen/Qwen3-32B-FP8", engine: "vllm" },
                              (spec) => setEphemeralSpec({ dealId: d.dealId, spec }),
                              false,
                              undefined,
                              { tag: `node:${d.dealId}` }
                            )
                          }
                        >
                          {busyIcon(`node:${d.dealId}`)}
                          {isBusyTag(`node:${d.dealId}`) ? "Preparing…" : "Private Node Setup"}
                        </button>
                        <button
                          className="cloak-btn-secondary inline-flex items-center gap-1.5"
                          disabled={busy}
                          onClick={() =>
                            void runAction<ShieldedFundingPlanDto>(
                              "shielded_funding_plan",
                              { dealId: d.dealId },
                              (plan) => setFundingPlan({ dealId: d.dealId, plan }),
                              false,
                              undefined,
                              { tag: `fund:${d.dealId}` }
                            )
                          }
                        >
                          {busyIcon(`fund:${d.dealId}`)}
                          {isBusyTag(`fund:${d.dealId}`) ? "Planning…" : "Private Funding Plan"}
                        </button>
                      </div>
                      {renderInlineNote(dealNotes[d.dealId] ?? null)}
                      {(act.kind === "readyToVerify" ||
                        act.kind === "disputedWaiting" ||
                        (act.kind === "readyToReclaim" && d.stage === "disputed")) && (
                        <div className="space-y-1.5 border-t border-subtle pt-2">
                          <textarea
                            aria-label={`Hardware probe for ${d.dealId}`}
                            rows={2}
                            className="cloak-input w-full font-mono-cloak text-[11px]"
                            placeholder="Paste nvidia-smi --query-gpu=name,memory.total,ecc.mode.current --format=csv,noheader"
                            value={probe} onChange={(e) => setProbeByDeal((prev) => ({ ...prev, [d.dealId]: e.target.value }))} />
                          <div className="flex flex-wrap gap-2">
                            <button className="cloak-btn-primary inline-flex items-center gap-1.5" disabled={busy} onClick={() => {
                              if (!probe.trim()) {
                                setDealNote(d.dealId, {
                                  tone: "info",
                                  text: `Paste nvidia-smi output above, or select Try Valid ${d.gpu} to test verification.`,
                                });
                                return;
                              }
                              void runAction<AlkahestDealDto>(
                                "verify_hardware",
                                { dealId: d.dealId, rawText: probe },
                                (u) =>
                                  setDealNote(
                                    d.dealId,
                                    u.hardwareReport?.passed
                                      ? {
                                          tone: "ok",
                                          text: "Hardware verified. Proof and receipt ready to copy.",
                                        }
                                      : {
                                          tone: "warn",
                                          text: "Hardware mismatch — escrow eligible for reclaim.",
                                        }
                                  ),
                                true,
                                undefined,
                                {
                                  tag: `verify:${d.dealId}`,
                                  onErr: (m) => setDealNote(d.dealId, { tone: "err", text: m }),
                                }
                              );
                            }}>{busyIcon(`verify:${d.dealId}`)}{isBusyTag(`verify:${d.dealId}`) ? "Verifying…" : "Verify Hardware"}</button>
                            <button
                              className="cloak-btn-secondary"
                              onClick={() =>
                                void copy(
                                  guardedHardwareProbeCommand(d.reference, d.dealId),
                                  "hardware check command"
                                )
                              }
                            >
                              Copy SSH Command
                            </button>
                            <button
                              className="cloak-btn-secondary"
                              onClick={() => {
                                const s = sampleHardwareProbe(d.gpu, d.gpuCount);
                                setProbeByDeal((prev) => ({ ...prev, [d.dealId]: s.text }));
                              }}
                            >
                              Try Valid {d.gpu}
                            </button>
                            <button
                              className="cloak-btn-secondary"
                              onClick={() =>
                                setProbeByDeal((prev) => ({
                                  ...prev,
                                  [d.dealId]: "NVIDIA L40S, 48 GiB, ECC Off",
                                }))
                              }
                            >
                              Try Spoofed GPU
                            </button>
                          </div>
                        </div>
                      )}
                    {d.hardwareReport && (
                      <AlertBanner tone={d.hardwareReport.passed ? "ok" : "err"} title={d.hardwareReport.passed
                        ? `Hardware Verified: ${d.hardwareReport.deliveredCount} × ${
                            d.hardwareReport.deliveredGpu
                          } (${d.hardwareReport.deliveredVramGb} GB)`
                        : `Hardware Mismatch: ${d.hardwareReport.failureReasons.join("; ")}`} />
                    )}
                    {d.receipt && (
                      <div className="flex flex-wrap gap-2">
                        <button
                          className="cloak-btn-secondary"
                          onClick={() =>
                            void copy(d.receipt!.shareableMarkdown, "verification proof")
                          }
                        >
                          Copy Proof
                        </button>
                        <button
                          className="cloak-btn-secondary"
                          onClick={() => void copy(d.receipt!.receiptSha256, "receipt hash")}
                        >
                          Copy Receipt Hash
                        </button>
                      </div>
                    )}
                    </SubtlePanel>
                  );
                })}
                <PagedFooter total={deals.length} limit={dealsLimit} setLimit={setDealsLimit} singular="deal" />
              </>}
            {ephemeralSpec && (
              <SubtlePanel className="space-y-1">
                <p className="font-semibold">Ephemeral {ephemeralSpec.spec.engine.toUpperCase()} Node · {ephemeralSpec.dealId}</p>
                <p className="text-[12px] text-sec">{ephemeralSpec.spec.transport} · Auto-teardown {ephemeralSpec.spec.leaseExpiresUtc}</p>
                {ephemeralSpec.spec.blockReason ? <AlertBanner tone="err" title={ephemeralSpec.spec.blockReason} /> : (
                  <><pre className="overflow-x-auto font-mono-cloak text-[11px]">{ephemeralSpec.spec.launchCommand}</pre>
                    <button className="cloak-btn-secondary" onClick={() => void copy(ephemeralSpec.spec.launchCommand, "launch command")}>Copy Launch Command</button></>
                )}
              </SubtlePanel>
            )}
            {fundingPlan && (
              <SubtlePanel className="space-y-1">
                <p className="font-semibold">Shielded Funding Plan · {fundingPlan.dealId}</p>
                <p className="text-[12px] text-sec">{fundingPlan.plan.privacyRail} · {fundingPlan.plan.ephemeralBuyerNote}</p>
                <p className="font-mono-cloak text-[11px]">{fundingPlan.plan.exactU256Hex}</p>
              </SubtlePanel>
            )}
          </SectionCard>
          <SectionCard title="Local quote review">
            {selected && !selected.reason ? <>
              <QuoteSummary quote={selected} />
              <p dir="auto" className="text-sec">{unknowns}</p>
              <div className="flex flex-wrap gap-2">{prepare}{market}
                <button className="cloak-btn-secondary" onClick={() => edit({ review: null })}>Clear review</button></div>
            </> : <>
              <p dir="auto">{selected ? "Row " + selected.id + " is excluded: " + selected.reason
                : draft.review ? "Row " + draft.review + " is no longer in your quotes."
                  : "No quote under review. Choose a matching quote in Market."}</p>
              <div className="flex flex-wrap gap-2">{market}
                {draft.review && <button className="cloak-btn-secondary" onClick={() => edit({ review: null })}>Clear review</button>}</div>
            </>}
          </SectionCard>
        </>}
        {draft.tab === "Sell" && <SectionCard title="Local gross estimate" subtitle="Estimate only · Does not publish a listing or offer capacity">
          <div className={fields}>
            {numberField("floor", "Minimum VM price (USD/hour)", "3.50")}
            {numberField("sellHours", "Fixed term (hours)", "24")}
          </div>
          <p dir="ltr" className="tabular-nums">{rate && validHours(draft.sellHours)
            ? usd(rate * Number(draft.sellHours)) + " gross before power, idle time and fees"
            : "Enter a positive hourly price with up to two decimals and 1–9,999 whole hours."}</p>
        </SectionCard>}
        {draft.tab === "Agents & activity" && <>
          <SectionCard title="Coding Agents" subtitle="Agents can compare offers and draft escrow proposals. Only you can approve spend.">
            <p className="font-mono-cloak text-[12px] text-sec">http://127.0.0.1:{state.doorPort}/v1/context/mcp</p>
            <div className="flex flex-wrap gap-1.5">
              {MCP_TOOLS.map((t) => <code key={t} className="rounded bg-subtle px-2 py-0.5 font-mono-cloak text-[11px]">{t}</code>)}
            </div>
            {(snapshot?.actionGraph?.blockedAgentTools.length ?? 0) > 0 && (
              <div className="space-y-1 rounded-[8px] border border-subtle bg-subtle/60 p-2 text-[12px]">
                <p className="font-medium text-amber-500">Tools currently waiting on setup:</p>
                {snapshot!.actionGraph!.blockedAgentTools.map((b) => (
                  <p key={b.code} className="text-sec"><code className="font-mono-cloak text-[11px]">{b.code}</code> — {b.summary} {b.humanAction}</p>
                ))}
              </div>
            )}
            <CopyButton
              value={AGENT_PROMPT} label="Copy Agent Prompt" copiedLabel="Prompt Copied"
              announceMsg="Copied agent prompt" onAnnounce={onAnnounce} className="cloak-btn-primary"
            />
          </SectionCard>
          <SectionCard title={pendingProps.length ? `Pending Proposals (${grouped(pendingProps.length)})` : "Pending Proposals"}>
            {pendingProps.length === 0 ? <p className="text-sec">No pending proposals from connected agents.</p>
              : <>
                {pendingProps.slice(0, proposalsLimit).map((p) => {
                  const expired = isDeadlineExpired(p.reclaimDeadlineUtc, nowMs);
                  return (
                    <SubtlePanel key={p.proposalId} className="space-y-1.5">
                      <div className={row}>
                        <span className="min-w-0 font-semibold line-clamp-2">
                          <bdi>{cleanDisplay(p.callerLabel) ?? "Connected Agent"}</bdi> → <bdi>{cleanDisplay(p.reference) ?? "Offer"}</bdi>
                        </span>
                        <div className="flex shrink-0 items-center gap-1.5">
                          {expired && <StatusPill tone="amber">Expired</StatusPill>}
                          <span className="whitespace-nowrap font-semibold tabular-nums">{usd(p.totalCents)}</span>
                        </div>
                      </div>
                      <p className="text-[12px] text-sec tabular-nums line-clamp-2">
                        {grouped(p.gpuCount)} × {p.gpu} · {plural(p.hours, "hour")}
                        {cleanDisplay(p.rationale) ? ` · ${p.rationale}` : ""}
                      </p>
                      <div className="flex flex-wrap gap-2">
                        {!expired && (
                          <button
                            className="cloak-btn-primary"
                            disabled={busy}
                            onClick={() =>
                              void runAction(
                                "resolve_proposal",
                                { proposalId: p.proposalId, approve: true },
                                () => {
                                  setNotice("Proposal staged in simulation mode in Deals.");
                                  show("My deals");
                                },
                                true
                              )
                            }
                          >
                            Review & Stage
                          </button>
                        )}
                        <button
                          className="cloak-btn-secondary"
                          disabled={busy}
                          onClick={() =>
                            void runAction(
                              "resolve_proposal",
                              { proposalId: p.proposalId, approve: false },
                              () =>
                                setNotice(
                                  expired ? "Expired proposal dismissed." : "Proposal declined."
                                ),
                              true
                            )
                          }
                        >
                          {expired ? "Dismiss Expired" : "Decline"}
                        </button>
                      </div>
                    </SubtlePanel>
                  );
                })}
                <PagedFooter total={pendingProps.length} limit={proposalsLimit} setLimit={setProposalsLimit} singular="proposal" />
              </>}
          </SectionCard>
          <SectionCard title="Bounty Margin" subtitle="Keep compute costs under 60% of a bounty payout">
            <div className={fields}>
              <label className={label}>Bounty payout (USD)<input className="cloak-input tabular-nums" dir="ltr" value={bountyPayout} onChange={(e) => setBountyPayout(e.target.value)} /></label>
              <label className={label}>Compute cap (USD)<input className="cloak-input tabular-nums" dir="ltr" value={bountyCompute} onChange={(e) => setBountyCompute(e.target.value)} /></label>
            </div>
            <button className="cloak-btn-secondary inline-flex items-center gap-1.5" disabled={busy} onClick={() => {
              setMarginNote(null);
              const p = cents(bountyPayout);
              const c = cents(bountyCompute);
              if (!p || c === null) { setMarginNote({ tone: "warn", text: "Enter valid USD amounts (for example 500.00 and 120.00)." }); return; }
              void runAction<BountyMarginReportDto>("check_bounty_margin", { bountyId: "regents-bounty", bountyPayoutCents: p, computeCostCents: c }, setBountyMargin, false, undefined, { tag: "check_bounty_margin", onErr: (m) => setMarginNote({ tone: "err", text: m }) });
            }}>{busyIcon("check_bounty_margin")}{isBusyTag("check_bounty_margin") ? "Checking…" : "Check Margin"}</button>
            {renderInlineNote(marginNote)}
            {bountyMargin && <AlertBanner tone={bountyMargin.withinSafeMargin ? "ok" : "warn"} title={bountyMargin.rationale} />}
          </SectionCard>
          <SectionCard title="Isolated Local Chat review brief">
            {selected && <p dir="auto" role="status" className="font-medium">{selected.reason
              ? "Row " + selected.id + " excluded from this brief. " + selected.reason
              : "Row " + selected.id + " under review · No agreement or payment"}</p>}
            {text ? <>
              <SubtlePanel className="select-text whitespace-pre-wrap"><p dir="ltr">{text}</p></SubtlePanel>
              <p dir="auto" className="text-sec">Only matching terms enter the brief. Seller references stay here. Nothing is sent and no access is granted. Unsent drafts persist per conversation in Chat.</p>
              <div className="flex flex-wrap gap-2">
                <button className="cloak-btn-primary" disabled={!chatAvailable} onClick={() => handoff(true)}>Draft in Local Chat</button>
                <button className="cloak-btn-secondary" onClick={() => handoff(false)}>Copy brief</button>
                {market}
              </div>
              {!chatAvailable && <p dir="auto">Local Chat is busy. Copy the brief or try again when Chat is ready.</p>}
              <p dir="auto" className="text-sec">Paste public quote lines back into Market for comparison.</p>
            </> : <><p dir="auto">Complete the request in Market before preparing a brief.</p>{market}</>}
          </SectionCard>
        </>}
      </>}
    </div>
  );
}
