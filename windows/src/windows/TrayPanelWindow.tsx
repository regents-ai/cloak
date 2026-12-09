import { useEffect, useEffectEvent, useRef, useState, type FormEvent, type ReactNode } from "react";
import { getVersion } from "@tauri-apps/api/app";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  Briefcase, Cable, ChevronRight, CircleArrowUp, Cloud, Compass, CreditCard, Laptop, LoaderCircle,
  Lock, MemoryStick, MessageSquare, Pause, Play, Settings, ShieldAlert, TriangleAlert,
} from "lucide-react";
import {
  DOOR_ROUTE_META, firstStop, formatMicroUsd, modelFixTitle, type ActivityEntryDto,
  type AppStateSnapshot, type ConnectedAppDto, type GgufCatalogSnapshotDto, type GgufModelStatusDto,
  type ManagedLlamaStatusDto, type ModelDownloadProgressEvent, type Phase3RuntimeStatusDto,
  type PinnedAppDto, type SecurityProfile, type StopPart,
} from "../types/cloak";
import { cloakIpc, isTauriRuntime, type TrayScreen } from "../lib/ipc";
import { downloadWord, errText, formatBytesProgress } from "../lib/format";
import { useAsyncAction, useTauriEvent, useWindowReady } from "../lib/hooks";
import { CloakTileLogo } from "../components/BrandMark";
import { Switch } from "../components/Controls";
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

