import { useEffect, useEffectEvent, useState, type FormEvent, type ReactNode } from "react";
import { getVersion } from "@tauri-apps/api/app";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  Cable, ChevronRight, CircleArrowUp, Cloud, Compass, CreditCard, LoaderCircle,
  Lock, MemoryStick, MessageSquare, Pause, Play, Settings, ShieldAlert, TriangleAlert,
} from "lucide-react";
import {
  DOOR_ROUTE_META, firstStop, formatMicroUsd, modelFixTitle, type ActivityEntryDto,
  type AppStateSnapshot, type ConnectedAppDto, type GgufModelStatusDto,
  type ManagedLlamaStatusDto, type ModelDownloadProgressEvent, type Phase3RuntimeStatusDto,
  type PinnedAppDto, type SecurityProfile, type StopPart,
} from "../types/cloak";
import { cloakIpc, isTauriRuntime, type TrayScreen } from "../lib/ipc";
import { CloakTileLogo } from "../components/BrandMark";
import { StatusPill, Switch } from "../components/Controls";
import { downloadWord, formatBytesProgress } from "../views/LocalModelsView";

const CARD = "rounded-[10px] border border-hairline bg-subtle";
const GLANCE_TONE = { red: "cloak-tone-err", amber: "cloak-tone-warn", green: "cloak-tone-ok", neutral: "bg-subtle border-hairline" } as const;

function panelStatus(state: AppStateSnapshot, phase3: Phase3RuntimeStatusDto | null, modelStopped: boolean, downloading: boolean): { title: string; tone: "green" | "amber" | "red" | "neutral" } {
  if (phase3?.torState === "bootstrapping") return { title: "Connecting", tone: "neutral" };
  if (state.doorPaused) return { title: "Apps paused", tone: "amber" };
  if ((phase3 && firstStop(phase3)) || modelStopped) return { title: "Needs attention", tone: "red" };
  if (downloading) return { title: "Downloading", tone: "neutral" };
  return { title: "Ready", tone: "green" };
}

function spendLine(state: AppStateSnapshot): string | null {
  const { spentTodayMicroUsd: spent, reservedMicroUsd: pending } = state.spendSnapshot;
  if (spent <= 0 && pending <= 0) return null;
  const { enabled, dailyLimitMicroUsd } = state.spendPolicy;
  return `Today: ${formatMicroUsd(spent)}${enabled && dailyLimitMicroUsd > 0 ? ` of ${formatMicroUsd(dailyLimitMicroUsd)}` : ""}${pending > 0 ? ` · ${formatMicroUsd(pending)} pending` : ""}`;
}

function Tile({ icon, title, wide = false, onClick }: { icon: ReactNode; title: string; wide?: boolean; onClick: () => void }) {
  return (
    <button type="button" onClick={onClick}
      className={`${CARD} flex h-9 items-center gap-2 px-2.5 text-[12.5px] font-medium cursor-pointer transition-colors duration-150 hover:bg-hover ${wide ? "col-span-2" : ""}`}>
      <span aria-hidden="true" className="text-sec">{icon}</span>
      <span className="truncate">{title}</span>
    </button>
  );
}

function StopBanner({ title, remedy, action }: { title: string; remedy: string; action?: ReactNode }) {
  return (
    <section className="space-y-2 rounded-[10px] border px-3 py-2.5 cloak-tone-warn">
      <div className="flex items-start gap-2">
        <TriangleAlert aria-hidden="true" className="mt-0.5 h-3.5 w-3.5 shrink-0 text-warn" />
        <p className="h-12 min-w-0 flex-1 text-[12px] leading-4 line-clamp-3 text-sec" title={`${title} ${remedy}`}>
          <span className="font-medium text-ink">{title}</span> {remedy}
        </p>
      </div>
      {action && <div className="flex justify-end">{action}</div>}
    </section>
  );
}

