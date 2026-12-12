import { useEffect, useEffectEvent, useRef, useState, type FormEvent, type ReactNode } from "react";
import { getVersion } from "@tauri-apps/api/app";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  ArrowDownCircle, Briefcase, Cable, Check, ChevronDown, ChevronRight, CircleArrowUp, Compass, Copy, CreditCard, Laptop,
  LoaderCircle, Lock, MemoryStick, MessageSquare, Play, Power, Settings, ShieldAlert, TriangleAlert,
} from "lucide-react";
import {
  DOOR_ROUTE_META, firstStop, formatMicroUsd, liveActiveGrants, modelFixTitle, type ActivityEntryDto,
  type AppStateSnapshot, type ConnectedAppDto, type GgufCatalogSnapshotDto, type GgufModelStatusDto,
  type ManagedLlamaStatusDto, type ModelDownloadProgressEvent, type PermissionGrant, type Phase3RuntimeStatusDto,
  type PinnedAppDto, type StopPart,
} from "../types/cloak";
import { cloakIpc, isTauriRuntime, plural, type TrayScreen } from "../lib/ipc";
import { downloadWord, errText, formatBytesProgress } from "../lib/format";
import { useAsyncAction, useTauriEvent, useWindowReady } from "../lib/hooks";
import { CloakTileLogo } from "../components/BrandMark";
import { StatusPill, Switch } from "../components/Controls";
import { ProgressBar, ShowMoreFooter } from "../components/primitives";

const CARD = "rounded-[10px] border border-hairline bg-subtle";
const GLANCE_TONE = { red: "cloak-tone-err", amber: "cloak-tone-warn", green: "cloak-tone-ok", neutral: "bg-subtle border-hairline" } as const;

const spendLine = (s: AppStateSnapshot) => {
  const { spentTodayMicroUsd: spent, reservedMicroUsd: pending } = s.spendSnapshot, { enabled, dailyLimitMicroUsd: lim } = s.spendPolicy;
  return spent <= 0 && pending <= 0 ? null : `Today: ${formatMicroUsd(spent)}${enabled && lim > 0 ? ` of ${formatMicroUsd(lim)}` : ""}${pending > 0 ? ` · ${formatMicroUsd(pending)} pending` : ""}`;
};
const StopBanner = ({ title, remedy, action }: { title: string; remedy: string; action?: ReactNode }) => (
  <section className="space-y-2 rounded-[10px] border px-3 py-2.5 cloak-tone-warn">
    <div className="flex items-start gap-2"><TriangleAlert aria-hidden="true" className="mt-0.5 h-3.5 w-3.5 shrink-0 text-warn" /><p className="min-h-12 min-w-0 flex-1 text-[12px] leading-4 line-clamp-3 text-sec" title={`${title} ${remedy}`}><span className="font-medium text-ink">{title}</span> {remedy}</p></div>
    {action && <div className="flex justify-end">{action}</div>}
  </section>
);

const syncActiveDownloads = (prev: Record<string, ModelDownloadProgressEvent>, catalog: GgufCatalogSnapshotDto): Record<string, ModelDownloadProgressEvent> => {
  const activeIds = new Set(catalog.activeDownloads ?? []), next: Record<string, ModelDownloadProgressEvent> = {};
  for (const [id, ev] of Object.entries(prev)) {
    if ((ev.phase === "downloading" || ev.phase === "verifying") && (catalog.activeDownloads === undefined || activeIds.has(id))) next[id] = ev;
  }
  for (const id of activeIds) {
    if (next[id]) continue;
    const model = catalog.models.find((m) => m.id === id);
    const adapter = !model ? catalog.models.find((m) => m.unfiltered?.id === id)?.unfiltered : undefined;
    const downloadedBytes = model?.downloadedBytes ?? adapter?.downloadedBytes ?? 0;
    const totalBytes = Math.max(1, model?.totalBytes ?? adapter?.totalBytes ?? 1);
    next[id] = { modelId: id, fileName: model?.filename ?? "", downloadedBytes, totalBytes, percent: Math.min(100, (downloadedBytes / totalBytes) * 100), phase: "downloading", message: "" };
  }
  return next;
};

