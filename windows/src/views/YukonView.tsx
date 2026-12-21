import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { ArrowUpRight, ChevronLeft, ChevronRight, FolderSearch, ShieldCheck, Trash2, X } from "lucide-react";
import { cloakIpc, pickFolderDialog, plural } from "../lib/ipc";
import { errText, formatBytes, formatDateTime } from "../lib/format";
import { useCopyText } from "../lib/hooks";
import {
  YUKON_CACHE_KEY, YUKON_LENSES, YUKON_STATUSES, buildDraftText, buildGuardedAgentCommand,
  YUKON_TRACE_POLICY_CMD, buildSolverMcpPrompt, buildYukonSubmitCommand, type YukonTracePolicyVerdict,
  diffInspections, emptyCache, emptyTrackState, evaluateYukonActionGraph, isApprovalExpired,
  medianMs, mergeSharedLedger, nextYukonBoundaryMs, patchExperimentList, readYukonCache,
  receiptMatches, summarizeDoorAttribution, toSharedLedgerEntry, trackMatches, trackStateLabel,
  validTrials, writeYukonCache, yukonOpPhaseLabel,
  type YukonActionTarget, type YukonCache, type YukonCheckoutInspectReply, type YukonExperiment,
  type YukonExperimentStatus, type YukonFrontierPoint, type YukonLens, type YukonParetoPoint,
  type YukonPreflightReply, type YukonReceipt, type YukonReply, type YukonSharedLedgerEntry,
  type YukonSubmissionOp, type YukonTrack, type YukonTrackState,
} from "../lib/yukon";
import type { ActivityEntryDto, AppStateSnapshot, Phase3RuntimeStatusDto } from "../types/cloak";
import { ChoicePills, Disclosure, ExternalBrowserConfirmModal, StatusPill } from "../components/Controls";
import { IntegrationLogo } from "../components/ProviderLogos";
import { AlertBanner, CopyButton, InlineConfirmButton, ProgressBar, RefreshButton, SectionCard, SubtlePanel } from "../components/primitives";

type SubTab = "challenges" | "runs" | "submissions" | "settings";
type LedgerFilter = "all" | "active" | "deadEnd" | "wins";
interface Props {
  state: AppStateSnapshot;
  phase3Status: Phase3RuntimeStatusDto | null;
  chatAvailable: boolean;
  onOpenGeneral: () => void;
  onStartTor: () => void;
  onOpenInChat: (draft: string) => void;
  onAnnounce: (msg: string) => void;
  onOpenApps?: () => void;
  onOpenModels?: () => void;
  onOpenCloud?: () => void;
  onOpenFunds?: () => void;
}
interface PlotDot { id: string; x: number; y: number; promoted: boolean; primary: boolean; summary: string; }

const CHART_W = 560, CHART_H = 136;
const emptyDraft = {
  model: "", harness: "", note: "", remoteId: "", resolutionNote: "", reviewedSha: "", dryRunJson: "", rawSubmitOutput: "",
};
const SUB_TABS: ReadonlyArray<{ value: SubTab; label: string }> = [
  { value: "challenges", label: "Challenges" },
  { value: "runs", label: "Runs" },
  { value: "submissions", label: "Submissions" },
  { value: "settings", label: "Settings" },
];

function YukonInlineFilter({
  placeholder, ariaLabel, value, onChange, shown, total, alwaysVisible = false,
}: {
  placeholder: string;
  ariaLabel: string;
  value: string;
  onChange: (next: string) => void;
  shown: number;
  total: number;
  alwaysVisible?: boolean;
}) {
  const active = value.trim().length > 0;
  if (!alwaysVisible && total <= 5 && !active) return null;
  return (
    <div className="flex flex-wrap items-center gap-2">
      <input value={value} maxLength={256} onChange={(e) => onChange(e.target.value)}
        placeholder={placeholder} aria-label={ariaLabel} className="cloak-input flex-1 min-w-[180px] text-[12px]" />
      {active && (
        <div className="flex items-center gap-1.5 text-[11.5px] text-sec tabular-nums">
          <span>{shown.toLocaleString()} of {total.toLocaleString()}</span>
          <button type="button" className="cloak-btn-secondary px-2 py-0.5 text-[11px]" onClick={() => onChange("")}>Clear</button>
        </div>
      )}
    </div>
  );
}

function YukonFilteredDisclosure({
  title, open, onToggle, badge, placeholder, ariaLabel, query, onQuery, shown, total, emptyText, children,
}: {
  title: string;
  open: boolean;
  onToggle: () => void;
  badge?: ReactNode;
  placeholder: string;
  ariaLabel: string;
  query: string;
  onQuery: (next: string) => void;
  shown: number;
  total: number;
  emptyText: string;
  children: ReactNode;
}) {
  return (
    <Disclosure title={title} open={open} onToggle={onToggle} badge={badge}>
      <div className="space-y-1.5">
        <YukonInlineFilter placeholder={placeholder} ariaLabel={ariaLabel} value={query} onChange={onQuery} shown={shown} total={total} />
        <div className="space-y-1 max-h-56 overflow-auto">
          {shown === 0 ? <p className="text-[11.5px] text-sec">{emptyText}</p> : children}
        </div>
      </div>
    </Disclosure>
  );
}

function YukonSvgPlot({ title, summary, ariaLabel, dots, pathD, pathWidth = 2, extraSvg, legend, navLabel, onSelectReceipt }: {
  title: string; summary: string; ariaLabel: string; dots: PlotDot[]; pathD: string; pathWidth?: number; extraSvg?: ReactNode; legend?: ReactNode; navLabel: string; onSelectReceipt: (id: string) => void;
}) {
  const [idx, setIdx] = useState<number | null>(null);
  useEffect(() => { setIdx(null); }, [dots.length, title]);
  const activeIdx = idx !== null && idx >= 0 && idx < dots.length ? idx : null, active = activeIdx !== null ? dots[activeIdx] : null;
  const stepFocus = (delta: number) => setIdx(((activeIdx ?? (delta > 0 ? -1 : dots.length)) + delta + dots.length) % dots.length);
  return (
    <SubtlePanel className="space-y-2">
      <div className="flex flex-wrap items-center justify-between gap-2 text-[12px]"><span className="font-semibold">{title}</span><span className="text-sec tabular-nums">{active ? active.summary : summary}</span></div>
      <svg viewBox={`0 0 ${CHART_W} ${CHART_H}`} className="h-[132px] w-full" role="img" aria-label={ariaLabel}>
        {[0.25, 0.5, 0.75].map((f) => <line key={f} x1={0} x2={CHART_W} y1={CHART_H * f} y2={CHART_H * f} stroke="currentColor" strokeOpacity={0.08} />)}
        {extraSvg}
        {pathD && <path d={pathD} fill="none" stroke="var(--accent, #2563eb)" strokeWidth={pathWidth} strokeLinecap="round" strokeLinejoin="round" />}
        {dots.map((d, i) => <circle key={d.id} cx={d.x} cy={d.y} r={activeIdx === i ? 5.5 : d.promoted ? 4.5 : d.primary ? 4 : 2.7} fill={d.promoted ? "#16a34a" : d.primary ? "var(--accent, #2563eb)" : "currentColor"} fillOpacity={d.promoted || d.primary ? 0.95 : 0.42} className="cursor-pointer" onMouseEnter={() => setIdx(i)} onClick={() => onSelectReceipt(d.id)} />)}
      </svg>
      <div className={`flex flex-wrap items-center gap-2 text-[11px] text-sec ${legend ? "justify-between" : "justify-end"}`}>
        {legend}
        <div className="flex items-center gap-1">
          <button type="button" className="cloak-btn-secondary px-1.5 py-0.5 text-[11px]" onClick={() => stepFocus(-1)} aria-label={`Previous ${navLabel} point`}><ChevronLeft size={12} /></button>
          <button type="button" className="cloak-btn-secondary px-1.5 py-0.5 text-[11px]" onClick={() => stepFocus(1)} aria-label={`Next ${navLabel} point`}><ChevronRight size={12} /></button>
          {active && <button type="button" className="cloak-btn-secondary px-2 py-0.5 text-[11px]" onClick={() => onSelectReceipt(active.id)}>Inspect receipt</button>}
        </div>
      </div>
    </SubtlePanel>
  );
}

function FrontierSvgChart({ points, unit, localEstimateMs, onSelectReceipt }: { points: YukonFrontierPoint[]; unit: string; localEstimateMs: number | null; onSelectReceipt: (id: string) => void }) {
  const valid = useMemo(() => points.filter((p) => Number.isFinite(p.scoreValue)), [points]);
  const record = useMemo(() => [...valid].reverse().find((p) => p.isRecord) ?? null, [valid]);
  if (valid.length === 0) return <SubtlePanel><p className="text-[12px] text-sec">No comparable accepted scores to plot yet.</p></SubtlePanel>;
  const hasEst = localEstimateMs !== null && Number.isFinite(localEstimateMs), vals = valid.map((p) => p.scoreValue).concat(hasEst ? [localEstimateMs!] : []);
  const rawLo = Math.min(...vals), rawHi = Math.max(...vals), pad = Math.max((rawHi - rawLo) * 0.14, Math.abs(rawLo) * 0.02, 0.5), lo = rawLo - pad, span = Math.max(rawHi + pad - lo, 1e-9);
  const yOf = (v: number) => CHART_H - ((v - lo) / span) * (CHART_H - 20) - 10;
  let stepD = "", lastY: number | null = null;
  const dots: PlotDot[] = valid.map((pt, i) => {
    const x = valid.length <= 1 ? CHART_W / 2 : 14 + ((CHART_W - 28) * i) / (valid.length - 1), y = yOf(pt.scoreValue);
    if (pt.isRecord) { stepD += lastY === null ? `M${x} ${y}` : ` L${x} ${lastY} L${x} ${y}`; lastY = y; }
    else if (lastY !== null && i === valid.length - 1) stepD += ` L${x} ${lastY}`;
    return { id: pt.id, x, y, promoted: pt.promoted, primary: pt.isRecord, summary: `${pt.solver} · ${pt.scoreText}${unit}${pt.promoted ? " · Promoted" : pt.isRecord ? " · Record" : ""}` };
  });
  return (
    <YukonSvgPlot title="Frontier progression" navLabel="frontier" dots={dots} pathD={stepD} onSelectReceipt={onSelectReceipt}
      summary={record ? `Frontier · ${record.scoreText}${unit} (${valid.length} accepted)` : ""}
      ariaLabel={`Frontier progression chart with ${valid.length} accepted submissions${record ? `, record ${record.scoreText}${unit}` : ""}`}
      extraSvg={hasEst ? <line x1={0} x2={CHART_W} y1={yOf(localEstimateMs!)} y2={yOf(localEstimateMs!)} stroke="#f59e0b" strokeDasharray="5 4" strokeWidth={1.5} /> : undefined}
      legend={<div className="flex flex-wrap items-center gap-3"><span>Blue: Frontier record</span><span>Green: Promoted</span>{hasEst && <span className="text-warn tabular-nums">Dashed: Local dev p50 {localEstimateMs!.toFixed(2)}{unit} (unverified)</span>}</div>} />
  );
}