export function TrayPanelWindow() {
  const [state, setState] = useState<AppStateSnapshot | null>(null);
  const [apps, setApps] = useState<ConnectedAppDto[]>([]);
  const [pinned, setPinned] = useState<PinnedAppDto[]>([]);
  const [activity, setActivity] = useState<ActivityEntryDto[]>([]);
  const [phase3, setPhase3] = useState<Phase3RuntimeStatusDto | null>(null);
  const [llama, setLlama] = useState<ManagedLlamaStatusDto | null>(null);
  const [models, setModels] = useState<GgufModelStatusDto[]>([]);
  const [downloads, setDownloads] = useState<Record<string, ModelDownloadProgressEvent>>({});
  const [version, setVersion] = useState("");
  const [draft, setDraft] = useState("");
  const [choosingFor, setChoosingFor] = useState<string | null>(null);
  const [startingAgain, setStartingAgain] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);

  const refresh = useEffectEvent(() => {
    setProblem(null);
    Promise.all([
      cloakIpc.getAppState(), cloakIpc.listConnectedApps(), cloakIpc.getPinnedApps(),
      cloakIpc.listRecentActivity(), cloakIpc.getPhase3RuntimeStatus(), cloakIpc.getManagedLlamaStatus(), cloakIpc.listGgufCatalog(),
    ]).then(([snap, connected, pins, recent, p3, managed, catalog]) => {
      setState(snap); setApps(connected); setPinned(pins); setActivity(recent);
      setPhase3(p3); setLlama(managed); setModels(catalog.models);
    }, (err) => setProblem(String(err)));
  });

  const onStateChanged = useEffectEvent((snap: AppStateSnapshot) => { setState(snap); });
  const onAppsChanged = useEffectEvent(() => {
    Promise.all([cloakIpc.listConnectedApps(), cloakIpc.getPinnedApps()])
      .then(([connected, pins]) => { setApps(connected); setPinned(pins); }, (err) => setProblem(String(err)));
  });
  const onActivityChanged = useEffectEvent(() => {
    cloakIpc.listRecentActivity().then(setActivity, (err) => setProblem(String(err)));
  });

  const dismiss = async () => { if (isTauriRuntime()) await getCurrentWindow().hide(); };
  const onKeyDown = useEffectEvent((e: KeyboardEvent) => { if (e.key === "Escape") { e.preventDefault(); void dismiss(); } });

  useEffect(() => {
    refresh();
    const stops: Promise<() => void>[] = [
      cloakIpc.onStateChanged((snap) => onStateChanged(snap)),
      cloakIpc.onAppsChanged(() => onAppsChanged()),
      cloakIpc.onActivityChanged(() => onActivityChanged()),
      cloakIpc.onTorChanged(() => { cloakIpc.getPhase3RuntimeStatus().then(setPhase3, (err) => setProblem(String(err))); }),
      cloakIpc.onModelDownloadProgress((ev) => setDownloads((prev) => ({ ...prev, [ev.modelId]: ev }))),
    ];
    if (isTauriRuntime()) {
      stops.push(getCurrentWindow().onFocusChanged(({ payload: focused }) => { if (focused) refresh(); }));
      getVersion().then(setVersion, (err) => setProblem(String(err)));
    }
    const onKey = (e: KeyboardEvent) => onKeyDown(e);
    window.addEventListener("keydown", onKey);
    return () => { window.removeEventListener("keydown", onKey); stops.forEach((s) => void s.then((u) => u())); };
  }, []);

  const openMain = (screen: TrayScreen) => { dismiss().then(() => cloakIpc.openMainWindow(screen)).catch((err) => setProblem(String(err))); };
  const setPaused = (paused: boolean) => { setProblem(null); cloakIpc.updateSettings({ doorPaused: paused }).then(setState, (err) => setProblem(String(err))); };

  const startAgain = async (part: StopPart) => {
    setStartingAgain(true); setProblem(null);
    try { setPhase3(part === "tor" ? await cloakIpc.startTorDaemon() : await cloakIpc.startZkapiVm()); }
    catch (err) {
      const refreshed = await cloakIpc.getPhase3RuntimeStatus();
      setPhase3(refreshed);
      if (!(part === "tor" ? refreshed.torStop : refreshed.vmStop)) setProblem(String(err));
    } finally { setStartingAgain(false); }
  };

  const fixModel = (modelId: string) => {
    setProblem(null);
    cloakIpc.downloadGgufModel(modelId).then(() => cloakIpc.getManagedLlamaStatus()).then(setLlama).catch((err) => setProblem(String(err)));
  };

  const openCloudChat = (profile: SecurityProfile) => {
    dismiss().then(() => cloakIpc.openNewChat(profile === "anonCloud" ? "zkapi" : "near")).catch((err) => setProblem(String(err)));
  };

  const openCommandWheel = () => { setProblem(null); dismiss().then(() => cloakIpc.toggleCommandWheel()).catch((err) => setProblem(String(err))); };
  const submitDraft = (e: FormEvent) => {
    e.preventDefault();
    const text = draft.trim();
    if (!text) return;
    setDraft("");
    dismiss().then(() => cloakIpc.openChatWithDraft(text)).catch((err) => setProblem(String(err)));
  };

  const active = Object.values(downloads).filter((d) => d.phase === "downloading" || d.phase === "verifying");
  const modelNames = Object.fromEntries(models.flatMap((m) => (m.unfiltered ? [[m.id, m.name], [m.unfiltered.id, "Unfiltered"]] : [[m.id, m.name]])));
  const runningModel = llama?.running ? (models.find((m) => m.id === llama.modelId) ?? null) : null;
  const attention = phase3 ? firstStop(phase3) : null;
  const modelStop = llama?.stop ?? null;
  const modelDownloading = modelStop !== null && active.some((d) => d.modelId === modelStop.modelId);
  const cloudAllowed = state !== null && state.securityProfile !== "localOnly";
  const spent = state ? spendLine(state) : null;
  const status = state ? panelStatus(state, phase3, modelStop !== null, active.length > 0) : null;

  return (
    <div className="mx-auto flex h-full max-h-[560px] w-full max-w-[360px] flex-col overflow-hidden rounded-[12px] bg-card border border-strong shadow-[var(--shadow-float)]">
      <header className="flex h-14 shrink-0 items-center justify-between gap-2 border-b border-hairline px-4">
        <div className="flex min-w-0 items-center gap-2">
          <CloakTileLogo size={22} />
          <h1 className="text-[13.5px] font-semibold tracking-tight">Cloak</h1>
          {status && <StatusPill tone={status.tone}>{status.title}</StatusPill>}
        </div>
        <div className="flex shrink-0 items-center gap-1.5">
          <button type="button" onClick={openCommandWheel} aria-label="Command Wheel"
            title="Open Cloak Command Wheel (Alt+Shift+Space)"
            className="inline-flex h-7 w-7 items-center justify-center rounded-[7px] border border-hairline bg-card text-sec cursor-pointer transition-colors duration-150 hover:bg-hover hover:text-ink">
            <Compass aria-hidden="true" className="h-3.5 w-3.5" />
          </button>
          {state?.doorPaused ? (
            <button type="button" onClick={() => setPaused(false)} className="cloak-btn-primary inline-flex shrink-0 items-center gap-1.5">
              <Play aria-hidden="true" className="h-3 w-3" />Resume apps
            </button>
          ) : (apps.length > 0 || activity.length > 0) && (
            <button type="button" onClick={() => setPaused(true)} className="cloak-btn-secondary inline-flex shrink-0 items-center gap-1.5">
              <Pause aria-hidden="true" className="h-3 w-3" />Pause apps
            </button>
          )}
        </div>
      </header>

      <div className="min-h-0 flex-1 space-y-2.5 overflow-y-auto px-3 py-3">
        {cloudAllowed && state?.trayCreditGlance && (
          <section aria-label="Cloud credit status"
            className={`flex items-start justify-between gap-2 rounded-[10px] border px-3 py-2 text-[11.5px] ${GLANCE_TONE[state.trayCreditGlance.tone] ?? GLANCE_TONE.neutral}`}>
            <div className="min-w-0 flex-1 space-y-0.5">
              <p className="font-semibold leading-snug break-words text-ink">{state.trayCreditGlance.headline}</p>
              <p className="text-[11px] leading-snug break-words text-sec">{state.trayCreditGlance.detail}</p>
            </div>
            {state.trayCreditGlance.actionLabel && (
              <button type="button" onClick={() => openMain("cloud")} className="cloak-btn-secondary shrink-0 px-2 py-0.5 text-[11px]">
                {state.trayCreditGlance.actionLabel}
              </button>
            )}
          </section>
        )}

        {pinned.length > 0 && (
          <section aria-labelledby="traypanel-pinned" className={`${CARD} px-3 py-1.5`}>
            <h2 id="traypanel-pinned" className="text-[11.5px] font-semibold leading-6 text-sec">Private Cloud</h2>
            <ul>
              {pinned.map((app) => (
                <li key={app.id}>
                  <div className="flex h-11 items-center gap-2">
                    <div className="min-w-0 flex-1">
                      <p className="truncate text-[12.5px] font-medium">{app.name}</p>
                      {app.cloud.kind === "switch" && <p className="truncate text-[11px] text-sec">{app.cloud.detail}</p>}
                    </div>
                    {app.cloud.kind === "switch" ? (
                      <Switch checked={app.cloud.enabled} disabled={!app.cloud.canSwitch} label={`Private cloud for ${app.name}`}
                        onChange={(on) => { setProblem(null); cloakIpc.setPinnedAppCloud(app.id, on, null).catch((err) => setProblem(String(err))); }} />
                    ) : (
                      <button type="button" aria-expanded={choosingFor === app.id} aria-label={`Choose a private cloud provider for ${app.name}`}
                        onClick={() => setChoosingFor(choosingFor === app.id ? null : app.id)} className="cloak-btn-secondary shrink-0">
                        {choosingFor === app.id ? "Cancel" : "Choose provider…"}
                      </button>
                    )}
                  </div>
                  {app.cloud.kind === "chooseProvider" && choosingFor === app.id && (
                    <div className="flex flex-wrap gap-1.5 pb-2">
                      {app.cloud.providers.map((route) => (
                        <button key={route} type="button" onClick={() => { setChoosingFor(null); setProblem(null); cloakIpc.setPinnedAppCloud(app.id, true, route).catch((err) => setProblem(String(err))); }}
                          className="cloak-btn-secondary">{DOOR_ROUTE_META[route].shortLabel}</button>
                      ))}
                    </div>
                  )}
                </li>
              ))}
            </ul>
          </section>
        )}

        {attention && (
          <StopBanner title={attention.stop.title} remedy={attention.stop.remedy}
            action={attention.stop.startAgain && (
              <button type="button" disabled={startingAgain} onClick={() => void startAgain(attention.part)} className="cloak-btn-secondary inline-flex items-center gap-1.5">
                <Play aria-hidden="true" className="h-3 w-3" />{startingAgain ? "Starting…" : "Start Again"}
              </button>
            )} />
        )}

        {modelStop && (
          <StopBanner title={modelStop.title} remedy={modelStop.remedy}
            action={
              <button type="button" disabled={modelDownloading} onClick={() => fixModel(modelStop.modelId)} className="cloak-btn-secondary">
                {modelFixTitle(modelStop.fix, modelDownloading)}
              </button>
            } />
        )}

        {active.map((d) => {
          const percent = Math.min(100, (d.downloadedBytes / Math.max(d.totalBytes, 1)) * 100);
          const title = [downloadWord(d.phase), modelNames[d.modelId]].filter(Boolean).join(" ");
          return (
            <section key={d.modelId} className={`${CARD} space-y-1.5 px-3 py-2`}>
              <div className="flex h-7 items-center gap-2">
                <LoaderCircle aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-sec motion-safe:animate-spin" />
                <p className="min-w-0 flex-1 truncate text-[12px] font-medium">{title}</p>
                {d.phase === "downloading" && (
                  <button type="button" onClick={() => { setProblem(null); cloakIpc.cancelGgufDownload(d.modelId).catch((err) => setProblem(String(err))); }}
                    className="cloak-btn-secondary shrink-0">Cancel</button>
                )}
              </div>
              <div className="flex items-center gap-2 text-[11.5px] tabular-nums text-sec">
                <div className="h-[5px] flex-1 overflow-hidden rounded-full bg-hover" role="progressbar" aria-label={title} aria-valuemin={0} aria-valuemax={100} aria-valuenow={Math.round(percent)}>
                  <div className="h-full w-full origin-left rounded-full bg-ok transition-transform duration-150 ease-[var(--ease-out)]" style={{ transform: `scaleX(${Math.max(0, Math.min(1, percent / 100))})` }} />
                </div>
                <span className="shrink-0">{formatBytesProgress(d.downloadedBytes, d.totalBytes)}</span>
              </div>
            </section>
          );
        })}

        <div className="space-y-1.5">
          <div className="grid grid-cols-2 gap-1.5">
            <Tile icon={<MessageSquare className="h-4 w-4" />} title="Open Chat" onClick={() => openMain("chat")} />
            <Tile icon={<Cable className="h-4 w-4" />} title="Connected Apps" onClick={() => openMain("apps")} />
            <Tile icon={<Settings className="h-4 w-4" />} title="Settings" wide={!cloudAllowed} onClick={() => openMain("general")} />
            {cloudAllowed && <Tile icon={<CreditCard className="h-4 w-4" />} title="Cloud & Funds" onClick={() => openMain("cloud")} />}
          </div>
          {state && cloudAllowed && (
            <button type="button" onClick={() => openCloudChat(state.securityProfile)}
              className="flex h-8 w-full items-center gap-2 rounded-[8px] px-2.5 text-[12px] font-medium text-sec cursor-pointer transition-colors duration-150 hover:bg-hover">
              <Cloud aria-hidden="true" className="h-3.5 w-3.5" /><span className="flex-1 text-left">Cloud Chat</span>
              <ChevronRight aria-hidden="true" className="h-3.5 w-3.5 text-muted" />
            </button>
          )}
        </div>

        {llama?.running && (
          <section className={`${CARD} flex h-12 items-center gap-2 px-3`}>
            <MemoryStick aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-ok" />
            <div className="min-w-0 flex-1">
              <p className="truncate text-[12px] font-medium">{llama.modelName}</p>
              <p className="truncate text-[11px] tabular-nums text-sec">
                {runningModel ? `Running · ~${runningModel.workingMemoryGb.toFixed(1)} GB` : "Running"}
              </p>
            </div>
            <button type="button" onClick={() => { setProblem(null); cloakIpc.stopManagedLlama().then(setLlama, (err) => setProblem(String(err))); }}
              className="cloak-btn-secondary shrink-0">Stop</button>
          </section>
        )}

        {spent && <p className="truncate px-1 text-[11.5px] tabular-nums text-sec">{spent}</p>}

        {(() => {
          const blockedEntry = activity.find((entry) => entry.status === "blocked");
          if (!blockedEntry) return null;
          return (
            <section aria-label="Blocked secret alert" className={`${CARD} flex items-center gap-2 px-3 py-2`}>
              <ShieldAlert aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-err" />
              <div className="min-w-0 flex-1">
                <p className="truncate text-[12px] font-medium">
                  Blocked {blockedEntry.secretKinds[0] ?? "secret"} from {blockedEntry.appName}
                </p>
              </div>
              <button type="button" onClick={() => openMain("apps")} className="shrink-0 text-[11.5px] font-medium text-info cursor-pointer hover:underline">Inspect</button>
            </section>
          );
        })()}
      </div>

      <form onSubmit={submitDraft} className={`${CARD} mx-3 mb-2 flex h-10 shrink-0 items-center gap-2 px-3 focus-within:outline-2 focus-within:outline-offset-1 focus-within:outline-[var(--focus-ring)]`}>
        <Lock aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-sec" />
        <label htmlFor="traypanel-ask" className="sr-only">Ask Cloak</label>
        <input id="traypanel-ask" value={draft} onChange={(e) => setDraft(e.target.value)} placeholder="Ask Cloak…" autoComplete="off"
          className="min-w-0 flex-1 bg-transparent text-[13px] text-ink outline-none placeholder:text-muted" />
        {draft.trim() ? (
          <button type="submit" aria-label="Open Draft in Chat" className="inline-flex h-[22px] w-[22px] shrink-0 items-center justify-center rounded-full text-ink cursor-pointer">
            <CircleArrowUp aria-hidden="true" className="h-[18px] w-[18px]" />
          </button>
        ) : <span aria-hidden="true" className="w-[22px] shrink-0 text-center text-[12px] text-muted">↵</span>}
      </form>

      <footer className="flex h-10 shrink-0 items-center gap-3 border-t border-hairline px-4 text-[12px]">
        <button type="button" onClick={() => openMain("tour")} className="font-medium text-sec cursor-pointer hover:text-ink">Tour</button>
        <button type="button" onClick={() => openMain("updates")} className="font-medium text-sec cursor-pointer hover:text-ink">Updates</button>
        {problem
          ? <p role="alert" title={problem} className="min-w-0 flex-1 truncate text-right text-[11.5px] text-err">{problem}</p>
          : <span className="flex-1 text-right text-[11px] tabular-nums text-muted">{version}</span>}
      </footer>
    </div>
  );
}