export function TrayPanelWindow() {
  const [state, setState] = useState<AppStateSnapshot | null>(null), [apps, setApps] = useState<ConnectedAppDto[]>([]), [pinned, setPinned] = useState<PinnedAppDto[]>([]), [activity, setActivity] = useState<ActivityEntryDto[]>([]);
  const [phase3, setPhase3] = useState<Phase3RuntimeStatusDto | null>(null), [llama, setLlama] = useState<ManagedLlamaStatusDto | null>(null), [models, setModels] = useState<GgufModelStatusDto[]>([]), [downloads, setDownloads] = useState<Record<string, ModelDownloadProgressEvent>>({});
  const [version, setVersion] = useState(""), [draft, setDraft] = useState(""), [choosingFor, setChoosingFor] = useState<string | null>(null), [problem, setProblem] = useState<string | null>(null), [pinnedLimit, setPinnedLimit] = useState(50), [submittingDraft, setSubmittingDraft] = useState(false);
  const refreshSeqRef = useRef(0), submittingDraftRef = useRef(false);

  const fail = (e: unknown) => setProblem(errText(e)), run = <T,>(p: Promise<T>, onOk?: (v: T) => void) => { setProblem(null); p.then(onOk, fail); };
  const refresh = useEffectEvent(() => {
    const seq = ++refreshSeqRef.current;
    run(
      Promise.all([cloakIpc.getAppState(), cloakIpc.listConnectedApps(), cloakIpc.getPinnedApps(), cloakIpc.listRecentActivity(), cloakIpc.getPhase3RuntimeStatus(), cloakIpc.getManagedLlamaStatus(), cloakIpc.listGgufCatalog()]),
      ([snap, connected, pins, recent, p3, managed, catalog]) => {
        if (refreshSeqRef.current !== seq) return;
        setState(snap); setApps(connected); setPinned(pins); setActivity(recent); setPhase3(p3); setLlama(managed); setModels(catalog.models);
        setDownloads((prev) => syncActiveDownloads(prev, catalog));
      },
    );
  });
  const dismiss = async () => { setChoosingFor(null); if (isTauriRuntime()) await cloakIpc.hideUtilityWindow("traypanel"); };
  const onKeyDown = useEffectEvent((e: KeyboardEvent) => { if (e.key === "Escape") { e.preventDefault(); void dismiss(); } });

  const onListenerReady = useWindowReady("traypanel", 5, cloakIpc.windowReady);
  useTauriEvent(cloakIpc.onStateChanged, setState, onListenerReady);
  useTauriEvent(cloakIpc.onAppsChanged, () => { Promise.all([cloakIpc.listConnectedApps(), cloakIpc.getPinnedApps()]).then(([c, p]) => { setApps(c); setPinned(p); }, fail); }, onListenerReady);
  useTauriEvent(cloakIpc.onActivityChanged, () => { cloakIpc.listRecentActivity().then(setActivity, fail); }, onListenerReady);
  useTauriEvent(cloakIpc.onTorChanged, () => { cloakIpc.getPhase3RuntimeStatus().then(setPhase3, fail); }, onListenerReady);
  useTauriEvent(cloakIpc.onModelDownloadProgress, (ev) => setDownloads((prev) => {
    if (ev.phase === "downloading" || ev.phase === "verifying") return { ...prev, [ev.modelId]: ev };
    if (!(ev.modelId in prev)) return prev;
    const next = { ...prev }; delete next[ev.modelId]; return next;
  }), onListenerReady);
  useEffect(() => {
    if (choosingFor && !pinned.some((a) => a.id === choosingFor && a.cloud.kind === "chooseProvider")) setChoosingFor(null);
  }, [choosingFor, pinned]);
  useEffect(() => {
    refresh(); let stopFocus: (() => void) | undefined, live = true;
    if (isTauriRuntime()) { void getCurrentWindow().onFocusChanged(({ payload: f }) => { if (f) refresh(); else setChoosingFor(null); }).then((u) => { if (live) stopFocus = u; else u(); }); getVersion().then(setVersion, fail); }
    const onKey = (e: KeyboardEvent) => onKeyDown(e); window.addEventListener("keydown", onKey);
    return () => { live = false; stopFocus?.(); window.removeEventListener("keydown", onKey); };
  }, []);

  const openMain = (screen: TrayScreen) => { dismiss().then(() => cloakIpc.openMainWindow(screen)).catch(fail); };
  const startAgainAction = useAsyncAction(async (part: StopPart) => {
    setProblem(null);
    try { setPhase3(part === "tor" ? await cloakIpc.startTorDaemon() : await cloakIpc.startZkapiVm()); }
    catch (err) { const r = await cloakIpc.getPhase3RuntimeStatus(); setPhase3(r); if (!(part === "tor" ? r.torStop : r.vmStop)) fail(err); }
  });
  const openCloudChat = (profile: SecurityProfile) => { dismiss().then(() => cloakIpc.openNewChat(profile === "anonCloud" ? "zkapi" : "near")).catch(fail); };
  const submitDraft = async (e: FormEvent) => {
    e.preventDefault();
    const text = draft.trim();
    if (!text || submittingDraftRef.current) return;
    submittingDraftRef.current = true; setSubmittingDraft(true); setProblem(null);
    try { await cloakIpc.openChatWithDraft(text); setDraft(""); await dismiss(); }
    catch (err) { fail(err); }
    finally { submittingDraftRef.current = false; setSubmittingDraft(false); }
  };

  const active = Object.values(downloads).filter((d) => d.phase === "downloading" || d.phase === "verifying");
  const modelNames = Object.fromEntries(models.flatMap((m) => (m.unfiltered ? [[m.id, m.name], [m.unfiltered.id, "Unfiltered"]] : [[m.id, m.name]])));
  const runningModel = llama?.running ? (models.find((m) => m.id === llama.modelId) ?? null) : null;
  const attention = phase3 ? firstStop(phase3) : null, modelStop = llama?.stop ?? null, modelDownloading = modelStop !== null && active.some((d) => d.modelId === modelStop.modelId);
  const cloudAllowed = state !== null && state.securityProfile !== "localOnly", spent = state ? spendLine(state) : null, blockedEntry = activity.find((e) => e.status === "blocked");
  const tiles: Array<{ Icon: typeof MessageSquare; title: string; screen: TrayScreen; wide?: boolean; show?: boolean }> = [
    { Icon: MessageSquare, title: "Open Chat", screen: "chat" }, { Icon: Laptop, title: "Local", screen: "local" }, { Icon: CreditCard, title: "Cloud AI", screen: "cloud", show: cloudAllowed },
    { Icon: Briefcase, title: "Work", screen: "local-work" }, { Icon: Cable, title: "Connected Apps", screen: "apps" }, { Icon: Lock, title: "Private Funds", screen: "privateFunds" }, { Icon: Settings, title: "Settings", screen: "settings", wide: cloudAllowed },
  ];

  return (
    <div className="mx-auto flex h-full max-h-[560px] w-full max-w-[360px] flex-col overflow-hidden rounded-[12px] bg-card border border-strong shadow-[var(--shadow-float)]">
      <header className="flex min-h-14 shrink-0 items-center justify-between gap-2 border-b border-hairline px-4 py-2">
        <div className="flex min-w-0 items-center gap-2"><CloakTileLogo size={22} /><h1 className="text-[13.5px] font-semibold tracking-tight">Cloak</h1></div>
        <div className="flex shrink-0 items-center gap-1.5">
          <button type="button" onClick={() => run(dismiss().then(() => cloakIpc.toggleCommandWheel()))} aria-label="Command Wheel" title="Open Cloak Command Wheel (Alt+Shift+Space)" className="inline-flex h-7 w-7 items-center justify-center rounded-[7px] border border-hairline bg-card text-sec cursor-pointer transition-colors duration-150 hover:bg-hover hover:text-ink"><Compass aria-hidden="true" className="h-3.5 w-3.5" /></button>
          {state?.doorPaused ? <button type="button" onClick={() => run(cloakIpc.updateSettings({ doorPaused: false }), setState)} className="cloak-btn-primary inline-flex shrink-0 whitespace-nowrap items-center gap-1.5"><Play aria-hidden="true" className="h-3 w-3" />Resume apps</button>
            : (apps.length > 0 || activity.length > 0) && <button type="button" onClick={() => run(cloakIpc.updateSettings({ doorPaused: true }), setState)} className="cloak-btn-secondary inline-flex shrink-0 whitespace-nowrap items-center gap-1.5"><Pause aria-hidden="true" className="h-3 w-3" />Pause apps</button>}
        </div>
      </header>

      <div className="min-h-0 flex-1 space-y-2.5 overflow-y-auto px-3 py-3">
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
                <div className="flex min-h-11 items-center gap-2 py-1.5">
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

        <div className="space-y-1.5">
          <div className="grid grid-cols-2 gap-1.5">{tiles.filter((t) => t.show !== false).map(({ Icon, title, screen, wide }) => <button key={screen} type="button" onClick={() => openMain(screen)} className={`${CARD} group flex min-h-9 items-center gap-2 px-2.5 py-1.5 text-[12.5px] font-medium cursor-pointer hover:bg-hover hover:border-strong ${wide ? "col-span-2" : ""}`}><Icon aria-hidden="true" className="h-4 w-4 shrink-0 text-sec group-hover:text-ink transition-colors duration-150" /><span className="truncate" title={title}>{title}</span></button>)}</div>
          {state && cloudAllowed && <button type="button" onClick={() => openCloudChat(state.securityProfile)} className="group flex min-h-8 w-full items-center gap-2 rounded-[8px] px-2.5 py-1 text-[12px] font-medium text-sec cursor-pointer hover:bg-hover hover:text-ink"><Cloud aria-hidden="true" className="h-3.5 w-3.5 shrink-0" /><span className="flex-1 text-left">Cloud Chat</span><ChevronRight aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-muted transition-transform duration-150 ease-[var(--ease-out)] cloak-reduce-no-transform group-hover:translate-x-0.5" /></button>}
        </div>
        {llama?.running && <section className={`${CARD} flex min-h-12 items-center gap-2 px-3 py-2`}><MemoryStick aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-ok" /><div className="min-w-0 flex-1"><p className="truncate text-[12px] font-medium" title={llama.modelName ?? undefined}>{llama.modelName}</p><p className="truncate text-[11px] tabular-nums text-sec" title={runningModel ? `Running · ~${runningModel.workingMemoryGb.toFixed(1)} GB` : "Running"}>{runningModel ? `Running · ~${runningModel.workingMemoryGb.toFixed(1)} GB` : "Running"}</p></div><button type="button" onClick={() => run(cloakIpc.stopManagedLlama(), setLlama)} className="cloak-btn-secondary shrink-0">Stop</button></section>}
        {spent && <p className="px-1 text-[11.5px] tabular-nums break-words text-sec">{spent}</p>}
        {blockedEntry && (() => { const blockedText = `Blocked ${blockedEntry.secretKinds[0] ?? "secret"} from ${blockedEntry.appName}`; return <section aria-label="Blocked secret alert" className={`${CARD} flex items-center gap-2 px-3 py-2`}><ShieldAlert aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-err" /><p className="min-w-0 flex-1 truncate text-[12px] font-medium" title={blockedText}>{blockedText}</p><button type="button" onClick={() => openMain("apps")} className="shrink-0 text-[11.5px] font-medium text-info cursor-pointer hover:underline">Inspect</button></section>; })()}
      </div>

      <form onSubmit={submitDraft} className={`${CARD} mx-3 mb-2 flex min-h-10 shrink-0 items-center gap-2 px-3 py-1.5 focus-within:outline-2 focus-within:outline-offset-1 focus-within:outline-[var(--focus-ring)]`}>
        <Lock aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-sec" /><label htmlFor="traypanel-ask" className="sr-only">Ask Cloak</label>
        <input id="traypanel-ask" value={draft} onChange={(e) => setDraft(e.target.value)} placeholder="Ask Cloak…" autoComplete="off" className="min-w-0 flex-1 bg-transparent text-[13px] text-ink outline-none placeholder:text-muted" />
        {draft.trim() ? <button type="submit" disabled={submittingDraft} aria-label="Open Draft in Chat" className="cloak-icon-btn inline-flex h-[22px] w-[22px] shrink-0 items-center justify-center rounded-full text-ink cursor-pointer disabled:opacity-45"><CircleArrowUp aria-hidden="true" className="h-[18px] w-[18px]" /></button> : <span aria-hidden="true" className="w-[22px] shrink-0 text-center text-[12px] text-muted">↵</span>}
      </form>
      <footer className="flex min-h-10 shrink-0 items-center gap-2 border-t border-hairline px-3 py-1.5 text-[12px]">
        <button type="button" onClick={() => openMain("tour")} className="rounded-[6px] px-2 py-1 font-medium text-sec cursor-pointer hover:bg-hover hover:text-ink">Welcome</button>
        <button type="button" onClick={() => openMain("updates")} className="rounded-[6px] px-2 py-1 font-medium text-sec cursor-pointer hover:bg-hover hover:text-ink">Updates</button>
        {problem ? <p role="alert" title={problem} className="min-w-0 flex-1 truncate text-right text-[11.5px] text-err">{problem}</p> : <span className="flex-1 text-right text-[11px] tabular-nums text-muted">{version}</span>}
      </footer>
    </div>
  );
}