function ParetoSvgChart({ points, objectives, onSelectReceipt }: { points: YukonParetoPoint[]; objectives: Array<{ name: string; direction: string }>; onSelectReceipt: (id: string) => void }) {
  const valid = useMemo(() => points.filter((p) => Number.isFinite(p.x) && Number.isFinite(p.y)), [points]);
  const front = useMemo(() => valid.filter((p) => p.onFrontier).sort((a, b) => a.x - b.x), [valid]);
  if (valid.length === 0) return null;
  const xs = valid.map((p) => p.x), ys = valid.map((p) => p.y), xLo = Math.min(...xs), xSpan = Math.max(Math.max(...xs) - xLo, 1e-9), yLo = Math.min(...ys), ySpan = Math.max(Math.max(...ys) - yLo, 1e-9);
  const proj = (p: YukonParetoPoint) => ({ x: 14 + ((CHART_W - 28) * (p.x - xLo)) / xSpan, y: CHART_H - 14 - ((CHART_H - 28) * (p.y - yLo)) / ySpan });
  const frontD = front.length >= 2 ? front.map((p, i) => { const c = proj(p); return `${i === 0 ? "M" : "L"}${c.x} ${c.y}`; }).join(" ") : "";
  const dots: PlotDot[] = valid.map((pt) => ({ id: pt.id, ...proj(pt), promoted: pt.promoted, primary: pt.onFrontier, summary: `${pt.solver} · (${pt.x.toPrecision(3)}, ${pt.y.toPrecision(3)})${pt.onFrontier ? " · Frontier" : ""}` }));
  return (
    <YukonSvgPlot title="Pareto frontier" navLabel="Pareto" dots={dots} pathD={frontD} pathWidth={1.75} onSelectReceipt={onSelectReceipt}
      summary={`${front.length} non-dominated of ${valid.length} · ${objectives[0]?.name || "Objective 1"} vs ${objectives[1]?.name || "Objective 2"}`}
      ariaLabel={`Pareto scatter plot with ${front.length} non-dominated points across ${valid.length} solutions`} />
  );
}