const ActionRow = ({ icon: Icon, title, pill, dot, iconTone, onClick }: {
  icon: typeof MessageSquare; title: string; pill?: { text: string; tone: "green" | "amber" } | null; dot?: boolean; iconTone?: string; onClick: () => void;
}) => (
  <button type="button" onClick={onClick} className="group flex min-h-8 w-full items-center gap-2.5 rounded-[8px] px-2 py-1 text-left text-[12.5px] font-medium text-ink cursor-pointer transition-colors hover:bg-hover active:scale-[0.99]">
    <Icon aria-hidden="true" className={`h-3.5 w-3.5 shrink-0 ${iconTone ?? "text-sec group-hover:text-ink"}`} />
    <span className="min-w-0 flex-1 truncate" title={title}>{title}</span>
    {dot && <span aria-hidden="true" className="h-1.5 w-1.5 shrink-0 rounded-full bg-info" />}
    {pill && <StatusPill tone={pill.tone}>{pill.text}</StatusPill>}
    {pill && <ChevronRight aria-hidden="true" className="h-3 w-3 shrink-0 text-muted" />}
  </button>
);

export function TrayPanelWindow() {
  const [state, setState] = useState<AppStateSnapshot | null>(null), [apps, setApps] = useState<ConnectedAppDto[]>([]), [grants, setGrants] = useState<PermissionGrant[]>([]);
  const [pinned, setPinned] = useState<PinnedAppDto[]>([]), [activity, setActivity] = useState<ActivityEntryDto[]>([]), [phase3, setPhase3] = useState<Phase3RuntimeStatusDto | null>(null);
  const [llama, setLlama] = useState<ManagedLlamaStatusDto | null>(null), [models, setModels] = useState<GgufModelStatusDto[]>([]), [downloads, setDownloads] = useState<Record<string, ModelDownloadProgressEvent>>({});
  const [version, setVersion] = useState("0.10.10"), [draft, setDraft] = useState(""), [choosingFor, setChoosingFor] = useState<string | null>(null), [problem, setProblem] = useState<string | null>(null);
  const [pinnedLimit, setPinnedLimit] = useState(50), [submittingDraft, setSubmittingDraft] = useState(false), [showEndpoints, setShowEndpoints] = useState(false), [copiedKey, setCopiedKey] = useState<string | null>(null);
  const refreshSeqRef = useRef(0), submittingDraftRef = useRef(false), copyTimerRef = useRef<number | null>(null);

  const fail = (e: unknown) => setProblem(errText(e)), run = <T,>(p: Promise<T>, onOk?: (v: T) => void) => { setProblem(null); p.then(onOk, fail); };
  const refresh = useEffectEvent(() => {
    const seq = ++refreshSeqRef.current;
    run(
      Promise.all([cloakIpc.getAppState(), cloakIpc.listConnectedApps(), cloakIpc.listPermissionGrants(), cloakIpc.getPinnedApps(), cloakIpc.listRecentActivity(), cloakIpc.getPhase3RuntimeStatus(), cloakIpc.getManagedLlamaStatus(), cloakIpc.listGgufCatalog()]),
      ([snap, connected, permGrants, pins, recent, p3, managed, catalog]) => {
        if (refreshSeqRef.current !== seq) return;
        setState(snap); setApps(connected); setGrants(permGrants); setPinned(pins); setActivity(recent); setPhase3(p3); setLlama(managed); setModels(catalog.models);
        setDownloads((prev) => syncActiveDownloads(prev, catalog));
      },
    );
  });
  const dismiss = async () => { setChoosingFor(null); setShowEndpoints(false); if (isTauriRuntime()) await cloakIpc.hideUtilityWindow("traypanel"); };
  const onKeyDown = useEffectEvent((e: KeyboardEvent) => { if (e.key === "Escape") { e.preventDefault(); void dismiss(); } });

  const onListenerReady = useWindowReady("traypanel", 5, cloakIpc.windowReady);
  useTauriEvent(cloakIpc.onStateChanged, setState, onListenerReady);
  useTauriEvent(cloakIpc.onAppsChanged, () => { Promise.all([cloakIpc.listConnectedApps(), cloakIpc.listPermissionGrants(), cloakIpc.getPinnedApps()]).then(([c, g, p]) => { setApps(c); setGrants(g); setPinned(p); }, fail); }, onListenerReady);
  useTauriEvent(cloakIpc.onActivityChanged, () => { cloakIpc.listRecentActivity().then(setActivity, fail); }, onListenerReady);
  useTauriEvent(cloakIpc.onTorChanged, () => { cloakIpc.getPhase3RuntimeStatus().then(setPhase3, fail); }, onListenerReady);
  useTauriEvent(cloakIpc.onModelDownloadProgress, (ev) => setDownloads((prev) => {
    if (ev.phase === "downloading" || ev.phase === "verifying") return { ...prev, [ev.modelId]: ev };
    if (!(ev.modelId in prev)) return prev;
    const next = { ...prev }; delete next[ev.modelId]; return next;
  }), onListenerReady);
  useEffect(() => { if (choosingFor && !pinned.some((a) => a.id === choosingFor && a.cloud.kind === "chooseProvider")) setChoosingFor(null); }, [choosingFor, pinned]);
  useEffect(() => {
    refresh(); let stopFocus: (() => void) | undefined, live = true;
    if (isTauriRuntime()) { void getCurrentWindow().onFocusChanged(({ payload: f }) => { if (f) refresh(); else { setChoosingFor(null); setShowEndpoints(false); } }).then((u) => { if (live) stopFocus = u; else u(); }); getVersion().then(setVersion, () => {}); }
    const onKey = (e: KeyboardEvent) => onKeyDown(e); window.addEventListener("keydown", onKey);
    return () => { live = false; stopFocus?.(); window.removeEventListener("keydown", onKey); if (copyTimerRef.current !== null) window.clearTimeout(copyTimerRef.current); };
  }, []);

  const openMain = (screen: TrayScreen) => { dismiss().then(() => cloakIpc.openMainWindow(screen)).catch(fail); };
  const startAgainAction = useAsyncAction(async (part: StopPart) => {
    setProblem(null);
    try { setPhase3(part === "tor" ? await cloakIpc.startTorDaemon() : await cloakIpc.startZkapiVm()); }
    catch (err) { const r = await cloakIpc.getPhase3RuntimeStatus(); setPhase3(r); if (!(part === "tor" ? r.torStop : r.vmStop)) fail(err); }
  });
  const copyFlash = (key: string, text: string) => {
    void navigator.clipboard?.writeText(text).catch(() => {});
    setCopiedKey(key);
    if (copyTimerRef.current !== null) window.clearTimeout(copyTimerRef.current);
    copyTimerRef.current = window.setTimeout(() => setCopiedKey((c) => (c === key ? null : c)), 1500);
  };
  const submitDraft = async (e: FormEvent) => {
    e.preventDefault(); const text = draft.trim();
    if (!text || submittingDraftRef.current) return;
    submittingDraftRef.current = true; setSubmittingDraft(true); setProblem(null);
    try { await cloakIpc.openChatWithDraft(text); setDraft(""); await dismiss(); }
    catch (err) { fail(err); } finally { submittingDraftRef.current = false; setSubmittingDraft(false); }
  };

  const port = state?.doorPort ?? 8742, baseUrl = `http://127.0.0.1:${port}`, openaiUrl = `${baseUrl}/v1`, mcpUrl = `${baseUrl}/v1/context/mcp`;
  const torRunning = phase3?.torState === "running", torBooting = phase3?.torState === "bootstrapping" || phase3?.torState === "starting";
  const attention = phase3 ? firstStop(phase3) : null, modelStop = llama?.stop ?? null;
  const active = Object.values(downloads).filter((d) => d.phase === "downloading" || d.phase === "verifying");
  const modelNames = Object.fromEntries(models.flatMap((m) => (m.unfiltered ? [[m.id, m.name], [m.unfiltered.id, "Unfiltered"]] : [[m.id, m.name]])));
  const runningModel = llama?.running ? (models.find((m) => m.id === llama.modelId) ?? null) : null;
  const modelDownloading = modelStop !== null && active.some((d) => d.modelId === modelStop.modelId);
  const cloudAllowed = state !== null && state.securityProfile !== "localOnly", spent = state ? spendLine(state) : null, blockedEntry = activity.find((e) => e.status === "blocked");
  const liveGrants = state ? liveActiveGrants(grants, apps, state.doorPaused).length : 0;
  const [gwLabel, gwDot] = state?.doorPaused ? ["Apps Paused", "bg-warn"] : attention ? ["Needs Attention", "bg-warn"] : torBooting ? ["Starting Tor…", "bg-info"] : state?.door.state === "open" ? [torRunning ? "Running · Tor" : "Running", "bg-ok"] : state?.door.state === "refused" ? ["Port Conflict", "bg-warn"] : ["Ready", "bg-muted"];
  const doorMode = state?.doorPaused ? "Paused" : torRunning ? "Tor" : "Local";
  const availUpdate = state?.securityProfile === "privateCloud" && state.platform !== "linux" ? state.updateAvailable : null;
  const updateTitle = !state ? "Updates…" : state.platform === "linux" ? "Update Cloak Manually…"
    : availUpdate ? `Update Available v${availUpdate.replace(/^v/i, "")}` : "Check for Updates…";
  const allInfoCopy = `Cloak ${version}\nOpenAI: ${openaiUrl}\nAnthropic: ${baseUrl}\nContext MCP: ${mcpUrl}`;

  return (
    <div className="mx-auto flex h-full max-h-[600px] w-full max-w-[336px] flex-col overflow-hidden rounded-[14px] bg-card border border-strong shadow-[var(--shadow-float)]">
      <div className="min-h-0 flex-1 space-y-2 overflow-y-auto p-3">
        <div className={`flex w-full items-center gap-2 rounded-[11px] border px-2.5 py-2 transition-colors ${showEndpoints ? "border-info/40 bg-info/10" : "border-hairline bg-subtle hover:bg-hover"}`}>
          <button type="button" aria-expanded={showEndpoints} onClick={() => setShowEndpoints((v) => !v)} title="Click to copy local Cloak Incognito endpoints or pause/resume Connected Apps." className="flex min-w-0 flex-1 items-center gap-2.5 text-left cursor-pointer">
            <CloakTileLogo size={28} />
            <div className="min-w-0 flex-1">
              <p className="truncate text-[13px] font-semibold leading-tight text-ink">Cloak</p>
              <p className="mt-0.5 flex items-center gap-1.5 text-[11.5px]"><span aria-hidden="true" className={`h-[7px] w-[7px] shrink-0 rounded-full ${gwDot}`} /><span className={`truncate ${state?.doorPaused ? "text-warn" : "text-sec"}`}>{gwLabel}</span></p>
            </div>
          </button>
          <button type="button" disabled={!cloudAllowed || startAgainAction.busy} onClick={() => void (torRunning || torBooting ? run(cloakIpc.stopTorDaemon(), setPhase3) : startAgainAction.run("tor"))} aria-label="Toggle Tor" aria-pressed={torRunning} title={!cloudAllowed ? "Tor is disabled in Local PC only mode." : torRunning ? "Tor running — click to stop Tor." : "Start Tor."} className={`inline-flex h-[26px] w-[26px] shrink-0 items-center justify-center rounded-full border transition-colors ${torRunning ? "border-purple-400/60 bg-purple-500/20 text-purple-300" : "border-hairline bg-subtle text-sec hover:text-ink"} ${!cloudAllowed ? "opacity-40 cursor-not-allowed" : "cursor-pointer"}`}>
            <svg viewBox="0 0 16 16" className="h-3.5 w-3.5" fill="none" stroke="currentColor" strokeWidth="1.35" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true"><path d="M8 3.5Q7.2 1.8 5.8 1M8 3.5Q8.8 1.8 10.2 1M8 3.5C9.9 4.5 13.4 6.7 13.4 9.9C13.4 13.1 10.9 15 8 15C5.1 15 2.6 13.1 2.6 9.9C2.6 6.7 6.1 4.5 8 3.5ZM8 4C5 7.7 5 12.5 8 14.9M8 4C11 7.7 11 12.5 8 14.9" /></svg>
          </button>
          <button type="button" aria-expanded={showEndpoints} aria-label={showEndpoints ? "Hide Cloak Incognito endpoints" : "Show Cloak Incognito endpoints"} onClick={() => setShowEndpoints((v) => !v)} className="inline-flex h-6 w-5 shrink-0 items-center justify-center text-sec cursor-pointer">
            {showEndpoints ? <ChevronDown aria-hidden="true" className="h-3.5 w-3.5" /> : <ChevronRight aria-hidden="true" className="h-3.5 w-3.5" />}
          </button>
        </div>

        {showEndpoints && (
          <section aria-label="Cloak Incognito endpoints" className={`${CARD} space-y-1 p-2`}>
            {([["openai", "OpenAI", openaiUrl], ["anthropic", "Anthropic", baseUrl], ["mcp", "Context MCP", mcpUrl]] as const).map(([k, lbl, val]) => (
              <button key={k} type="button" onClick={() => copyFlash(k, val)} title={`Copy ${val}`} className="flex w-full items-center gap-1.5 rounded-[6px] px-1.5 py-1 text-left text-[11px] cursor-pointer hover:bg-hover">
                {copiedKey === k ? <Check aria-hidden="true" className="h-3 w-3 shrink-0 text-ok" /> : <Copy aria-hidden="true" className="h-3 w-3 shrink-0 text-sec" />}
                <span className="w-[68px] shrink-0 font-semibold text-sec">{lbl}</span>
                <code className="font-mono-cloak min-w-0 flex-1 truncate text-ink">{val}</code>
              </button>
            ))}
            <div className="flex items-center justify-between gap-2 border-t border-hairline pt-1.5 px-1.5">
              <div className="min-w-0"><p className="text-[11.5px] font-medium text-ink">Connected Apps Proxy</p><p className="truncate text-[10.5px] text-sec">{state?.doorPaused ? "All app requests blocked" : `${apps.length} connected · local chat unaffected`}</p></div>
              <button type="button" onClick={() => run(cloakIpc.updateSettings({ doorPaused: !state?.doorPaused }), setState)} className="cloak-btn-secondary shrink-0 px-2 py-0.5 text-[11px]">{state?.doorPaused ? "Resume" : "Pause"}</button>
            </div>
          </section>
        )}

        <div className="flex items-center justify-between gap-2 border-y border-hairline px-2 py-1.5 text-[11.5px]">
          <div className="min-w-0 space-y-0.5 tabular-nums">
            <div className="flex items-center gap-2"><span className="w-[92px] shrink-0 text-sec">Cloak</span><span className="font-medium text-ink">{version}</span></div>
            <div className="flex items-center gap-2"><span className="w-[92px] shrink-0 text-sec">Cloak Incognito</span><span className={`truncate ${state?.doorPaused ? "text-warn" : "text-ink"}`}>127.0.0.1:{port} · {doorMode}</span></div>
          </div>
          <button type="button" onClick={() => copyFlash("versions", allInfoCopy)} aria-label="Copy Cloak version and Incognito endpoints" title="Copy version and Cloak Incognito endpoints." className="inline-flex h-6 w-6 shrink-0 items-center justify-center rounded-[6px] text-sec cursor-pointer hover:bg-hover hover:text-ink">
            {copiedKey === "versions" ? <Check aria-hidden="true" className="h-3.5 w-3.5 text-ok" /> : <Copy aria-hidden="true" className="h-3.5 w-3.5" />}
          </button>
        </div>

        {cloudAllowed && state?.trayCreditGlance && (
          <section aria-label="Cloud credit status" className={`flex flex-wrap items-start justify-between gap-2 rounded-[10px] border px-3 py-2 text-[11.5px] ${GLANCE_TONE[state.trayCreditGlance.tone] ?? GLANCE_TONE.neutral}`}>
            <div className="min-w-0 flex-1 space-y-0.5"><p className="font-semibold leading-snug break-words text-ink">{state.trayCreditGlance.headline}</p><p className="text-[11px] leading-snug break-words text-sec">{state.trayCreditGlance.detail}</p></div>
            {state.trayCreditGlance.actionLabel && <button type="button" onClick={() => openMain("cloud")} className="cloak-btn-secondary shrink-0 px-2 py-0.5 text-[11px]">{state.trayCreditGlance.actionLabel}</button>}
          </section>
        )}
        {pinned.length > 0 && (
          <section aria-labelledby="traypanel-pinned" className={`${CARD} px-3 py-1.5`}>
            <h2 id="traypanel-pinned" className="text-[11.5px] font-semibold leading-6 text-sec">Private Cloud</h2>
            <ul>{pinned.slice(0, pinnedLimit).map((app) => (
              <li key={app.id}>
                <div className="flex min-h-10 items-center gap-2 py-1">
                  <div className="min-w-0 flex-1"><p className="truncate text-[12.5px] font-medium" title={app.name}>{app.name}</p>{app.cloud.kind === "switch" && <p className="truncate text-[11px] text-sec" title={app.cloud.detail}>{app.cloud.detail}</p>}</div>
                  {app.cloud.kind === "switch" ? <Switch checked={app.cloud.enabled} disabled={!app.cloud.canSwitch} label={`Private cloud for ${app.name}`} onChange={(on) => run(cloakIpc.setPinnedAppCloud(app.id, on, null))} /> : <button type="button" aria-expanded={choosingFor === app.id} aria-label={`Choose a private cloud provider for ${app.name}`} onClick={() => setChoosingFor(choosingFor === app.id ? null : app.id)} className="cloak-btn-secondary shrink-0">{choosingFor === app.id ? "Cancel" : "Choose provider…"}</button>}
                </div>
                {app.cloud.kind === "chooseProvider" && choosingFor === app.id && <div className="flex flex-wrap gap-1.5 pb-2">{app.cloud.providers.map((route) => <button key={route} type="button" onClick={() => { setChoosingFor(null); run(cloakIpc.setPinnedAppCloud(app.id, true, route)); }} className="cloak-btn-secondary">{DOOR_ROUTE_META[route].shortLabel}</button>)}</div>}
              </li>
            ))}</ul>
            <ShowMoreFooter shown={pinnedLimit} total={pinned.length} onMore={() => setPinnedLimit((n) => n + 50)} className="pb-1.5 pt-1" />
          </section>
        )}
        {attention && <StopBanner title={attention.stop.title} remedy={attention.stop.remedy} action={attention.stop.startAgain && <button type="button" disabled={startAgainAction.busy} onClick={() => void startAgainAction.run(attention.part)} className="cloak-btn-secondary inline-flex items-center gap-1.5"><Play aria-hidden="true" className="h-3 w-3" />{startAgainAction.busy ? "Starting…" : "Start Again"}</button>} />}
        {modelStop && <StopBanner title={modelStop.title} remedy={modelStop.remedy} action={<button type="button" disabled={modelDownloading} onClick={() => run(cloakIpc.downloadGgufModel(modelStop.modelId).then(() => cloakIpc.getManagedLlamaStatus()), setLlama)} className="cloak-btn-secondary">{modelFixTitle(modelStop.fix, modelDownloading)}</button>} />}
        {active.map((d) => { const pct = Math.min(100, (d.downloadedBytes / Math.max(d.totalBytes, 1)) * 100), title = [downloadWord(d.phase), modelNames[d.modelId]].filter(Boolean).join(" "); return <section key={d.modelId} className={`${CARD} space-y-1.5 px-3 py-2`}><div className="flex min-h-7 items-center gap-2 py-0.5"><LoaderCircle aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-sec motion-safe:animate-spin" /><p className="min-w-0 flex-1 truncate text-[12px] font-medium" title={title}>{title}</p>{d.phase === "downloading" && <button type="button" onClick={() => run(cloakIpc.cancelGgufDownload(d.modelId))} className="cloak-btn-secondary shrink-0">Cancel</button>}</div><div className="flex items-center gap-2 text-[11.5px] tabular-nums text-sec"><ProgressBar percent={pct} label={title} className="flex-1" /><span className="shrink-0">{formatBytesProgress(d.downloadedBytes, d.totalBytes)}</span></div></section>; })}

        <div className="flex items-center gap-1.5">
          <form onSubmit={submitDraft} className={`${CARD} flex min-h-9 min-w-0 flex-1 items-center gap-2 px-2.5 py-1 focus-within:outline-2 focus-within:outline-offset-1 focus-within:outline-[var(--focus-ring)]`}>
            <Lock aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-sec" /><label htmlFor="traypanel-ask" className="sr-only">Ask Cloak</label>
            <input id="traypanel-ask" value={draft} onChange={(e) => setDraft(e.target.value)} placeholder="Ask Cloak…" autoComplete="off" className="min-w-0 flex-1 bg-transparent text-[12.5px] text-ink outline-none placeholder:text-muted" />
            {draft.trim() ? <button type="submit" disabled={submittingDraft} aria-label="Open Draft in Chat" className="cloak-icon-btn inline-flex h-[20px] w-[20px] shrink-0 items-center justify-center rounded-full text-ink cursor-pointer disabled:opacity-45"><CircleArrowUp aria-hidden="true" className="h-[17px] w-[17px]" /></button> : <span aria-hidden="true" className="w-[18px] shrink-0 text-center text-[11.5px] text-muted">↵</span>}
          </form>
          <button type="button" onClick={() => run(dismiss().then(() => cloakIpc.toggleCommandWheel()))} aria-label="Command Wheel" title="Open Cloak Command Wheel (Alt+Shift+Space)" className={`${CARD} inline-flex h-9 w-9 shrink-0 items-center justify-center text-sec cursor-pointer hover:bg-hover hover:text-ink`}><Compass aria-hidden="true" className="h-4 w-4" /></button>
        </div>

        <nav aria-label="Cloak quick actions" className="space-y-0.5">
          <ActionRow icon={MessageSquare} title="Open Chat" onClick={() => openMain("chat")} />
          <ActionRow icon={Laptop} title="Local" onClick={() => openMain("local")} />
          {cloudAllowed && <ActionRow icon={CreditCard} title="Cloud AI" onClick={() => openMain("cloud")} />}
          <ActionRow icon={Briefcase} title="Work" onClick={() => openMain("local-work")} />
          <ActionRow icon={Cable} title="Connected Apps" pill={state?.doorPaused ? { text: "Paused", tone: "amber" } : liveGrants > 0 ? { text: plural(liveGrants, "grant", "grants"), tone: "green" } : null} onClick={() => openMain("apps")} />
          <ActionRow icon={Lock} title="Private Funds" onClick={() => openMain("privateFunds")} />
        </nav>

        {llama?.running && <section className={`${CARD} flex min-h-11 items-center gap-2 px-3 py-1.5`}><MemoryStick aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-ok" /><div className="min-w-0 flex-1"><p className="truncate text-[12px] font-medium" title={llama.modelName ?? undefined}>{llama.modelName}</p><p className="truncate text-[11px] tabular-nums text-sec">{runningModel ? `Running · ~${runningModel.workingMemoryGb.toFixed(1)} GB` : "Running"}</p></div><button type="button" onClick={() => run(cloakIpc.stopManagedLlama(), setLlama)} className="cloak-btn-secondary shrink-0">Stop</button></section>}
        {spent && <p className="px-2 text-[11px] tabular-nums break-words text-sec">{spent}</p>}
        {blockedEntry && (() => { const blockedText = `Blocked ${blockedEntry.secretKinds[0] ?? "secret"} from ${blockedEntry.appName}`; return <section aria-label="Blocked secret alert" className={`${CARD} flex items-center gap-2 px-3 py-2`}><ShieldAlert aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-err" /><p className="min-w-0 flex-1 truncate text-[12px] font-medium" title={blockedText}>{blockedText}</p><button type="button" onClick={() => openMain("apps")} className="shrink-0 text-[11.5px] font-medium text-info cursor-pointer hover:underline">Inspect</button></section>; })()}

        <div className="border-t border-hairline pt-1.5 space-y-0.5">
          <ActionRow icon={ArrowDownCircle} iconTone={availUpdate ? "text-info" : undefined} dot={Boolean(availUpdate)} title={updateTitle} onClick={() => openMain("updates")} />
          <ActionRow icon={Settings} title="Settings…" onClick={() => openMain("settings")} />
          <ActionRow icon={Power} title="Quit Cloak" onClick={() => run(cloakIpc.quitApp())} />
        </div>
        {problem && <p role="alert" title={problem} className="px-2 text-[11px] text-err [overflow-wrap:anywhere]">{problem}</p>}
      </div>
    </div>
  );
}