export function YukonView({
  state, phase3Status, chatAvailable, onOpenGeneral, onStartTor, onOpenInChat, onAnnounce,
  onOpenApps, onOpenModels, onOpenCloud, onOpenFunds,
}: Props) {
  const [cache, setCache] = useState<YukonCache>(() => readYukonCache());
  const cacheRef = useRef<YukonCache>(cache);
  cacheRef.current = cache;
  const [subTab, setSubTab] = useState<SubTab>("challenges");
  const [query, setQuery] = useState("");
  const [cryptoOnly, setCryptoOnly] = useState(false);
  const [statusFilter, setStatusFilter] = useState<"All" | "Open" | "Closed">("All");
  const [resultQuery, setResultQuery] = useState("");
  const [ledgerFilter, setLedgerFilter] = useState<LedgerFilter>("all");
  const [findingQuery, setFindingQuery] = useState("");
  const [fileQuery, setFileQuery] = useState("");
  const [expQuery, setExpQuery] = useState("");
  const [opQuery, setOpQuery] = useState("");
  const [busyLabel, setBusyLabel] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [saveError, setSaveError] = useState(false);
  const [retryUntil, setRetryUntil] = useState<number | null>(null);
  const [confirmUrl, setConfirmUrl] = useState<string | null>(null);
  const [lens, setLens] = useState<YukonLens>("profiler");
  const [agentCli, setAgentCli] = useState("claude");
  const [draft, setDraft] = useState({ hyp: "", target: "", base: "" });
  const [trialDrafts, setTrialDrafts] = useState<Record<string, string>>({});
  const [openMap, setOpenMap] = useState<Record<string, boolean>>({});
  const [activity, setActivity] = useState<ActivityEntryDto[]>([]);
  const [stagedOps, setStagedOps] = useState<YukonSubmissionOp[]>([]);
  const [opDrafts, setOpDrafts] = useState<Record<string, typeof emptyDraft>>({});
  const [verifiedDryRun, setVerifiedDryRun] = useState<Record<string, boolean>>({});
  const [cliVersion, setCliVersion] = useState("");
  const [policyJson, setPolicyJson] = useState("");
  const [traceVerdict, setTraceVerdict] = useState<YukonTracePolicyVerdict>();
  const [busyOps, setBusyOps] = useState<Record<string, boolean>>({});
  const [pickingFolder, setPickingFolder] = useState(false);
  const [nowMs, setNowMs] = useState(() => Date.now());
  const activeReqId = useRef<string | null>(null);
  const opToken = useRef(0);
  const opsToken = useRef(0);
  const listToken = useRef(0);
  const draftToken = useRef(0);
  const ledgerToken = useRef(0);
  const pendingLedger = useRef(0);
  const ledgerChain = useRef<Promise<void>>(Promise.resolve());
  const deletedLedgerIds = useRef<Set<string>>(new Set());
  const pickingRef = useRef(false);
  const mountedRef = useRef(true);
  const { copy } = useCopyText(onAnnounce);

  const effectiveProfile = state.offlineSessionEnforced ? "localOnly" : state.securityProfile;
  const viaTor = Boolean(state.firewallSnapshot?.tokenTor), torRunning = phase3Status?.torState === "running";
  const blockedReason = state.offlineSessionEnforced ? "Offline Session is on. Yukon reads are paused."
    : effectiveProfile !== "privateCloud" ? "Public Yukon reads require All modes in Settings → Preferences." : null;
  const needsTor = !blockedReason && viaTor && !torRunning, online = !blockedReason && !needsTor;
  const rateLimited = retryUntil !== null && retryUntil > nowMs;
  const activeProjectTerms = state.projectProfiles?.find((p) => p.id === state.activeProjectId)?.privateTerms ?? "";
  const privateTerms = useMemo(
    () => Array.from(new Set(
      `${state.privateWords ?? ""}\n${activeProjectTerms}`.split(/[,\n\r;]+/).map((s) => s.trim()).filter((s) => s.length >= 2),
    )),
    [state.privateWords, activeProjectTerms],
  );

  const cancelInFlight = (msg?: string) => {
    const reqId = activeReqId.current;
    opToken.current += 1; activeReqId.current = null;
    if (msg !== undefined) { setBusyLabel(null); setNotice(msg); }
    if (reqId) void cloakIpc.yukonRead({ op: "cancel", requestId: reqId }).catch(() => {});
  };
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      opsToken.current += 1;
      draftToken.current += 1;
      cancelInFlight();
    };
  }, []);
  useEffect(() => {
    if (activeReqId.current) {
      cancelInFlight(online ? "Read paused because connection settings changed." : "Cancelled in-flight Yukon request because online reads are paused.");
    }
  }, [online, viaTor, torRunning, effectiveProfile, state.offlineSessionEnforced]);
  useEffect(() => {
    if (retryUntil !== null && retryUntil <= nowMs) setRetryUntil(null);
  }, [retryUntil, nowMs]);

  const commitCache = (next: YukonCache) => {
    cacheRef.current = next;
    setCache(next);
    setSaveError(!writeYukonCache(next));
  };
  const updateCache = (fn: (prev: YukonCache) => YukonCache) => commitCache(fn(cacheRef.current));
  const mutateTrackState = (trackId: string, fn: (cur: YukonTrackState) => YukonTrackState) =>
    updateCache((prev) => ({ ...prev, byTrack: { ...prev.byTrack, [trackId]: fn(prev.byTrack[trackId] ?? emptyTrackState()) } }));
  const queueLedgerWrite = (action: "ledger_upsert" | "ledger_delete", payload: Record<string, unknown>) => {
    ledgerToken.current += 1;
    pendingLedger.current += 1;
    ledgerChain.current = ledgerChain.current
      .then(() => cloakIpc.yukonOps(action, payload).then(() => {}, () => {}))
      .finally(() => { pendingLedger.current = Math.max(0, pendingLedger.current - 1); });
  };
  const patchExperiment = (trackId: string, expId: string, fn: (e: YukonExperiment) => YukonExperiment | null) => {
    const cur = cacheRef.current.byTrack[trackId] ?? emptyTrackState();
    const { next, updated, removed } = patchExperimentList(cur.experiments, expId, fn);
    commitCache({ ...cacheRef.current, byTrack: { ...cacheRef.current.byTrack, [trackId]: { ...cur, experiments: next } } });
    if (removed) {
      deletedLedgerIds.current.add(expId);
      queueLedgerWrite("ledger_delete", { entryId: expId });
    } else if (updated) {
      queueLedgerWrite("ledger_upsert", toSharedLedgerEntry(updated, trackId) as unknown as Record<string, unknown>);
    }
  };
  const resetInlineFilters = () => {
    setFindingQuery("");
    setFileQuery("");
    setExpQuery("");
    setOpQuery("");
  };
  const toggleOpen = (key: string) => setOpenMap((p) => ({ ...p, [key]: !p[key] }));

  const selectedTrack = cache.tracks.find((t) => t.id === cache.selectedId) ?? null;
  const selectedTrackIdRef = useRef<string | undefined>(selectedTrack?.id);
  selectedTrackIdRef.current = selectedTrack?.id;
  const trackState: YukonTrackState = selectedTrack ? (cache.byTrack[selectedTrack.id] ?? emptyTrackState()) : emptyTrackState();
  const unitSuffix = selectedTrack && (selectedTrack.pilot === "arm" || selectedTrack.pilot === "x86") ? " ms" : "";
  const observedAttribution = useMemo(() => summarizeDoorAttribution(activity, agentCli), [activity, agentCli]);
  const evalPrefixMatch = selectedTrack?.evalKey.match(/^([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}):/i);
  const evaluationIssue = !selectedTrack || !trackState.history ? null
    : !evalPrefixMatch ? "Current evaluation unknown. Results are unranked. Refresh challenges first."
    : trackState.history.leaderboard.evalKey !== selectedTrack.evalKey ? "Track evaluation changed. Refresh results to update rankings."
    : null;

  useEffect(() => { draftToken.current += 1; }, [privateTerms, selectedTrack?.id, subTab]);
  useEffect(() => {
    setOpDrafts({});
    setVerifiedDryRun({});
    setCliVersion("");
    setPolicyJson("");
    setTraceVerdict(undefined);
  }, [selectedTrack?.id]);

  const switchSubTab = (next: SubTab) => {
    if (next === subTab) return;
    if (activeReqId.current && (subTab === "challenges" || subTab === "submissions")) {
      cancelInFlight("Read stopped when switching sections.");
    }
    setSubTab(next);
  };

  useEffect(() => {
    let cancelled = false;
    void cloakIpc.listRecentActivity().then((rows) => { if (!cancelled && Array.isArray(rows)) setActivity(rows); }, () => {});
    return () => { cancelled = true; };
  }, [agentCli, subTab]);

  const refreshOps = async (trackId?: string): Promise<boolean> => {
    const token = opsToken.current, request = ++listToken.current;
    const current = () => mountedRef.current && token === opsToken.current
      && request === listToken.current && selectedTrackIdRef.current === trackId;
    try {
      const res = await cloakIpc.yukonOps<{ ops: YukonSubmissionOp[] }>("list", trackId ? { trackId } : {});
      if (!current()) return false;
      if (Array.isArray(res?.ops)) setStagedOps(res.ops);
      if (trackId) {
        await ledgerChain.current;
        const lToken = ledgerToken.current;
        if (!current()) return false;
        const ledger = await cloakIpc.yukonOps<{ entries: YukonSharedLedgerEntry[] }>("ledger_list", { trackId }).catch(() => null);
        if (!current() || ledgerToken.current !== lToken || pendingLedger.current > 0) return true;
        if (Array.isArray(ledger?.entries) && ledger.entries.length > 0) {
          mutateTrackState(trackId, (cur) => ({
            ...cur, experiments: mergeSharedLedger(cur.experiments, ledger.entries, deletedLedgerIds.current),
          }));
        }
      }
      return true;
    } catch { return false; }
  };

  useEffect(() => {
    const onPresetReset = () => {
      resetInlineFilters();
      deletedLedgerIds.current.clear();
      ledgerToken.current += 1;
      const loaded = readYukonCache();
      cacheRef.current = loaded;
      setCache(loaded);
      setNowMs(Date.now());
      if (selectedTrackIdRef.current) void refreshOps(selectedTrackIdRef.current);
    };
    window.addEventListener("cloak-break-ui-preset-changed", onPresetReset);
    return () => window.removeEventListener("cloak-break-ui-preset-changed", onPresetReset);
  }, []);

  useEffect(() => {
    const next = nextYukonBoundaryMs({
      nowMs, retryUntil, catalogDate: cache.catalogDate, resultsDate: trackState.resultsDate,
      tracks: cache.tracks, ops: stagedOps,
    });
    if (next === null) return;
    const id = window.setTimeout(() => setNowMs(Date.now()), Math.min(Math.max(next - Date.now() + 50, 50), 2_147_000_000));
    return () => window.clearTimeout(id);
  }, [nowMs, retryUntil, cache.catalogDate, trackState.resultsDate, cache.tracks, stagedOps]);

  useEffect(() => {
    opsToken.current += 1;
    if (selectedTrack) void refreshOps(selectedTrack.id);
    else setStagedOps([]);
  }, [selectedTrack?.id, subTab]);

  const runOpsAction = async (busyKey: string, action: string, payload: Record<string, unknown>, okMsg: string | null = null) => {
    if (busyOps[busyKey]) return false;
    const expectedTrackId = selectedTrackIdRef.current, token = opsToken.current;
    setBusyOps((p) => ({ ...p, [busyKey]: true }));
    try {
      type Reply = { op: YukonSubmissionOp } | { verdict: YukonTracePolicyVerdict } | { ok: boolean; opId: string };
      const reply = await cloakIpc.yukonOps<Reply>(action, payload);
      const current = () => mountedRef.current && opsToken.current === token && selectedTrackIdRef.current === expectedTrackId;
      if (!current()) return false;
      if ("verdict" in reply) setTraceVerdict(reply.verdict);
      else if ("ok" in reply) {
        setVerifiedDryRun((prev) => ({ ...prev, [busyKey]: reply.ok && reply.opId === busyKey }));
      } else {
        setStagedOps((prev) => action === "stage" ? [reply.op, ...prev] :
          prev.map((op) => op.opId === reply.op.opId ? reply.op : op));
        void refreshOps(expectedTrackId);
        if (action === "begin_dispatch") {
          const copied = await copy(buildYukonSubmitCommand(reply.op, false, state.platform), "submit command");
          if (!current()) return false;
          okMsg = copied ? "Dispatch locked. Run the copied command once in your terminal, then record the submission ID."
            : "Dispatch locked, but copying failed. Check history before resolving.";
        }
      }
      setNotice(okMsg);
      return true;
    } catch (e) {
      if (mountedRef.current && opsToken.current === token && selectedTrackIdRef.current === expectedTrackId) setNotice(errText(e));
      return false;
    } finally {
      if (mountedRef.current) {
        setBusyOps((p) => { const next = { ...p }; delete next[busyKey]; return next; });
      }
    }
  };

  const bestLocalMedian = useMemo(() => {
    const meds = trackState.experiments.map((e) => medianMs(e.trialsMs)).filter((v): v is number => v !== null);
    return meds.length === 0 ? null : selectedTrack?.higherIsBetter ? Math.max(...meds) : Math.min(...meds);
  }, [trackState.experiments, selectedTrack?.higherIsBetter]);

  const runRead = async (kind: "catalog" | "history") => {
    if (!online || busyLabel || pickingRef.current || rateLimited) return;
    const targetTrack = kind === "history" ? selectedTrack : null;
    if (kind === "history" && !targetTrack) return;
    const reqId = `yukon-${crypto.randomUUID()}`, token = ++opToken.current;
    activeReqId.current = reqId; setNotice(null);
    setBusyLabel(kind === "catalog" ? "Reading Yukon challenges…" : "Reading public results…");
    try {
      const payload = kind === "catalog" ? { op: "catalog", requestId: reqId } : { op: "history", trackId: targetTrack!.id, evalKey: targetTrack!.evalKey, requestId: reqId };
      const reply = await cloakIpc.yukonRead<YukonReply>(payload);
      if (!mountedRef.current || opToken.current !== token || reply.kind === "cancelled") return;
      if (reply.kind === "rateLimited") {
        const secs = Math.min(Math.max(reply.retryAfterSecs || 60, 1), 3600);
        setRetryUntil(Date.now() + secs * 1000);
        setNotice(reply.message || `Yukon paused requests. Retry in ${secs}s.`);
        return;
      }
      if (reply.kind === "catalog") {
        updateCache((prev) => ({ ...prev, tracks: reply.tracks, catalogDate: reply.fetchedAt, selectedId: prev.selectedId && reply.tracks.some((t) => t.id === prev.selectedId) ? prev.selectedId : reply.tracks[0]?.id }));
      } else if (reply.kind === "history" && targetTrack && reply.trackId === targetTrack.id) {
        mutateTrackState(targetTrack.id, (cur) => {
          let saved = cur.savedReceipt;
          if (saved) {
            const original = saved.receipt;
            const match = reply.submissions.find((s) => s.id === original.id);
            if (match) {
              const fields = ["score", "decision", "promotionStatus", "evaluatedRev", "promotedRev"] as const;
              const upstreamEdited = fields.some((key) => (match[key] ?? null) !== (original[key] ?? null));
              const lastSeenAt = JSON.stringify(match) === JSON.stringify(original) ? reply.fetchedAt : saved.lastSeenAt;
              saved = { ...saved, missingSince: null, upstreamEdited, lastSeenAt };
            } else if (!saved.missingSince) saved = { ...saved, missingSince: reply.fetchedAt };
          }
          return { ...cur, history: { submissions: reply.submissions, leaderboard: reply.leaderboard }, resultsDate: reply.fetchedAt, savedReceipt: saved };
        });
      }
    } catch (e) { if (mountedRef.current && opToken.current === token) setNotice(errText(e)); }
    finally { if (mountedRef.current && opToken.current === token) { activeReqId.current = null; setBusyLabel(null); } }
  };

  const inspectCheckout = async (track: YukonTrack) => {
    if (busyLabel || pickingRef.current) return;
    pickingRef.current = true; setPickingFolder(true);
    let dir: string | null = null;
    try {
      dir = await pickFolderDialog();
    } finally {
      pickingRef.current = false;
      if (mountedRef.current) setPickingFolder(false);
    }
    if (!dir || !mountedRef.current || selectedTrackIdRef.current !== track.id) return;
    if (activeReqId.current) cancelInFlight();
    const token = ++opToken.current;
    setNotice(null); setBusyLabel("Inspecting checkout & running Privacy Shield scan…");
    try {
      const req = track.canInspect ? { rootDir: dir, arm: track.pilot === "arm" } : { rootDir: dir, editablePaths: track.editablePaths ?? [] };
      const res = await cloakIpc.yukonInspectCheckout<YukonCheckoutInspectReply>(req);
      if (!mountedRef.current || opToken.current !== token || selectedTrackIdRef.current !== track.id) return;
      mutateTrackState(track.id, (cur) => ({ ...cur, inspections: [res, ...cur.inspections.slice(0, 1)] }));
      onAnnounce(`Inspected ${res.files.length} files (${formatBytes(res.totalBytes)}).`);
    } catch (e) { if (mountedRef.current && opToken.current === token) setNotice(errText(e)); }
    finally { if (mountedRef.current && opToken.current === token) setBusyLabel(null); }
  };

  const copyScrubbedDraft = async (kind: "Submission note" | "GitHub Discussion draft" | "Track research brief", track: YukonTrack, exp?: YukonExperiment, receipt?: YukonReceipt, toChat = false) => {
    const token = ++draftToken.current;
    const deadEnds = (cache.byTrack[track.id]?.experiments ?? []).filter((e) => e.status === "Dead end");
    const raw = buildDraftText({ kind, track, experiment: exp, receipt, deadEnds, attribution: observedAttribution });
    try {
      const reply = await cloakIpc.yukonPreflightScan<YukonPreflightReply>({ notes: raw, privateTerms });
      if (!mountedRef.current || draftToken.current !== token) return;
      if (!reply.scrubbedNotes) { setNotice("Privacy Shield couldn't scrub this draft. Retry before copying."); return; }
      if (toChat) { onOpenInChat(reply.scrubbedNotes); return; }
      await copy(reply.scrubbedNotes, kind);
      if (!mountedRef.current || draftToken.current !== token) return;
      setNotice(reply.scrubbedCount > 0 ? `Copied scrubbed ${kind.toLowerCase()} (${plural(reply.scrubbedCount, "sensitive item", "sensitive items")} masked).` : `Copied Privacy Shield–checked ${kind.toLowerCase()}.`);
    } catch { if (mountedRef.current && draftToken.current === token) setNotice("Privacy Shield couldn't scrub this draft. Retry before copying."); }
  };

  const matchedTracks = cache.tracks.filter(
    (t) => (!cryptoOnly || t.crypto) && (statusFilter === "All" || trackStateLabel(t, nowMs) === statusFilter) && trackMatches(t, query),
  );
  const eq = expQuery.trim().toLowerCase();
  const filteredExperiments = trackState.experiments.filter((e) => {
    const statusOk = ledgerFilter === "active" ? (e.status === "Planned" || e.status === "Running")
      : ledgerFilter === "deadEnd" ? e.status === "Dead end"
      : ledgerFilter === "wins" ? (e.status === "Frontier win" || e.status === "Promoted") : true;
    if (!statusOk) return false;
    return !eq || e.hypothesis.toLowerCase().includes(eq) || e.targetFile.toLowerCase().includes(eq) ||
      e.notes.toLowerCase().includes(eq) || Boolean(e.recordedBy?.toLowerCase().includes(eq));
  });
  const actionSteps = useMemo(() => evaluateYukonActionGraph({
    online, needsTor, blockedReason, hasCatalog: cache.tracks.length > 0, selectedTrack, evaluationIssue,
    currentInspection: trackState.inspections[0], stagedOps,
    gatewayOpen: state.door?.state === "open" && !state.doorPaused,
    spendCapSet: Boolean(state.spendPolicy?.enabled && (state.spendPolicy?.dailyLimitMicroUsd ?? 0) > 0),
    spendCorrupt: Boolean(state.spendSnapshot?.corruptLedgerReason),
    privateMaskOn: state.firewallSnapshot?.blockSecrets !== false,
    hasLocalModel: Boolean(state.localServerUrl || state.defaultRoute === "local"), nowMs,
  }), [
    online, needsTor, blockedReason, cache.tracks.length, selectedTrack, evaluationIssue, trackState.inspections, stagedOps,
    state.door?.state, state.doorPaused, state.spendPolicy, state.spendSnapshot?.corruptLedgerReason,
    state.firewallSnapshot?.blockSecrets, state.localServerUrl, state.defaultRoute, nowMs,
  ]);
  const activeOps = stagedOps.filter((o) => o.trackId === selectedTrack?.id && o.phase !== "withdrawn");
  const oq = opQuery.trim().toLowerCase();
  const shownOps = activeOps.filter((o) =>
    !oq || o.scopeLabel.toLowerCase().includes(oq) || yukonOpPhaseLabel(o.phase).toLowerCase().includes(oq) ||
      o.candidateSha256.toLowerCase().includes(oq) || Boolean(o.model?.toLowerCase().includes(oq)) ||
      Boolean(o.harness?.toLowerCase().includes(oq)) || o.proposedBy.toLowerCase().includes(oq));
  const matchedSubs = trackState.history?.submissions.filter((r) => receiptMatches(r, resultQuery)) ?? [];
  const handleActionTarget = (target: YukonActionTarget) => ({
    openGeneral: onOpenGeneral, startTor: onStartTor, refreshCatalog: () => void runRead("catalog"),
    refreshResults: () => void runRead("history"), openChallenges: () => switchSubTab("challenges"),
    openRuns: () => switchSubTab("runs"), openSubmissions: () => switchSubTab("submissions"),
    openApps: onOpenApps ?? onOpenGeneral, openModels: onOpenModels ?? onOpenGeneral,
    openCloud: onOpenCloud ?? onOpenGeneral, openFunds: onOpenFunds ?? onOpenGeneral,
    openYukonSetup: () => setConfirmUrl("https://www.yukon.org/"),
  })[target]();
  const attentionSteps = actionSteps.filter((s) => s.state === "blocked" || s.state === "needsAction").length;

  const extBtn = (label: string, url: string) => <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1 text-[12px]" disabled={!online} onClick={() => setConfirmUrl(url)}>{label}<ArrowUpRight aria-hidden="true" size={12} /></button>;
  const selectReceipt = (id: string) => { setResultQuery(id); switchSubTab("submissions"); };
  const renderChart = (track: YukonTrack) => {
    if (evaluationIssue) return null;
    const board = trackState.history?.leaderboard;
    return !board ? null : board.paretoPoints.length > 0 ? <ParetoSvgChart key={track.id} points={board.paretoPoints} objectives={track.objectives ?? []} onSelectReceipt={selectReceipt} /> : board.frontier.length > 0 ? <FrontierSvgChart key={track.id} points={board.frontier} unit={unitSuffix} localEstimateMs={bestLocalMedian} onSelectReceipt={selectReceipt} /> : null;
  };
  const chooseTrackBtn = <button type="button" className="cloak-btn-primary text-[12px]" onClick={() => switchSubTab("challenges")}>Choose track in Challenges</button>;

  return (
    <div className="space-y-4">
      <SectionCard title="Yukon Research" icon={<IntegrationLogo id="yukon" className="h-4 w-4 shrink-0" />} subtitle="Browse public benchmarks, check files for secrets before sharing, and track local experiments. Read-only."
        badge={online ? <StatusPill tone="blue">{viaTor ? "Tor" : "Direct"}</StatusPill> : undefined}
        actions={<ChoicePills ariaLabel="Yukon sections" value={subTab} onChange={switchSubTab} options={SUB_TABS} className="flex flex-wrap gap-1 rounded-[8px] border border-hairline bg-subtle p-1" />}>
        {blockedReason && <AlertBanner tone="warn" actions={<button type="button" className="cloak-btn-secondary text-[12px]" onClick={onOpenGeneral}>Open Settings</button>}>{blockedReason}</AlertBanner>}
        {needsTor && <AlertBanner tone="warn" actions={<button type="button" className="cloak-btn-primary text-[12px]" onClick={onStartTor}>Start Tor</button>}>Start Tor to read public Yukon data.</AlertBanner>}
        {busyLabel && <AlertBanner tone="info" actions={<button type="button" className="cloak-btn-secondary text-[12px]" onClick={() => cancelInFlight("Cancelled. Previous results are unchanged.")}>Cancel</button>}>{busyLabel}</AlertBanner>}
        {notice && !busyLabel && <AlertBanner tone="neutral" actions={<button type="button" className="cloak-btn-secondary text-[12px]" onClick={() => setNotice(null)}><X size={12} /></button>}>{notice}</AlertBanner>}
        {saveError && <AlertBanner tone="warn" actions={<button type="button" className="cloak-btn-secondary text-[12px]" onClick={() => setSaveError(!writeYukonCache(cache))}>Retry saving</button>}>Offline storage couldn't save recent Yukon changes.</AlertBanner>}
        {subTab !== "settings" && (
          <Disclosure
            title={attentionSteps === 0 ? "Readiness · Ready for browsing & local pre-flight"
              : `Readiness · ${plural(attentionSteps, "item needs", "items need")} action`}
            open={openMap.readiness ?? attentionSteps > 0}
            onToggle={() => setOpenMap((p) => ({ ...p, readiness: !(p.readiness ?? attentionSteps > 0) }))}
          >
            <div className="space-y-2 pt-1">
              {actionSteps.map((s) => {
                const tc = s.state === "ready" ? "text-ok" : s.state === "unavailable" ? "text-sec" : "text-warn";
                const lbl = { ready: "Ready", blocked: "Blocked", needsAction: "Next step", unavailable: "Manual only" }[s.state];
                return (
                  <div key={s.id} className="flex flex-wrap items-start justify-between gap-2 text-[12px]">
                    <div className="min-w-0 flex-1 space-y-0.5">
                      <div className="flex flex-wrap items-center gap-2">
                        <span dir="auto" className="font-medium">{s.title}</span>
                        <span className={`text-[11px] font-medium ${tc}`}>{lbl}</span>
                      </div>
                      <p dir="auto" className="text-[11.5px] text-sec break-words">{s.detail}</p>
                    </div>
                    {s.ctaLabel && s.ctaTarget && (
                      <button type="button" className="cloak-btn-secondary shrink-0 text-[11.5px]"
                        onClick={() => handleActionTarget(s.ctaTarget!)}>{s.ctaLabel}</button>
                    )}
                  </div>
                );
              })}
            </div>
          </Disclosure>
        )}
      </SectionCard>

      {subTab === "challenges" && (
        <SectionCard title="Challenges" subtitle={cache.catalogDate ? `Saved ${formatDateTime(cache.catalogDate)}` : "Refresh challenges when online to load public tracks."}
          actions={<div className="flex flex-wrap items-center gap-2"><RefreshButton className="cloak-btn-primary text-[12px]" label="Refresh challenges" disabled={!online || Boolean(busyLabel) || rateLimited} onClick={() => void runRead("catalog")} />{extBtn("Yukon Points", "https://www.yukon.org/leaderboard")}</div>}>
          <div className="flex flex-wrap items-center gap-2">
            <input value={query} maxLength={512} onChange={(e) => setQuery(e.target.value)} aria-label="Find a Yukon track"
              placeholder="Name, ID, or https://www.yukon.org/..." className="cloak-input flex-1 min-w-[200px]" />
            <label className="inline-flex items-center gap-1.5 text-[12px]"><input type="checkbox" checked={cryptoOnly} onChange={(e) => setCryptoOnly(e.target.checked)} />Cryptography</label>
            <select value={statusFilter} onChange={(e) => setStatusFilter(e.target.value as "All" | "Open" | "Closed")} aria-label="Track status filter" className="cloak-input w-auto">
              <option value="All">All</option><option value="Open">Open</option><option value="Closed">Closed</option>
            </select>
          </div>
          {cache.tracks.length > 0 && matchedTracks.length !== cache.tracks.length && (
            <div className="flex flex-wrap items-center justify-between gap-2 text-[11.5px] text-sec tabular-nums">
              <span>{matchedTracks.length.toLocaleString()} of {cache.tracks.length.toLocaleString()} tracks</span>
              <button
                type="button"
                className="cloak-btn-secondary px-2 py-0.5 text-[11px]"
                onClick={() => {
                  setQuery("");
                  setCryptoOnly(false);
                  setStatusFilter("All");
                }}
              >Clear filters</button>
            </div>
          )}
          {matchedTracks.length === 0 ? (
            <p className="text-[12.5px] text-sec">{cache.tracks.length === 0 ? "No saved catalog yet. Click Refresh challenges when online." : "No matching tracks. Try clearing filters."}</p>
          ) : (
            <div className="space-y-2 max-h-[540px] overflow-auto pr-0.5">
              {matchedTracks.map((t) => {
                const isSel = selectedTrack?.id === t.id;
                return (
                  <SubtlePanel key={t.id} className={isSel ? "ring-1 ring-cta/50 space-y-2.5" : "space-y-1"}>
                    <button type="button" className="w-full text-start cursor-pointer" onClick={() => {
                      if (pickingRef.current) return;
                      if (selectedTrack?.id !== t.id) {
                        if (activeReqId.current || busyLabel) cancelInFlight("Previous operation stopped when changing tracks.");
                        opsToken.current += 1;
                        setStagedOps([]);
                        resetInlineFilters();
                      }
                      setResultQuery("");
                      updateCache((prev) => ({ ...prev, selectedId: t.id }));
                    }}>
                      <div className="flex flex-wrap items-center justify-between gap-2">
                        <span dir="auto" className="min-w-0 font-semibold text-[13px] break-words">{t.title}</span>
                        <span className="text-[11.5px] text-sec">
                          {trackStateLabel(t, nowMs)} · {t.linuxRequired ? "Linux required" : "Check requirements"} · {t.measure}
                        </span>
                      </div>
                    </button>
                    {isSel && (
                      <div className="space-y-2 pt-1 border-t border-hairline">
                        <p dir="auto" className="text-[12px] break-words">{t.requirements}</p>
                        {t.summaryLines.map((line, i) => (
                          <p key={i} className="text-[12px] text-sec tabular-nums break-words">{line}</p>
                        ))}
                        {renderChart(t)}
                        <div className="flex flex-wrap gap-2">
                          <button type="button" className="cloak-btn-primary text-[12px]" onClick={() => switchSubTab("submissions")}>Leaderboard & results</button>
                          <button type="button" className="cloak-btn-secondary text-[12px]" onClick={() => switchSubTab("runs")}>Open research lab</button>
                          {t.page && extBtn("Challenge page", `https://www.yukon.org/${t.page}`)}
                          {t.sourceUrl && extBtn("Source repo", t.sourceUrl)}
                        </div>
                        <Disclosure title="Source and rules" open={Boolean(openMap[`rules:${t.id}`])} onToggle={() => toggleOpen(`rules:${t.id}`)}>
                          {t.ruleLines.map((rl, i) => <p key={i} className={`text-[12px] ${rl.mono ? "font-mono-cloak" : ""}`}>{rl.text}</p>)}
                        </Disclosure>
                      </div>
                    )}
                  </SubtlePanel>
                );
              })}
            </div>
          )}
        </SectionCard>
      )}

      {subTab === "runs" && (
        <>
          <AlertBanner tone="warn">Managed runs are unavailable. Cloak never invokes the Yukon CLI, never auto-executes coding agents, and never spends funds automatically.</AlertBanner>
          {!selectedTrack ? <SectionCard title="Select a track">{chooseTrackBtn}</SectionCard> : (
            <>
              <SectionCard
                title={`Local checkout & Privacy Shield pre-flight · ${selectedTrack.title}`}
                subtitle={selectedTrack.canInspect ? "Pinned labinius.fast manifest check + offline Privacy Shield secret scan." : (selectedTrack.editablePaths?.length ? `Unpinned pre-flight on editablePaths (${selectedTrack.editablePaths.join(", ")}). Source revision unverified.` : "No editablePaths declared by this track.")}
                actions={<div className="flex flex-wrap gap-2"><button type="button" className="cloak-btn-primary inline-flex items-center gap-1.5 text-[12px]" disabled={Boolean(busyLabel) || pickingFolder || (!selectedTrack.canInspect && !(selectedTrack.editablePaths?.length))} onClick={() => void inspectCheckout(selectedTrack)}><FolderSearch size={13} />Inspect checkout…</button><button type="button" className="cloak-btn-secondary text-[12px]" disabled={!chatAvailable} onClick={() => void copyScrubbedDraft("Track research brief", selectedTrack, undefined, undefined, true)}>Draft in Local Chat</button></div>}
              >
                {trackState.inspections[0] && (() => {
                  const curr = trackState.inspections[0], prev = trackState.inspections[1];
                  const limit = selectedTrack.maxSubmissionBytes ?? null, ratio = limit && limit > 0 ? Math.min(curr.totalBytes / limit, 1) : null, diff = prev ? diffInspections(curr, prev) : null;
                  return (
                    <div className="space-y-2.5">
                      <div className="flex flex-wrap items-center gap-2 text-[12px]">
                        <StatusPill tone={curr.manifestVerified ? "green" : "amber"}>{curr.manifestVerified ? "Pinned manifest verified" : "Unpinned local pre-flight · revision unverified"}</StatusPill>
                        <span className="min-w-0 font-mono-cloak text-sec break-all">
                          {curr.scopeLabel} · {plural(curr.files.length, "file", "files")} · {formatBytes(curr.totalBytes)}
                        </span>
                      </div>
                      {ratio !== null && limit !== null && (
                        <div className="space-y-1">
                          <div className="flex justify-between text-[11.5px] tabular-nums"><span>Upload byte budget</span><span className={curr.totalBytes > limit ? "text-err" : "text-sec"}>{curr.totalBytes.toLocaleString()} / {limit.toLocaleString()} bytes</span></div>
                          <ProgressBar percent={Math.round(ratio * 100)} label="Upload byte budget" height="h-2" tone={curr.totalBytes > limit ? "err" : ratio > 0.8 ? "warn" : "cta"} />
                        </div>
                      )}
                      {diff && <p className="text-[11.5px] text-sec tabular-nums">Delta vs prior · +{diff.added} added · ~{diff.changed} changed · -{diff.removed} removed · {diff.byteDelta >= 0 ? "+" : ""}{diff.byteDelta.toLocaleString()} bytes</p>}
                      {curr.preflightFindings.length === 0 ? (
                        <div className="space-y-1.5">
                          <div className="flex flex-wrap items-center justify-between gap-2">
                            <p className="inline-flex items-center gap-1.5 text-[12px] text-ok">
                              <ShieldCheck size={14} />Privacy Shield pre-flight: 0 secrets detected in editable text files.
                            </p>
                            {limit !== null && curr.totalBytes > limit ? (
                              <span className="text-[11.5px] text-err">
                                Exceeds upload budget by {(curr.totalBytes - limit).toLocaleString()} B
                              </span>
                            ) : (
                              <button type="button" className="cloak-btn-secondary text-[11.5px]"
                                disabled={Boolean(busyLabel) || pickingFolder || Boolean(busyOps.stage)}
                                onClick={() => void runOpsAction("stage", "stage", {
                                  trackId: selectedTrack.id, trackName: selectedTrack.name, trackTitle: selectedTrack.title,
                                  evaluationId: evalPrefixMatch?.[1]?.toLowerCase(), closesAt: selectedTrack.closesAt ?? undefined,
                                  maxSubmissionBytes: selectedTrack.maxSubmissionBytes ?? undefined, inspection: curr,
                                }, "Candidate frozen. Review and approve in Submissions.")}>Freeze candidate for review</button>
                            )}
                          </div>
                          {trackStateLabel(selectedTrack, nowMs) === "Closed" && (
                            <p className="text-[11.5px] text-sec">Track deadline passed. Local archive only; approval is blocked.</p>
                          )}
                        </div>
                      ) : (() => {
                        const fq = findingQuery.trim().toLowerCase(), n = curr.preflightFindings.length;
                        const shown = curr.preflightFindings.filter(
                          (f) => !fq || f.path.toLowerCase().includes(fq) || f.kind.toLowerCase().includes(fq),
                        );
                        return (
                          <YukonFilteredDisclosure title={`Privacy Shield flagged ${plural(n, "potential secret", "potential secrets")}`}
                            open={Boolean(openMap.findings)} onToggle={() => toggleOpen("findings")}
                            badge={<span className="text-[11.5px] font-medium text-warn">Review</span>}
                            placeholder="Filter findings by path or rule" ariaLabel="Filter secret findings"
                            query={findingQuery} onQuery={setFindingQuery} shown={shown.length} total={n}
                            emptyText="No findings match this filter.">
                            {shown.map((f, i) => (
                              <p key={`${f.path}:${f.line}:${f.kind}:${i}`} className="font-mono-cloak text-[11.5px] text-warn break-all">
                                {f.path}:{f.line} · {f.kind}
                              </p>
                            ))}
                          </YukonFilteredDisclosure>
                        );
                      })()}
                      {(() => {
                        const flq = fileQuery.trim().toLowerCase();
                        const shownFiles = curr.files.filter(
                          (f) => !flq || f.id.toLowerCase().includes(flq) || f.digest.toLowerCase().includes(flq),
                        );
                        return (
                          <YukonFilteredDisclosure title="File list and SHA-256" open={Boolean(openMap.files)}
                            onToggle={() => toggleOpen("files")} placeholder="Filter files by path or SHA-256"
                            ariaLabel="Filter inspected files" query={fileQuery} onQuery={setFileQuery}
                            shown={shownFiles.length} total={curr.files.length} emptyText="No files match this filter.">
                            {shownFiles.map((f) => (
                              <div key={f.id} className="text-[11.5px] font-mono-cloak">
                                <div className="break-all">
                                  {f.id} · {f.bytes.toLocaleString()} B{f.binary ? " · Binary" : ""}{f.executable ? " · Exec" : ""}
                                </div>
                                <div className="text-sec truncate">{f.digest}</div>
                              </div>
                            ))}
                          </YukonFilteredDisclosure>
                        );
                      })()}
                    </div>
                  );
                })()}
              </SectionCard>

              <SectionCard title="Research ledger & local trials" badge={<StatusPill tone="amber">Local Dev Estimate · Unverified</StatusPill>}
                actions={<div className="flex flex-wrap gap-1.5"><select value={ledgerFilter} onChange={(e) => setLedgerFilter(e.target.value as LedgerFilter)} aria-label="Filter experiments" className="cloak-input w-auto text-[12px]"><option value="all">All</option><option value="active">Active</option><option value="deadEnd">Dead ends</option><option value="wins">Wins</option></select><button type="button" className="cloak-btn-secondary text-[12px]" onClick={() => void copyScrubbedDraft("Track research brief", selectedTrack)}>Copy Track Brief</button></div>}>
                <div className="grid gap-2 sm:grid-cols-[150px_1fr_140px_90px_auto]">
                  <select value={lens} onChange={(e) => setLens(e.target.value as YukonLens)} aria-label="Research lens" className="cloak-input text-[12px]">{YUKON_LENSES.map((l) => <option key={l.id} value={l.id}>{l.label}</option>)}</select>
                  <input value={draft.hyp} maxLength={240} onChange={(e) => setDraft((p) => ({ ...p, hyp: e.target.value }))}
                    placeholder="One falsifiable mechanism or optimization" aria-label="Hypothesis" className="cloak-input text-[12px]" />
                  <input value={draft.target} maxLength={160} onChange={(e) => setDraft((p) => ({ ...p, target: e.target.value }))}
                    placeholder={selectedTrack.editablePaths?.[0] ?? "solution/"} aria-label="Target path"
                    className="cloak-input text-[12px]" />
                  <input value={draft.base} maxLength={32} onChange={(e) => setDraft((p) => ({ ...p, base: e.target.value }))}
                    placeholder="Base ms" aria-label="Baseline ms" className="cloak-input text-[12px]" />
                  <button type="button" className="cloak-btn-primary text-[12px]" disabled={!draft.hyp.trim()} onClick={() => {
                    const base = Number(draft.base);
                    const exp: YukonExperiment = {
                      id: crypto.randomUUID(), createdAt: new Date().toISOString(), lens,
                      hypothesis: draft.hyp.trim().slice(0, 240), targetFile: draft.target.trim().slice(0, 160),
                      baselineMs: Number.isFinite(base) && base > 0 ? base : null, trialsMs: [], status: "Planned", notes: "",
                    };
                    mutateTrackState(selectedTrack.id, (cur) => ({ ...cur, experiments: [exp, ...cur.experiments].slice(0, 100) }));
                    queueLedgerWrite("ledger_upsert", toSharedLedgerEntry(exp, selectedTrack.id) as unknown as Record<string, unknown>);
                    setDraft({ hyp: "", target: "", base: "" });
                  }}>Add</button>
                </div>
                <YukonInlineFilter placeholder="Filter experiments by hypothesis, path, or note" ariaLabel="Filter research experiments"
                  value={expQuery} onChange={setExpQuery} shown={filteredExperiments.length} total={trackState.experiments.length} />
                {filteredExperiments.length === 0 ? (
                  <p className="text-[12px] text-sec">
                    {trackState.experiments.length === 0
                      ? "Log hypotheses, local 5-trial timings, and dead ends here so parallel runs avoid repeating failed ideas."
                      : "No experiments match this filter."}
                  </p>
                ) : (
                  <div className="space-y-2 max-h-[460px] overflow-auto pr-0.5">
                    {filteredExperiments.map((exp) => {
                      const med = medianMs(exp.trialsMs), validCount = validTrials(exp.trialsMs).length;
                      const tDraft = trialDrafts[exp.id] ?? "", parsedTrial = Number(tDraft);
                      const lensLbl = YUKON_LENSES.find((l) => l.id === exp.lens)?.label ?? exp.lens;
                      return (
                        <SubtlePanel key={exp.id} className="space-y-2">
                          <div className="flex flex-wrap items-center justify-between gap-2">
                            <span className="text-[11.5px] font-medium text-sec">
                              {lensLbl}{exp.recordedBy ? ` · Recorded by ${exp.recordedBy}` : ""}
                            </span>
                            <div className="flex items-center gap-1.5">
                              <select value={exp.status} aria-label="Experiment status" className="cloak-input w-auto text-[11.5px]" onChange={(e) => patchExperiment(selectedTrack.id, exp.id, (x) => ({ ...x, status: e.target.value as YukonExperimentStatus }))}>{YUKON_STATUSES.map((st) => <option key={st} value={st}>{st}</option>)}</select>
                              <button type="button" className="cloak-btn-secondary p-1 text-err" aria-label="Delete experiment" onClick={() => patchExperiment(selectedTrack.id, exp.id, () => null)}><Trash2 size={12} /></button>
                            </div>
                          </div>
                          <p dir="auto" className="text-[13px] break-words">{exp.hypothesis}</p>
                          {exp.targetFile && <p className="font-mono-cloak text-[11.5px] text-sec break-all">{exp.targetFile}</p>}
                          {med !== null && (
                            <p className="text-[12px] text-warn tabular-nums">
                              Local p50 · {med.toFixed(2)}{unitSuffix} ({plural(validCount, "trial", "trials")} · unverified)
                            </p>
                          )}
                          <input value={exp.notes} maxLength={600} aria-label="Experiment notes"
                            onChange={(e) =>
                              patchExperiment(selectedTrack.id, exp.id, (x) => ({ ...x, notes: e.target.value.slice(0, 600) }))
                            }
                            placeholder="Notes / dead-end takeaway (scrubbed before export)" className="cloak-input w-full text-[11.5px]" />
                          <div className="flex flex-wrap items-center gap-2">
                            <input value={tDraft} maxLength={32}
                              onChange={(e) => setTrialDrafts((p) => ({ ...p, [exp.id]: e.target.value }))}
                              placeholder="Trial ms" aria-label="Trial duration" className="cloak-input w-24 text-[12px]" />
                            <button type="button" className="cloak-btn-secondary text-[11.5px]" disabled={!Number.isFinite(parsedTrial) || parsedTrial <= 0} onClick={() => { patchExperiment(selectedTrack.id, exp.id, (x) => ({ ...x, trialsMs: [...x.trialsMs.slice(-19), parsedTrial] })); setTrialDrafts((p) => ({ ...p, [exp.id]: "" })); }}>+ Trial</button>
                            <button type="button" className="cloak-btn-secondary text-[11.5px]" onClick={() => void copyScrubbedDraft("GitHub Discussion draft", selectedTrack, exp)}>Copy Discussion</button>
                            <button type="button" className="cloak-btn-secondary text-[11.5px]" disabled={!chatAvailable} onClick={() => void copyScrubbedDraft("GitHub Discussion draft", selectedTrack, exp, undefined, true)}>Draft in Chat</button>
                          </div>
                        </SubtlePanel>
                      );
                    })}
                  </div>
                )}
              </SectionCard>

              <SectionCard title="Cloak Incognito guarded agent command" subtitle="Copy-only shell setup routing your coding agent through Cloak Incognito. Never auto-executed.">
                <div className="flex flex-wrap items-center gap-2">
                  <select value={agentCli} onChange={(e) => setAgentCli(e.target.value)} aria-label="Preferred coding agent" className="cloak-input w-auto text-[12px]">
                    <option value="claude">Claude Code</option><option value="codex">Codex</option><option value="opencode">OpenCode</option><option value="pi">Pi</option>
                  </select>
                  <CopyButton label="Copy command for review" onAnnounce={onAnnounce} value={buildGuardedAgentCommand({
                    track: selectedTrack, agent: agentCli, lens, doorPort: state.doorPort, platform: state.platform,
                  })} />
                  <CopyButton label="Copy Solver MCP Prompt" value={buildSolverMcpPrompt(selectedTrack)} onAnnounce={onAnnounce} />
                  <CopyButton value={`http://127.0.0.1:${state.doorPort}`} label={`127.0.0.1:${state.doorPort}`} onAnnounce={onAnnounce} announceMsg="Copied local gateway address" className="cloak-btn-secondary font-mono-cloak text-[11.5px]" />
                  <span className="text-[11.5px] text-sec tabular-nums">
                    {observedAttribution.requestCount > 0
                      ? `Observed (${observedAttribution.requestCount} req): ${observedAttribution.models.join(", ") || "Unknown"} · ${observedAttribution.routes.join(", ") || "Incognito"} · $${(observedAttribution.costMicroUsd / 1_000_000).toFixed(4)}`
                      : "Actual solver model: Unknown (no Cloak Incognito traffic observed)"}
                  </span>
                </div>
              </SectionCard>
            </>
          )}
        </>
      )}

      {subTab === "submissions" && (
        <SectionCard title={selectedTrack ? `Frontier & public submissions · ${selectedTrack.title}` : "Public submissions"} subtitle={trackState.resultsDate ? `Saved ${formatDateTime(trackState.resultsDate)}` : "Refresh results to fetch public submissions."}
          actions={selectedTrack && <RefreshButton className="cloak-btn-primary text-[12px]" label="Refresh results" disabled={!online || Boolean(busyLabel) || rateLimited} onClick={() => void runRead("history")} />}>
          {!selectedTrack ? chooseTrackBtn : (
            <div className="space-y-3">
              {activeOps.length > 0 && (
                <div className="space-y-2">
                  <h3 className="text-[12.5px] font-semibold">Staged candidates & frozen review</h3>
                  <fieldset disabled={Object.keys(busyOps).length > 0} className="space-y-1.5 text-[12px]"
                    onChange={() => setTraceVerdict(undefined)}>
                    <legend className="font-medium">Trace policy pre-flight</legend>
                    <p>Turn off trace capture manually. Run the copied command in your terminal and paste the output below.</p>
                    <div className="flex flex-wrap items-center gap-2">
                      <CopyButton label="Copy CLI Policy Check" size="sm" value={YUKON_TRACE_POLICY_CMD} onAnnounce={onAnnounce} />
                      <label>CLI version <input className="cloak-input w-32" value={cliVersion}
                        onChange={(e) => setCliVersion(e.target.value)} /></label>
                      <label className="flex-1 min-w-[160px]">Trace policy JSON
                        <textarea className="cloak-input w-full" rows={1} value={policyJson}
                          onChange={(e) => setPolicyJson(e.target.value)} />
                      </label>
                    </div>
                    <div className="flex flex-wrap items-center gap-2">
                      <button type="button" className="cloak-btn-secondary" disabled={!cliVersion.trim() || !policyJson.trim()}
                        onClick={() => {
                          setTraceVerdict(undefined);
                          void runOpsAction("trace", "verify_trace_policy", { cliVersion, policyJson });
                        }}>Verify trace policy</button>
                      <span role="status" className={traceVerdict?.verifiedOff ? "text-ok" : "text-warn"}>
                        {traceVerdict?.verifiedOff ? "Trace capture verified OFF" : "Trace capture ON / unverified"}
                      </span>
                    </div>
                  </fieldset>
                  <YukonInlineFilter
                    placeholder="Filter candidates by scope, phase, model, or digest" ariaLabel="Filter staged candidates"
                    value={opQuery} onChange={setOpQuery} shown={shownOps.length} total={activeOps.length}
                  />
                  {shownOps.length === 0 ? <p className="text-[12px] text-sec">No candidates match this filter.</p> : (
                    <div className="space-y-2 max-h-[420px] overflow-auto pr-0.5">
                      {shownOps.map((op) => {
                        const { opId } = op;
                        const opDraft = opDrafts[opId] ?? emptyDraft;
                        const reviewed = opDraft.reviewedSha === op.candidateSha256;
                        const resetDryRun = () => setVerifiedDryRun((prev) => ({ ...prev, [opId]: false }));
                        const setDraftField = (field: keyof typeof emptyDraft, value: string) =>
                          setOpDrafts((prev) => ({ ...prev, [op.opId]: { ...(prev[op.opId] ?? emptyDraft), [field]: value } }));
                        const clearDraft = () => {
                          resetDryRun();
                          setOpDrafts((prev) => {
                            const next = { ...prev };
                            delete next[op.opId];
                            return next;
                          });
                        };
                        const trimmedRemoteId = opDraft.remoteId.trim(), opBusy = Boolean(busyOps[op.opId]);
                        const validRemoteUuid = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i.test(trimmedRemoteId);
                        const approvalExpired = isApprovalExpired(op, nowMs);
                        const tone = approvalExpired || op.phase === "needsAttention" ? "amber"
                          : op.phase === "approved" || op.phase === "promoted" ? "green" : "neutral";
                        const withdrawBtn = (
                          <button type="button" className="cloak-btn-secondary text-err text-[11.5px]" disabled={opBusy}
                            onClick={() => void runOpsAction(op.opId, "withdraw", { opId: op.opId }, "Proposal withdrawn.")
                              .then((ok) => { if (ok) clearDraft(); })}>Withdraw</button>
                        );
                        const reconcileBtn = (
                          <button type="button" className="cloak-btn-secondary text-[11.5px]" disabled={opBusy}
                            onClick={() => void runOpsAction(op.opId, "reconcile",
                              { opId: op.opId, receipts: trackState.history?.submissions ?? [] }, "Reconciliation refreshed.")}>
                            Reconcile with history
                          </button>
                        );
                        const opInput = (
                          field: keyof typeof emptyDraft, max: number, placeholder: string, aria: string,
                          cls = "cloak-input w-full text-[11.5px]",
                        ) => (
                          <input value={opDraft[field]} maxLength={max} onChange={(e) => setDraftField(field, e.target.value.slice(0, max))}
                            placeholder={placeholder} aria-label={aria} className={cls} />
                        );
                        const modelPh = observedAttribution.models[0] || "Explicit model ID";
                        const recordOutcome = async (result: { rawSubmitOutput: string } | { ambiguousReason: string }) => {
                          const message = "Refresh results and reconcile with history.";
                          if (await runOpsAction(opId, "record_outcome", { opId, ...result }, message)) clearDraft();
                        };
                        return (
                          <SubtlePanel key={op.opId} className="space-y-2 text-[12px]">
                            <div className="flex flex-wrap items-center justify-between gap-2">
                              <span dir="auto" className="min-w-0 font-semibold break-words">
                                {op.scopeLabel} · {plural(op.files.length, "file", "files")} · {formatBytes(op.totalBytes)}
                              </span>
                              <StatusPill tone={tone}>{approvalExpired ? "Approval expired" : yukonOpPhaseLabel(op.phase)}</StatusPill>
                            </div>
                            <p className="font-mono-cloak text-[11px] text-sec break-all select-all">Digest · {op.candidateSha256}</p>
                            {op.model && op.harness && (
                              <p dir="auto" className="text-[11.5px] text-sec break-words">
                                Attribution · {op.model} via {op.harness} · Proposed by {op.proposedBy}
                              </p>
                            )}
                            {op.statusNote && <p dir="auto" className="text-[11.5px] text-sec break-words">{op.statusNote}</p>}
                            {op.phase === "staged" && (
                              <div className="space-y-1.5">
                                <div className="grid gap-1.5 sm:grid-cols-2">
                                  {opInput("model", 128, modelPh, "Submission model", "cloak-input text-[11.5px]")}
                                  {opInput("harness", 128, agentCli, "Submission harness", "cloak-input text-[11.5px]")}
                                </div>
                                {opInput("note", 600, "Public note (Privacy Shield checked)", "Public submission note")}
                                <div className="flex flex-wrap gap-1.5">
                                  <button type="button" className="cloak-btn-primary text-[11.5px]" disabled={opBusy}
                                    onClick={() => void runOpsAction(op.opId, "propose", {
                                      opId: op.opId, model: opDraft.model.trim() || observedAttribution.models[0] || "",
                                      harness: opDraft.harness.trim() || agentCli, publicNote: opDraft.note,
                                    }, "Proposal ready for review.").then((ok) => { if (ok) clearDraft(); })}>Prepare for review</button>
                                  {withdrawBtn}
                                </div>
                              </div>
                            )}
                            {op.phase === "pendingOwnerApproval" && (
                              <div className="flex flex-wrap gap-1.5">
                                {op.publicNote && <p className="w-full break-words">Public note · {op.publicNote}</p>}
                                {!!op.coauthors?.length && <p>Coauthors · {op.coauthors.join(", ")}</p>}
                                {!!op.disclosures?.length && <p>Disclosures · {op.disclosures.join(" · ")}</p>}
                                {!!op.reusedSubmissionIds?.length && <p>Reused submissions · {op.reusedSubmissionIds.join(", ")}</p>}
                                <label className="flex w-full items-center gap-2">
                                  <input type="checkbox" checked={reviewed} disabled={opBusy}
                                    onChange={(e) => setDraftField("reviewedSha", e.target.checked ? op.candidateSha256 : "")} />
                                  I reviewed the frozen candidate SHA-256, attribution, and public disclosures.
                                </label>
                                <button type="button" className="cloak-btn-primary" disabled={opBusy || !reviewed || !!blockedReason}
                                  onClick={() => {
                                    clearDraft();
                                    void runOpsAction(opId, "approve", {
                                      opId, approvingDeviceId: `cloak-${state.platform}-owner`, ttlSecs: 300,
                                    }, "Plan approved locally. Verify trace capture and the dry run before submitting.");
                                  }}>Approve frozen plan</button>
                                {withdrawBtn}
                              </div>
                            )}
                            {op.phase === "approved" && (
                              <div className="space-y-1">
                                {op.approvalDigest && (
                                  <p className="font-mono-cloak text-[11px] text-sec break-all select-all">
                                    ApprovalBindingV3 · {op.approvalDigest}
                                  </p>
                                )}
                                {!approvalExpired && (
                                  <fieldset disabled={opBusy} className="flex flex-wrap items-center gap-2">
                                    <CopyButton label="Copy dry-run command" size="sm" onAnnounce={onAnnounce}
                                      value={buildYukonSubmitCommand(op, true, state.platform)} />
                                    <label className="flex-1 min-w-[160px]">Dry-run manifest JSON
                                      <textarea className="cloak-input w-full" rows={1} value={opDraft.dryRunJson}
                                        onChange={(e) => {
                                          resetDryRun();
                                          setDraftField("dryRunJson", e.target.value);
                                        }} />
                                    </label>
                                    <button type="button" className="cloak-btn-secondary" disabled={!opDraft.dryRunJson.trim()}
                                      onClick={() => {
                                        resetDryRun();
                                        void runOpsAction(opId, "verify_dry_run", { opId, dryRunJson: opDraft.dryRunJson });
                                      }}>Verify dry-run</button>
                                    <span role="status">{verifiedDryRun[opId] && "Dry-run verified"}</span>
                                    <button type="button" className="cloak-btn-primary"
                                      disabled={!!blockedReason || !traceVerdict?.verifiedOff || !verifiedDryRun[opId] || opBusy}
                                      onClick={() => void runOpsAction(opId, "begin_dispatch", {
                                        opId, liveCandidateSha256: op.candidateSha256, cliVersion, policyJson,
                                        dryRunJson: opDraft.dryRunJson,
                                      }).then((ok) => { if (ok) clearDraft(); })}>Lock single-dispatch &amp; copy submit</button>
                                  </fieldset>
                                )}
                                <div className="flex flex-wrap gap-1.5">
                                  {approvalExpired && op.model && op.harness && (
                                    <button type="button" className="cloak-btn-secondary text-[11.5px]" disabled={opBusy}
                                      onClick={() => void runOpsAction(opId, "propose", {
                                        opId, model: op.model, harness: op.harness, publicNote: op.publicNote,
                                        coauthors: op.coauthors, disclosures: op.disclosures, reusedSubmissionIds: op.reusedSubmissionIds,
                                      }, "Reopened for owner review.").then((ok) => { if (ok) clearDraft(); })}>
                                      Re-open for review
                                    </button>
                                  )}
                                  {withdrawBtn}
                                </div>
                              </div>
                            )}
                            {op.phase === "needsAttention" && (
                              <div className="space-y-1.5">
                                {opInput(
                                  "remoteId", 64, "Remote submission UUID (if found on Yukon)", "Remote submission UUID",
                                  "cloak-input w-full font-mono-cloak text-[11.5px]",
                                )}
                                {opInput("resolutionNote", 240, "Manual resolution note (optional)", "Manual resolution note")}
                                <div className="flex flex-wrap gap-1.5">
                                  {reconcileBtn}
                                  <button type="button" className="cloak-btn-primary text-[11.5px]" disabled={opBusy || !validRemoteUuid}
                                    onClick={() => void runOpsAction(op.opId, "resolve",
                                      { opId: op.opId, remoteSubmissionId: trimmedRemoteId, resolutionNote: opDraft.resolutionNote },
                                      "Linked remote ID; refresh history.").then((ok) => { if (ok) clearDraft(); })}>Link remote ID</button>
                                  <button type="button" className="cloak-btn-secondary text-err text-[11.5px]" disabled={opBusy}
                                    onClick={() => void runOpsAction(op.opId, "resolve",
                                      { opId: op.opId, resolutionNote: opDraft.resolutionNote },
                                      "Resolved as not submitted.").then((ok) => { if (ok) clearDraft(); })}>Mark not submitted</button>
                                </div>
                              </div>
                            )}
                            {op.phase === "dispatched" && (
                              <fieldset disabled={opBusy} className="flex flex-wrap gap-2">
                                <label className="w-full">Paste yukon submit stdout or submission UUID
                                  <textarea className="cloak-input w-full" rows={2} value={opDraft.rawSubmitOutput}
                                    onChange={(e) => setDraftField("rawSubmitOutput", e.target.value)} />
                                </label>
                                <button type="button" className="cloak-btn-primary" disabled={!opDraft.rawSubmitOutput.trim()}
                                  onClick={() => void recordOutcome({ rawSubmitOutput: opDraft.rawSubmitOutput })}>
                                  Record submission ID
                                </button>
                                <button type="button" className="cloak-btn-secondary" onClick={() => void recordOutcome({
                                  ambiguousReason: "Owner marked dispatch interrupted; checking public history without retrying.",
                                })}>Mark interrupted (check history)</button>
                                {reconcileBtn}
                              </fieldset>
                            )}
                            {op.phase === "checkingSubmission" && reconcileBtn}
                          </SubtlePanel>
                        );
                      })}
                    </div>
                  )}
                </div>
              )}
              {trackState.savedReceipt && (
                <SubtlePanel className="space-y-1">
                  <div className="flex items-center justify-between"><span className="text-[12px] font-semibold">Saved receipt</span><span className="text-[11px] text-sec tabular-nums">Last seen · {formatDateTime(trackState.savedReceipt.lastSeenAt)}</span></div>
                  <p className="font-mono-cloak text-[11.5px]">{trackState.savedReceipt.receipt.id}</p>
                  <p className="text-[12px]">{trackState.savedReceipt.receipt.solver} · {trackState.savedReceipt.receipt.decision} · Official {trackState.savedReceipt.receipt.score ?? "Unavailable"}</p>
                  {trackState.savedReceipt.upstreamEdited && <StatusPill tone="amber">Upstream edited since saved</StatusPill>}
                  {trackState.savedReceipt.missingSince && <p className="text-[11.5px] text-sec">Missing from results dated {formatDateTime(trackState.savedReceipt.missingSince)}. Showing last saved copy.</p>}
                </SubtlePanel>
              )}
              {renderChart(selectedTrack)}
              {trackState.history ? (
                <>
                  {(evaluationIssue || trackState.history.leaderboard.unrankedReason) ? <p className="text-[12px] text-sec">{evaluationIssue ?? trackState.history.leaderboard.unrankedReason}</p> : (
                    <div className="grid gap-2 sm:grid-cols-2">
                      {trackState.history.leaderboard.leaderIds.slice(0, 10).map((lid, idx) => {
                        const row = trackState.history!.submissions.find((s) => s.id === lid);
                        return row ? <SubtlePanel key={lid} className="text-[12px]"><div className="font-semibold">#{idx + 1} · {row.solver}</div><div className="text-sec tabular-nums">{row.score ?? "Unscored"}{unitSuffix} · {row.promotionStatus ?? "Unreported"}</div></SubtlePanel> : null;
                      })}
                    </div>
                  )}
                  <YukonInlineFilter
                    placeholder="Filter by solver or receipt ID" ariaLabel="Search submissions"
                    value={resultQuery} onChange={setResultQuery}
                    shown={matchedSubs.length} total={trackState.history.submissions.length} alwaysVisible
                  />
                  <div className="space-y-2 max-h-[380px] overflow-auto pr-0.5">
                    {matchedSubs.map((row) => (
                      <SubtlePanel key={row.id} className="space-y-1.5 text-[12px]">
                        <div className="flex flex-wrap items-center justify-between gap-2">
                          <span dir="auto" className="min-w-0 font-semibold break-words">{row.solver} · {row.decision}</span>
                          <span className="tabular-nums text-sec">
                            {row.score ?? "Unavailable"}{unitSuffix} · {row.promotionStatus ?? "Unreported"}
                          </span>
                        </div>
                        <p className="text-[11px] font-mono-cloak text-sec">Submitted {row.submittedRev ? row.submittedRev.slice(0, 8) : "—"} → Evaluated {row.evaluatedRev ? row.evaluatedRev.slice(0, 8) : "—"} → {row.decision}{row.promotedRev ? ` (${row.promotedRev.slice(0, 8)})` : ""}</p>
                        {row.claimedScoreText && <p className="text-[11.5px] text-sec tabular-nums">Claimed {row.claimedScoreText} vs Official {row.score ?? "Unavailable"}</p>}
                        <div className="flex flex-wrap gap-2">
                          <button type="button" className="cloak-btn-secondary text-[11.5px]" onClick={() => void copyScrubbedDraft("Submission note", selectedTrack, undefined, row)}>Copy scrubbed note</button>
                          <button type="button" className="cloak-btn-secondary text-[11.5px]" onClick={() => mutateTrackState(selectedTrack.id, (cur) => ({ ...cur, savedReceipt: { receipt: row, savedAt: new Date().toISOString(), lastSeenAt: cur.resultsDate ?? new Date().toISOString(), missingSince: null } }))}>{trackState.savedReceipt ? "Replace saved receipt" : "Save receipt"}</button>
                        </div>
                      </SubtlePanel>
                    ))}
                  </div>
                </>
              ) : <p className="text-[12px] text-sec">No saved results yet. Click Refresh results when online.</p>}
            </div>
          )}
        </SectionCard>
      )}

      {subTab === "settings" && (
        <SectionCard title="Yukon privacy & storage">
          <div className="space-y-3 text-[12.5px]">
            <p className="text-sec">
              Cloak never runs the Yukon CLI. Even status checks can upload transcripts.
              In Submissions, Cloak checks the trace policy you paste. It cannot change your CLI settings.
            </p>
            <Disclosure title="Agent tools (MCP)" subtitle="Available to connected coding agents under your Permission Center grants" open={Boolean(openMap.mcp)} onToggle={() => toggleOpen("mcp")}>
              <p className="text-[12px] text-sec">Connected coding agents can call <code className="font-mono-cloak">cloak_yukon_describe</code>, <code className="font-mono-cloak">cloak_yukon_preflight_scan</code>, <code className="font-mono-cloak">cloak_yukon_inspect_checkout</code>, <code className="font-mono-cloak">cloak_yukon_ledger</code>, <code className="font-mono-cloak">cloak_yukon_stage_candidate</code>, and <code className="font-mono-cloak">cloak_yukon_propose_submission</code> (never direct publish).</p>
            </Disclosure>
            <div className="flex flex-wrap gap-2 pt-1">{extBtn("Yukon website", "https://www.yukon.org/")}{extBtn("Regents Yukon guide", "https://regents.sh/keyfleet/skills/yukon/SKILL.md")}</div>
            <div className="pt-2 border-t border-hairline flex flex-wrap items-center gap-2">
              <InlineConfirmButton
                label="Clear saved Yukon data…"
                confirmLabel="Confirm clear"
                className="cloak-btn-secondary text-err text-[12px]"
                onConfirm={() => {
                  cancelInFlight("Saved Yukon data cleared. Active submission recovery records, if any, are preserved.");
                  opsToken.current += 1;
                  draftToken.current += 1;
                  ledgerToken.current += 1;
                  deletedLedgerIds.current.clear();
                  resetInlineFilters();
                  localStorage.removeItem(YUKON_CACHE_KEY);
                  const cleared = emptyCache();
                  cacheRef.current = cleared;
                  setCache(cleared);
                  setSaveError(false);
                  setStagedOps([]);
                  setOpDrafts({});
                  setTrialDrafts({});
                  setDraft({ hyp: "", target: "", base: "" });
                  void cloakIpc.yukonOps("clear_local", {}).catch(() => {});
                }}
              />
            </div>
          </div>
        </SectionCard>
      )}

      <ExternalBrowserConfirmModal url={confirmUrl} onClose={() => setConfirmUrl(null)} onAnnounce={onAnnounce}
        onConfirm={() => { if (confirmUrl) void cloakIpc.openYukonUrl(confirmUrl).catch((e) => setNotice(errText(e))); }} />
    </div>
  );
}
