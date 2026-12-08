import { useCallback, useEffect, useState, type ReactNode } from "react";
import { ArrowUpRight, BookOpen, CheckCircle2, Cpu, Download, FileCode2, FolderPlus, HardDrive, Hash, Link2, MemoryStick, Pause, Pin, Play, RefreshCw, Search, Server, ShieldAlert, Square, Trash2, X } from "lucide-react";
import {
  RESPONSE_EFFORT_META, formatRelativeTime, type AppStateSnapshot, type DiscoveredLocalServerDto,
  type EncryptedKvCacheStatusDto, type FreeMemory, type GgufCatalogSnapshotDto, type GgufModelStatusDto, type ManagedLlamaStatusDto,
  type ModelDownloadProgressEvent, type ModelUpdateInfoDto, type RagFolderDto, type RagHitDto, type RagIndexSize,
  type ResponseEffort, type RewordingModelDto, type UnfilteredAdapterDto, type UserModelOverridesReportDto,
} from "../types/cloak";
import { useTauriEvent } from "../lib/hooks";
import { cloakIpc, isTauriRuntime, pickFolderDialog, plural } from "../lib/ipc";
import { MODEL_CANDIDATES, candidateResources } from "../lib/modelCandidates";
import { ConfirmModal, Disclosure, Modal, SegmentedControl, StatusPill, Switch } from "../components/Controls";
import { AlertBanner, ConfirmActionBar, FormRow, ProgressBar, SectionCard, SubtlePanel, ToggleRow } from "../components/primitives";

const STANDARD_LOCAL_SERVERS = ["Ollama", "LM Studio", "llama-server", "Splash", "Jan"];
const ROLE_LABELS: Record<string, string> = { everyday: "Everyday", fastSmall: "Fast & small", codingTools: "Coding & tools", specialist: "Specialist" };
const GGUF_BADGE_LABELS: Record<string, string> = { vision: "Vision", audio: "Audio", embeddings: "Embeddings", decision: "Decision", speculative: "Speculative", moe: "MoE" };
const FREE_MEMORY_OPTIONS: Array<{ value: FreeMemory; label: string }> = [{ value: "twoMinutes", label: "2 min" }, { value: "fiveMinutes", label: "5 min" }, { value: "fifteenMinutes", label: "15 min" }, { value: "oneHour", label: "1 hour" }, { value: "never", label: "Never" }];
const extractHostPort = (u: string) => { try { return new URL(u).host; } catch { return u; } };
const formatFileSize = (b: number) => (b < 1e6 ? `${Math.round(b / 1e3)} KB` : b < 1e9 ? `${(b / 1e6).toFixed(1)} MB` : `${(b / 1e9).toFixed(1)} GB`);
export const formatBytesProgress = (d: number, t: number) => `${(d / 1024 ** 3).toFixed(1)} of ${(t / 1024 ** 3).toFixed(1)} GB`;
export const downloadWord = (phase: string | undefined) => (phase === "verifying" ? "Checking" : phase === "paused" ? "Paused" : "Downloading");

const ProgressBarRow = ({ label, word, bytes, total, paused }: { label: string; word: string; bytes: number; total: number; paused: boolean }) => (
  <div className="flex min-w-[240px] flex-1 items-center gap-3 text-[11.5px] tabular-nums text-sec">
    <ProgressBar percent={(bytes / Math.max(total, 1)) * 100} label={label} tone={paused ? "warn" : "ok"} className="flex-1" />
    <span className="shrink-0">{word} · {formatBytesProgress(bytes, total)}</span>
  </div>
);
const HfLink = ({ repo, label, className = "" }: { repo: string; label: string; className?: string }) => (
  <a href={`https://huggingface.co/${repo}`} target="_blank" rel="noreferrer" aria-label={label} className={`inline-flex items-center gap-0.5 text-sec underline-offset-2 hover:underline ${className}`}>Hugging Face<ArrowUpRight aria-hidden="true" className="h-3 w-3" /></a>
);
const PauseCancelBtns = ({ name, onPause, onCancel }: { name: string; onPause: () => void; onCancel: () => void }) => (
  <>
    <button type="button" aria-label={`Pause ${name}`} onClick={onPause} className="cloak-btn-secondary inline-flex items-center gap-1"><Pause aria-hidden="true" className="h-3 w-3" />Pause</button>
    <button type="button" aria-label={`Cancel ${name}`} onClick={onCancel} className="cloak-btn-secondary inline-flex items-center gap-1"><X aria-hidden="true" className="h-3.5 w-3.5" />Cancel</button>
  </>
);
const SettingRow = ({ title, subtitle, children }: { title: string; subtitle: string; children: ReactNode }) => (
  <div className="flex flex-wrap items-center justify-between gap-3">
    <div className="min-w-0 flex-1"><p className="text-[13px] font-medium">{title}</p><p className="mt-0.5 truncate text-[12px] text-sec">{subtitle}</p></div>
    <div className="w-[300px] max-w-full">{children}</div>
  </div>
);

export function LocalModelsView({ state, localServers, onRefreshServers, onStateUpdated, onAnnounce, embedded = false }: {
  state: AppStateSnapshot; localServers: DiscoveredLocalServerDto[];
  onRefreshServers: () => Promise<DiscoveredLocalServerDto[]>;
  onStateUpdated: (next: AppStateSnapshot) => void; onAnnounce: (msg: string) => void; embedded?: boolean;
}) {
  const [scanning, setScanning] = useState(false), [serverError, setServerError] = useState<string | null>(null), [selectingKey, setSelectingKey] = useState<string | null>(null), [lastScannedAt, setLastScannedAt] = useState<string | null>(null);
  const [disc, setDisc] = useState({ more: false, candidates: false, advanced: false });
  const [catalog, setCatalog] = useState<GgufCatalogSnapshotDto | null>(null), [catalogLoading, setCatalogLoading] = useState(true), [catalogError, setCatalogError] = useState<string | null>(null);
  const [managedLlama, setManagedLlama] = useState<ManagedLlamaStatusDto | null>(null), [llamaBusy, setLlamaBusy] = useState(false);
  const [downloadingId, setDownloadingId] = useState<string | null>(null), [downloadProgress, setDownloadProgress] = useState<Record<string, ModelDownloadProgressEvent>>({});
  const [deletingId, setDeletingId] = useState<string | null>(null), [cancelling, setCancelling] = useState<{ id: string; name: string } | null>(null), [adapterDownloading, setAdapterDownloading] = useState(false);
  const [rewording, setRewording] = useState<RewordingModelDto | null>(null), [rewordingBusy, setRewordingBusy] = useState(false), [rewordingError, setRewordingError] = useState<string | null>(null);
  const [recommendedIds, setRecommendedIds] = useState<string[]>([]), [pinnedIds, setPinnedIds] = useState<string[]>([]);
  const [userOverrides, setUserOverrides] = useState<UserModelOverridesReportDto | null>(null), [kvCache, setKvCache] = useState<EncryptedKvCacheStatusDto | null>(null), [kvBusy, setKvBusy] = useState(false);
  const [updates, setUpdates] = useState<Record<string, ModelUpdateInfoDto>>({}), [checkingUpdates, setCheckingUpdates] = useState(false), [updateMsg, setUpdateMsg] = useState<string | null>(null);

  const refreshCatalogAndRuntime = useCallback(async () => {
    try {
      const [enhanced, llama] = await Promise.all([cloakIpc.getLocalModelsEnhanced(), cloakIpc.getManagedLlamaStatus()]);
      setCatalog(enhanced.catalog); setManagedLlama(llama); setRecommendedIds(enhanced.recommendedModelIds ?? []);
      setPinnedIds(enhanced.pinnedModelIds ?? []); setUserOverrides(enhanced.userOverrides ?? null); setKvCache(enhanced.kvCache ?? null); setCatalogError(null);
    } catch (err) { setCatalogError(String(err)); } finally { setCatalogLoading(false); }
  }, []);
  const refreshRewording = useCallback(async () => { try { setRewording(await cloakIpc.getRewordingModel()); } catch (err) { setRewordingError(String(err)); } }, []);
  useEffect(() => {
    let active = true;
    void Promise.all([onRefreshServers(), refreshCatalogAndRuntime(), refreshRewording()])
      .then(() => { if (active) setLastScannedAt(new Date().toLocaleTimeString()); }).catch((err) => { if (active) setServerError(String(err)); });
    return () => { active = false; };
  }, [onRefreshServers, refreshCatalogAndRuntime, refreshRewording]);
  useTauriEvent(cloakIpc.onModelDownloadProgress, (ev) => {
    setDownloadProgress((p) => ({ ...p, [ev.modelId]: ev }));
    if (ev.phase !== "downloading" && ev.phase !== "verifying") { void refreshRewording(); void refreshCatalogAndRuntime(); }
  });

  const allModels = (catalog?.models ?? []).filter((m) => m.installed || m.isUserOverride || m.filename.toLowerCase().endsWith(".gguf"));
  const pinnedSet = new Set(pinnedIds), recSet = new Set(recommendedIds);
  const isPinned = (m: GgufModelStatusDto) => Boolean(m.pinned || pinnedSet.has(m.id));
  const pinnedModels = allModels.filter(isPinned), unpinnedModels = allModels.filter((m) => !isPinned(m));
  const hardwarePicks = unpinnedModels.filter((m) => Boolean(m.hardwareRecommended || recSet.has(m.id)));
  const hardwarePickIds = new Set(hardwarePicks.map((m) => m.id));
  const primaryModels = unpinnedModels.filter((m) => m.role !== "specialist" && !hardwarePickIds.has(m.id));
  const specialistModels = unpinnedModels.filter((m) => m.role === "specialist" && !hardwarePickIds.has(m.id));
  const canCheckUpdates = state.securityProfile === "privateCloud";

  const handleTogglePin = async (model: GgufModelStatusDto) => {
    try { const next = await cloakIpc.togglePinLocalModel(model.id); setPinnedIds(next); onAnnounce(`${next.includes(model.id) ? "Pinned" : "Unpinned"} ${model.name}`); await refreshCatalogAndRuntime(); }
    catch (err) { setCatalogError(String(err)); }
  };
  const handleCheckUpdates = async () => {
    if (!canCheckUpdates) return;
    setCheckingUpdates(true); setCatalogError(null); setUpdateMsg(null);
    try {
      const map: Record<string, ModelUpdateInfoDto> = {};
      for (const u of await cloakIpc.checkLocalModelUpdates()) { if (u.updateAvailable) map[u.modelId] = u; }
      setUpdates(map);
      const count = Object.keys(map).length, msg = count ? `${plural(count, "model update", "model updates")} available` : "All installed models match upstream SHA-256.";
      setUpdateMsg(msg); onAnnounce(msg);
    } catch (err) { setCatalogError(String(err)); } finally { setCheckingUpdates(false); }
  };
  const handleOpenOverrides = async () => { try { setUserOverrides(await cloakIpc.openUserModelOverrides()); onAnnounce("Opened models.user.toml"); } catch (err) { setCatalogError(String(err)); } };
  const handleShredKv = async () => {
    setKvBusy(true); setCatalogError(null);
    try { const res = await cloakIpc.shredKvCache(); setKvCache(res.status); onAnnounce(`Shredded ${plural(res.shreddedCount, "KV cache entry", "KV cache entries")}`); }
    catch (err) { setCatalogError(String(err)); } finally { setKvBusy(false); }
  };
  const handleToggleKvPersist = async (persistent: boolean) => {
    setKvBusy(true); setCatalogError(null);
    try { setKvCache(await cloakIpc.setKvCachePersistent(persistent)); onAnnounce(persistent ? "KV prefix cache switched to OS-sealed persistent mode" : "KV prefix cache switched to ephemeral mode"); }
    catch (err) { setCatalogError(String(err)); } finally { setKvBusy(false); }
  };
  const activeDownloadSet = new Set<string>(catalog?.activeDownloads ?? []);
  if (downloadingId) activeDownloadSet.add(downloadingId);
  for (const [id, ev] of Object.entries(downloadProgress)) {
    if (ev.phase === "downloading" || ev.phase === "verifying") activeDownloadSet.add(id);
    else if (["complete", "paused", "cancelled", "failed"].includes(ev.phase)) activeDownloadSet.delete(id);
  }
  const anyModelDownloading = allModels.some((m) => activeDownloadSet.has(m.id)), unfilteredModel = allModels.find((m) => m.unfiltered) ?? null;
  const builtInToStart = allModels.find((m) => m.recommended && m.installed) ?? allModels.find((m) => m.installed) ?? null, canUseBuiltIn = Boolean(managedLlama?.running) || builtInToStart !== null;
  const llamaStop = managedLlama?.stop ?? null, repairModel = llamaStop?.fix === "repair" && downloadingId !== llamaStop.modelId ? (allModels.find((m) => m.id === llamaStop.modelId) ?? null) : null;

  const handlePauseById = async (id: string, label: string, onErr: (e: string) => void) => { try { if (await cloakIpc.pauseGgufDownload(id)) onAnnounce(`Paused ${label}`); } catch (err) { onErr(String(err)); } };
  const handleDownloadModel = async (model: GgufModelStatusDto) => {
    setDownloadingId(model.id); setCatalogError(null);
    try { if ((await cloakIpc.downloadGgufModel(model.id)).installed) onAnnounce(`Downloaded and checked ${model.name}`); }
    catch (err) { setCatalogError(String(err)); } finally { setDownloadingId(null); await refreshCatalogAndRuntime(); }
  };
  const handleDownloadAdapter = async (model: GgufModelStatusDto) => {
    setAdapterDownloading(true); setCatalogError(null);
    try { if ((await cloakIpc.downloadUnfilteredAdapter(model.id)).installed) onAnnounce("Downloaded and checked the Unfiltered adapter"); }
    catch (err) { setCatalogError(String(err)); } finally { setAdapterDownloading(false); await refreshCatalogAndRuntime(); }
  };
  const handleStartLlama = async (model: GgufModelStatusDto) => {
    setLlamaBusy(true); setCatalogError(null);
    try { const st = await cloakIpc.startManagedLlama(model.id); setManagedLlama(st); onStateUpdated(await cloakIpc.getAppState()); await onRefreshServers(); onAnnounce(st.summary); }
    catch (err) { const st = await cloakIpc.getManagedLlamaStatus(); setManagedLlama(st); if (!st.stop) setCatalogError(String(err)); } finally { setLlamaBusy(false); }
  };
  const handleStopLlama = async () => {
    setLlamaBusy(true); setCatalogError(null);
    try { setManagedLlama(await cloakIpc.stopManagedLlama()); await onRefreshServers(); onAnnounce("Stopped the local model"); }
    catch (err) { setCatalogError(String(err)); } finally { setLlamaBusy(false); }
  };

  const renderUnfiltered = (model: GgufModelStatusDto, adapter: UnfilteredAdapterDto) => {
    const active = adapterDownloading || activeDownloadSet.has(adapter.id), prog = active ? downloadProgress[adapter.id] : undefined;
    const bytes = prog?.downloadedBytes ?? adapter.downloadedBytes, size = formatFileSize(adapter.totalBytes);
    const status = active ? `${downloadWord(prog?.phase)} · ${formatFileSize(bytes)} of ${size}` : adapter.installed ? `Adapter downloaded · ${size}` : adapter.downloadedBytes > 0 ? `Paused · ${formatFileSize(bytes)} of ${size}` : state.unfilteredLocal ? `Adapter needed · ${size}` : `${size} download`;
    return (
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="min-w-0 flex-1">
          <p className="text-[13px] font-medium">Unfiltered</p>
          <p className="mt-0.5 truncate text-[12px] text-sec">Removes refusals, about 1.5% less accurate. Applies from its next start.</p>
          <p className="mt-0.5 truncate text-[12px] tabular-nums text-sec">{status} · <HfLink repo={adapter.repo} label="View the Unfiltered adapter on Hugging Face" /></p>
        </div>
        <div className="flex w-[300px] max-w-full items-center justify-end gap-2">
          {active ? <button type="button" aria-label="Pause the Unfiltered adapter" onClick={() => void handlePauseById(adapter.id, "the Unfiltered adapter", setCatalogError)} className="cloak-btn-secondary inline-flex items-center gap-1"><Pause aria-hidden="true" className="h-3 w-3" />Pause</button>
            : state.unfilteredLocal && !adapter.installed && <button type="button" aria-label={`${adapter.downloadedBytes > 0 ? "Continue" : "Download"} the Unfiltered adapter`} onClick={() => void handleDownloadAdapter(model)} className="cloak-btn-secondary inline-flex items-center gap-1.5"><Download aria-hidden="true" className="h-3.5 w-3.5" />{adapter.downloadedBytes > 0 ? "Continue" : "Download"}</button>}
          <Switch label="Unfiltered" checked={state.unfilteredLocal} onChange={async (on) => { try { onStateUpdated(await cloakIpc.updateSettings({ unfilteredLocal: on })); } catch (err) { setCatalogError(String(err)); return; } if (on && !adapter.installed && !adapterDownloading) await handleDownloadAdapter(model); }} />
        </div>
      </div>
    );
  };

  const renderModelCard = (model: GgufModelStatusDto) => {
    const running = managedLlama?.running && managedLlama.modelId === model.id, selected = state.localServerUrl === null && state.defaultModel === model.name;
    const downloading = activeDownloadSet.has(model.id), deleting = deletingId === model.id, prog = downloading ? downloadProgress[model.id] : undefined;
    const paused = !model.installed && !downloading && model.downloadedBytes > 0, bytes = prog?.downloadedBytes ?? model.downloadedBytes, word = downloadWord(paused ? "paused" : prog?.phase);
    const pinned = isPinned(model), update = updates[model.id], ggufBadges = (model.ggufCapabilities ?? []).filter((c) => c in GGUF_BADGE_LABELS);
    const deleteModel = async () => {
      setDeletingId(model.id); setCatalogError(null);
      try { await cloakIpc.deleteGgufModel(model.id); setDownloadProgress((p) => { const n = { ...p }; delete n[model.id]; return n; }); await refreshCatalogAndRuntime(); onAnnounce(`Deleted ${model.name} from this PC`); }
      catch (err) { setCatalogError(String(err)); } finally { setDeletingId(null); }
    };
    return (
      <div key={model.id} className={`rounded-[8px] p-3.5 space-y-2.5 border ${running || selected ? "bg-subtle border-strong" : "bg-card border-hairline"}`}>
        <div className="flex flex-wrap items-start justify-between gap-3">
          <div className="min-w-0 flex-1 space-y-1">
            <div className="flex flex-wrap items-center gap-2">
              <span className="text-[11px] font-semibold uppercase tracking-[0.05em] text-muted">{ROLE_LABELS[model.role] ?? model.role}</span>
              <span className="text-[13.5px] font-semibold">{model.name}</span>
              {(model.recommended || model.hardwareRecommended || recSet.has(model.id)) && <StatusPill tone="green">Recommended</StatusPill>}
              {model.isUserOverride && <StatusPill tone="neutral">models.user.toml</StatusPill>}
              {update?.updateAvailable && <StatusPill tone="amber">Update available · {formatFileSize(update.deltaBytes)}</StatusPill>}
              {catalog?.memoryGb != null && catalog.memoryGb < model.needsMemoryGb && <span className="inline-flex" title="Needs more memory than this PC has"><StatusPill tone="amber">Needs {model.needsMemoryGb} GB RAM</StatusPill></span>}
              {running && <StatusPill tone="green" icon={<CheckCircle2 aria-hidden="true" className="h-3 w-3" />}>Serving</StatusPill>}
              {!running && model.installed && <StatusPill tone="neutral">Installed</StatusPill>}
            </div>
            <p className="text-[12px] text-sec">{model.quant}{model.sha256Prefix ? ` · sha256:${model.sha256Prefix}` : ""}{!model.isUserOverride && <> · <HfLink repo={model.repo} label={`View ${model.name} on Hugging Face`} /></>}</p>
          </div>
          <div className="flex shrink-0 flex-wrap items-center gap-1.5">
            <button type="button" aria-label={`${pinned ? "Unpin" : "Pin"} ${model.name}`} title={pinned ? "Unpin favorite" : "Pin to top"} onClick={() => void handleTogglePin(model)} className={`cloak-btn-secondary inline-flex items-center gap-1 ${pinned ? "border-strong text-ink" : ""}`}><Pin aria-hidden="true" className="h-3 w-3" />{pinned ? "Pinned" : "Pin"}</button>
            {model.installed ? (
              <>
                {running ? <button type="button" disabled={llamaBusy} onClick={() => void handleStopLlama()} className="cloak-btn-secondary inline-flex items-center gap-1"><Square aria-hidden="true" className="h-3 w-3" />Stop</button>
                  : <button type="button" aria-label={`Start ${model.name}`} disabled={llamaBusy || !catalog?.llamaServerAvailable || !model.filename.toLowerCase().endsWith(".gguf")} title={catalog?.llamaServerAvailable ? "Run this model on this PC" : "Engine unavailable"} onClick={() => void handleStartLlama(model)} className="cloak-btn-primary inline-flex items-center gap-1"><Play aria-hidden="true" className="h-3 w-3" />Start model</button>}
                <button type="button" disabled={deleting || running} aria-label={`Delete ${model.name}`} title={running ? "Stop the model before deleting it" : "Delete from this PC"} onClick={() => void deleteModel()} className="cloak-btn-secondary inline-flex items-center gap-1"><Trash2 aria-hidden="true" className="h-3.5 w-3.5" />{deleting ? "Deleting…" : "Delete"}</button>
              </>
            ) : downloading ? <PauseCancelBtns name={model.name} onPause={() => void handlePauseById(model.id, model.name, setCatalogError)} onCancel={() => setCancelling(model)} /> : (
              <>
                <button type="button" aria-label={`${paused ? "Continue" : "Download"} ${model.name}`} disabled={anyModelDownloading} onClick={() => void handleDownloadModel(model)} className="cloak-btn-primary inline-flex items-center gap-1.5"><Download aria-hidden="true" className="h-3.5 w-3.5" />{paused ? "Continue" : "Download"}</button>
                {paused && <button type="button" disabled={deleting} aria-label={`Delete ${model.name}`} onClick={() => void deleteModel()} className="cloak-btn-secondary inline-flex items-center gap-1"><Trash2 aria-hidden="true" className="h-3.5 w-3.5" />{deleting ? "Deleting…" : "Delete"}</button>}
              </>
            )}
          </div>
        </div>
        <div className="flex flex-wrap items-center justify-between gap-2 pt-0.5 text-[11.5px]">
          {downloading || paused ? <ProgressBarRow label={`${word} ${model.name}`} word={word} bytes={bytes} total={model.totalBytes} paused={paused} /> : (
            <div className="flex flex-wrap items-center gap-4 tabular-nums text-sec">
              <span className="inline-flex items-center gap-1"><HardDrive aria-hidden="true" className="h-3.5 w-3.5" />Download: <strong>{model.downloadGb.toFixed(1)} GB</strong></span>
              <span>Memory: <strong>{model.workingMemoryGb.toFixed(1)} GB</strong></span><span>Tested context: <strong>{model.testedContext}</strong></span>
            </div>
          )}
          <div className="flex flex-wrap gap-1.5">
            {ggufBadges.map((cap) => <span key={`gguf-${cap}`} className={`rounded-full px-2 py-0.5 text-[11px] font-medium ${cap === "vision" || cap === "audio" ? "bg-ok-bg text-ok" : "bg-subtle border border-hairline text-ink"}`}>{GGUF_BADGE_LABELS[cap]}</span>)}
            {model.hasVisionMmproj && !ggufBadges.includes("vision") && <span className="rounded-full bg-ok-bg px-2 py-0.5 text-[11px] font-medium text-ok">Vision</span>}
            {model.capabilities.map((cap) => <span key={cap} className="rounded-full bg-hover px-2 py-0.5 text-[11px] font-medium text-sec">{cap}</span>)}
          </div>
        </div>
      </div>
    );
  };

  return (
    <div className={embedded ? "space-y-5" : "mx-auto max-w-[860px] space-y-5 pb-8"}>
      {!embedded && <header className="space-y-1"><h1 className="text-[22px] font-semibold tracking-tight">Local Models</h1></header>}
      <SectionCard headingId="gguf-catalog-heading" title="Built-in Models" className="p-5 space-y-4" actions={<>
        <StatusPill tone="green" icon={<Cpu aria-hidden="true" className="h-3 w-3" />}>{catalog?.gpuBackend ?? "Detecting GPU…"}</StatusPill>
        {catalog?.memoryGb != null && <StatusPill tone="neutral" icon={<MemoryStick aria-hidden="true" className="h-3 w-3" />}>{catalog.memoryGb} GB RAM</StatusPill>}
        <StatusPill tone={catalog?.llamaServerAvailable ? "green" : "amber"}>{catalog?.llamaServerAvailable ? "Engine ready" : "Engine unavailable"}</StatusPill>
        <button type="button" disabled={!canCheckUpdates || checkingUpdates} title={canCheckUpdates ? "Check Hugging Face blob SHA-256 for updates" : "Blocked in LocalOnly / zkAPI-only security profile"} onClick={() => void handleCheckUpdates()} className="cloak-btn-secondary inline-flex items-center gap-1">
          <RefreshCw aria-hidden="true" className={`h-3 w-3 ${checkingUpdates ? "animate-spin" : ""}`} />{checkingUpdates ? "Checking…" : "Check Updates"}
        </button>
      </>}>
        {managedLlama && (
          <div className="cloak-subtle flex min-h-[54px] items-center justify-between gap-3 px-3.5 py-2.5 text-[12.5px]">
            <div className="flex items-center gap-2 min-w-0">
              <span aria-hidden="true" className={`h-2 w-2 shrink-0 rounded-full ${llamaStop ? "bg-warn" : managedLlama.running ? "bg-ok" : "bg-muted"}`} />
              {llamaStop ? <p className="min-w-0 leading-4 line-clamp-2" title={`${llamaStop.title} ${llamaStop.remedy}`}><span className="font-medium">{llamaStop.title}</span> <span className="text-sec">{llamaStop.remedy}</span></p> : <span className="truncate">{managedLlama.summary}</span>}
            </div>
            <div className="flex shrink-0 items-center gap-2">
              {repairModel && (<><button type="button" onClick={() => void cloakIpc.showGgufModel(repairModel.id).catch((e) => setCatalogError(String(e)))} className="cloak-btn-secondary shrink-0">Show in File Explorer</button><button type="button" disabled={downloadingId !== null} onClick={() => void handleDownloadModel(repairModel)} className="cloak-btn-primary shrink-0">Repair Model</button></>)}
              {managedLlama.running && <button type="button" disabled={llamaBusy} onClick={() => void handleStopLlama()} className="cloak-btn-secondary inline-flex shrink-0 items-center gap-1"><Square aria-hidden="true" className="h-3 w-3" />Stop Model</button>}
            </div>
          </div>
        )}
        <SettingRow title="Thinking Depth" subtitle={RESPONSE_EFFORT_META[state.responseEffort].detail}>
          <SegmentedControl<ResponseEffort> ariaLabel="Thinking depth" value={state.responseEffort} onChange={(next) => void cloakIpc.updateSettings({ responseEffort: next }).then(onStateUpdated, (e) => setCatalogError(String(e)))} options={(Object.keys(RESPONSE_EFFORT_META) as ResponseEffort[]).map((value) => ({ value, label: RESPONSE_EFFORT_META[value].title }))} />
        </SettingRow>
        <SettingRow title="Free Memory" subtitle="Unloads the model after idle time. Applies from its next start.">
          <SegmentedControl<FreeMemory> ariaLabel="Free memory" value={state.freeMemory} onChange={(next) => void cloakIpc.updateSettings({ freeMemory: next }).then(onStateUpdated, (e) => setCatalogError(String(e)))} options={FREE_MEMORY_OPTIONS} />
        </SettingRow>
        {unfilteredModel?.unfiltered && renderUnfiltered(unfilteredModel, unfilteredModel.unfiltered)}
        {catalogError && <p role="alert" className="text-[12.5px] text-err">{catalogError}</p>}
        {!canCheckUpdates && <p className="text-[11.5px] text-muted">Model update checks are disabled under {state.securityProfile === "localOnly" ? "LocalOnly" : "zkAPI only"} profile.</p>}
        {updateMsg && <p className="text-[12px] text-sec">{updateMsg}</p>}
        {catalogLoading ? <div className="space-y-2.5" aria-busy="true">{[1, 2, 3].map((k) => <div key={k} className="cloak-subtle h-[88px]" />)}</div> : (
          <>
            {pinnedModels.length > 0 && <div className="space-y-2.5"><p className="text-[11.5px] font-semibold uppercase tracking-[0.05em] text-muted">Pinned Favorites</p>{pinnedModels.map(renderModelCard)}<hr className="border-hairline" /></div>}
            {hardwarePicks.length > 0 && <div className="space-y-2.5"><p className="text-[11.5px] font-semibold uppercase tracking-[0.05em] text-muted">Recommended for This PC ({hardwarePicks.length})</p>{hardwarePicks.map(renderModelCard)}</div>}
            {primaryModels.length > 0 && <div className="space-y-2.5">{primaryModels.map(renderModelCard)}</div>}
            {specialistModels.length > 0 && <Disclosure title="More models" subtitle={`${specialistModels.length} models`} open={disc.more} onToggle={() => setDisc((p) => ({ ...p, more: !p.more }))}><div className="space-y-2.5">{specialistModels.map(renderModelCard)}</div></Disclosure>}
            <Disclosure title="Advanced · Overrides & Encrypted KV Cache" subtitle={userOverrides?.diagnostics.length ? `${userOverrides.diagnostics.length} diagnostic` : "models.user.toml · XChaCha20 KV"} open={disc.advanced} onToggle={() => setDisc((p) => ({ ...p, advanced: !p.advanced }))}>
              <div className="space-y-3.5">
                <SubtlePanel className="space-y-2.5">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <div className="min-w-0"><p className="text-[13px] font-medium">Custom Model Overrides (<code className="font-mono-cloak">models.user.toml</code>)</p><p className="text-[11.5px] text-sec">Register local GGUFs (e.g. RedCat/ARTEX), draft models, context overrides, and MoE offload ratios.</p></div>
                    <div className="flex items-center gap-1.5"><button type="button" onClick={() => void refreshCatalogAndRuntime()} className="cloak-btn-secondary">Reload</button><button type="button" onClick={() => void handleOpenOverrides()} className="cloak-btn-primary inline-flex items-center gap-1.5"><FileCode2 aria-hidden="true" className="h-3.5 w-3.5" />Edit models.user.toml</button></div>
                  </div>
                  {userOverrides?.path && <p className="font-mono-cloak truncate text-[11px] text-muted">{userOverrides.path} · {plural(userOverrides.overrides.length, "override", "overrides")}</p>}
                  {(userOverrides?.diagnostics.length ?? 0) > 0 && (
                    <AlertBanner tone={userOverrides!.diagnostics.some((d) => d.severity === "error") ? "err" : "warn"} title="models.user.toml diagnostics" icon={<ShieldAlert aria-hidden="true" className="h-4 w-4" />}>
                      <ul className="space-y-0.5 font-mono-cloak text-[11px]">{userOverrides!.diagnostics.map((d, i) => <li key={`${d.line}-${d.key}-${i}`}>L{d.line} [{d.severity}] {d.key}: {d.message}</li>)}</ul>
                    </AlertBanner>
                  )}
                </SubtlePanel>
                {kvCache && (
                  <SubtlePanel className="space-y-2.5">
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <div className="min-w-0"><p className="text-[13px] font-medium">Encrypted KV Prefix Cache (XChaCha20-Poly1305)</p><p className="text-[11.5px] tabular-nums text-sec">Mode: <strong>{kvCache.mode === "sealed" ? "OS-sealed persistent" : "Ephemeral session key"}</strong> · {plural(kvCache.entryCount, "prefix", "prefixes")} · {formatFileSize(kvCache.usedBytes)} / {formatFileSize(kvCache.maxBytes)}</p></div>
                      <button type="button" disabled={kvBusy} onClick={() => void handleShredKv()} className="cloak-btn-secondary inline-flex items-center gap-1"><Trash2 aria-hidden="true" className="h-3.5 w-3.5" />{kvBusy ? "Shredding…" : "Shred Now"}</button>
                    </div>
                    <ToggleRow title="Persist encrypted KV cache across restarts" description="Default is ephemeral (wiped on quit, chat delete, or Emergency Local Lock). Turning this on seals the cache key in your OS vault." checked={kvCache.mode === "sealed"} disabled={kvBusy} onChange={(on) => void handleToggleKvPersist(on)} bordered />
                  </SubtlePanel>
                )}
              </div>
            </Disclosure>
            <Disclosure title="Candidates" subtitle={`${MODEL_CANDIDATES.length} models`} open={disc.candidates} onToggle={() => setDisc((p) => ({ ...p, candidates: !p.candidates }))}>
              <ul className="space-y-3">
                {MODEL_CANDIDATES.map((m) => {
                  const fits = catalog?.memoryGb == null || catalog.memoryGb >= m.needsMemoryGb;
                  return (
                    <li key={m.id} className={`space-y-0.5 ${fits ? "" : "opacity-78"}`}>
                      <div className="flex flex-wrap items-center gap-1.5"><span className="text-[13px] font-medium">{m.name}</span><StatusPill tone={m.experimental ? "amber" : "neutral"}>{m.experimental ? "Experimental" : "Eval candidate"}</StatusPill>{!fits && <StatusPill tone="amber">Needs ≥{m.needsMemoryGb} GB</StatusPill>}<HfLink repo={m.repo} label={`View ${m.repo} on Hugging Face`} className="ml-auto text-[12px]" /></div>
                      <p className="text-[12px] tabular-nums text-sec">{m.role} · {candidateResources(m)} · {m.engine}</p><p className="text-[12px] text-muted">{m.evidence}</p>
                    </li>
                  );
                })}
              </ul>
              <p className="text-[12px] text-sec">Candidates are checked for task completion, speed, peak memory, loops and cancelling before they join Built-in Models. Cloak does not download or run them yet.</p>
            </Disclosure>
          </>
        )}
        {catalog?.modelsDir && <p className="font-mono-cloak text-[11px] truncate text-muted">Models folder: {catalog.modelsDir}</p>}
      </SectionCard>

      <SectionCard headingId="rewriter-heading" title="Prompt Rewriter" className="p-5 space-y-4">
        {rewording && (() => {
          const underWay = rewordingBusy || rewording.state === "downloading", prog = underWay ? downloadProgress[rewording.id] : undefined;
          const paused = rewording.state === "notInstalled" && !underWay && rewording.downloadedBytes > 0, bytes = prog?.downloadedBytes ?? rewording.downloadedBytes, word = downloadWord(paused ? "paused" : prog?.phase);
          return (
            <div className="rounded-[8px] border border-hairline bg-card p-3.5 space-y-2.5">
              <div className="flex flex-wrap items-start justify-between gap-3">
                <div className="min-w-0 flex-1 space-y-1">
                  <div className="flex flex-wrap items-center gap-2"><span className="text-[13.5px] font-semibold">{rewording.name}</span>{rewording.state === "installed" && <StatusPill tone="neutral">Installed</StatusPill>}</div>
                  {rewording.blocked && <p className="text-[12px] text-sec">{rewording.blocked}</p>}
                </div>
                <div className="flex shrink-0 flex-wrap items-center gap-1.5">
                  {underWay ? <PauseCancelBtns name={rewording.name} onPause={() => void handlePauseById(rewording.id, rewording.name, setRewordingError)} onCancel={() => setCancelling(rewording)} />
                    : rewording.state === "notInstalled" && <button type="button" aria-label={`${paused ? "Continue" : "Download"} ${rewording.name}`} disabled={rewording.blocked !== null} className="cloak-btn-primary inline-flex items-center gap-1.5" onClick={async () => { setRewordingBusy(true); setRewordingError(null); try { const res = await cloakIpc.downloadRewordingModel(); setRewording(res); if (res.state === "installed") onAnnounce(`Downloaded and checked ${rewording.name}`); } catch (err) { setRewordingError(String(err)); await refreshRewording(); } finally { setRewordingBusy(false); } }}><Download aria-hidden="true" className="h-3.5 w-3.5" />{paused ? "Continue" : "Download"}</button>}
                </div>
              </div>
              {underWay || paused ? <ProgressBarRow label={`${word} ${rewording.name}`} word={word} bytes={bytes} total={rewording.totalBytes} paused={paused} />
                : <div className="flex flex-wrap items-center gap-4 pt-0.5 text-[11.5px] tabular-nums text-sec"><span className="inline-flex items-center gap-1"><HardDrive aria-hidden="true" className="h-3.5 w-3.5" />Download: <strong>{formatFileSize(rewording.totalBytes)}</strong></span><span>Memory: <strong>{rewording.needsMemoryGb} GB</strong></span></div>}
            </div>
          );
        })()}
        {rewordingError && <p role="alert" className="text-[12.5px] text-err">{rewordingError}</p>}
        <p className="text-[12px] text-sec">Rewords your messages on this PC before they go to zkAPI, Boundless or Venice. Not used for Local AI chats.</p>
      </SectionCard>

      <SectionCard headingId="loopback-heading" title="Local Servers" className="p-5 space-y-4" actions={<>
        {state.localServerUrl !== null && (<>
          {!canUseBuiltIn && <span className="text-[12px] text-muted">Download a model first</span>}
          <button type="button" disabled={!canUseBuiltIn || selectingKey === "builtin" || llamaBusy} className="cloak-btn-secondary" onClick={async () => {
            setSelectingKey("builtin"); setServerError(null);
            try {
              if (managedLlama?.running && managedLlama.modelName) { onStateUpdated(await cloakIpc.setLocalServer(null, managedLlama.modelName)); onAnnounce(`Using built-in model ${managedLlama.modelName}`); }
              else if (builtInToStart) { setManagedLlama(await cloakIpc.startManagedLlama(builtInToStart.id)); onStateUpdated(await cloakIpc.getAppState()); onAnnounce(`Using built-in model ${builtInToStart.name}`); }
              await onRefreshServers();
            } catch (err) { const st = await cloakIpc.getManagedLlamaStatus(); setManagedLlama(st); if (!st.stop) setServerError(String(err)); } finally { setSelectingKey(null); }
          }}>Use Built-in</button>
        </>)}
        <button type="button" disabled={scanning} className="cloak-btn-secondary inline-flex items-center gap-1.5" onClick={async () => {
          setScanning(true); setServerError(null);
          try { const found = await onRefreshServers(); setLastScannedAt(new Date().toLocaleTimeString()); onAnnounce(found.length ? `Found ${plural(found.length, "local AI server", "local AI servers")}` : "No local AI servers found"); }
          catch (err) { setServerError(String(err)); } finally { setScanning(false); }
        }}><RefreshCw aria-hidden="true" className={`h-3.5 w-3.5 ${scanning ? "animate-spin" : ""}`} />{scanning ? "Scanning…" : "Rescan"}</button>
      </>}>
        <p className="text-[12px] text-sec">Looks only on this PC, never your network or the internet. {lastScannedAt ? `Last scanned at ${lastScannedAt}.` : ""}</p>
        {serverError && <p role="alert" className="text-[12.5px] text-err">{serverError}</p>}
        {localServers.length === 0 ? (
          <SubtlePanel className="p-4 space-y-2.5">
            <p className="text-[13px] font-medium">No local AI server found yet.</p>
            <p className="text-[12px] text-sec">Start one of these apps, then click <strong>Rescan</strong> to use its models in Chat and Connected Apps for $0:</p>
            <div className="flex flex-wrap gap-2 pt-0.5">{STANDARD_LOCAL_SERVERS.map((n) => <span key={n} className="inline-flex items-center rounded-[6px] border border-hairline bg-card px-2.5 py-1 text-[11.5px] font-medium">{n}</span>)}</div>
          </SubtlePanel>
        ) : (
          <div className="space-y-2.5">
            {localServers.map((srv) => (
              <div key={`${srv.kind}-${srv.baseUrl}`} className={`rounded-[8px] border p-3.5 space-y-2.5 ${srv.active ? "bg-subtle border-strong" : "bg-card border-hairline"}`}>
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="flex flex-wrap items-center gap-2"><Server aria-hidden="true" className="h-4 w-4 shrink-0 text-sec" /><span className="text-[13.5px] font-semibold">{srv.kind}</span><StatusPill tone="green" icon={<CheckCircle2 aria-hidden="true" className="h-3 w-3" />}>{srv.active ? "Active" : "Live"}</StatusPill>{srv.executionLocality !== "verifiedOnDevice" && <StatusPill tone="amber">External API · locality unverified</StatusPill>}<code className="font-mono-cloak tabular-nums rounded-[5px] border border-hairline bg-subtle px-2 py-0.5 text-[11.5px] text-sec">{extractHostPort(srv.baseUrl)}</code></div>
                  <span className="tabular-nums text-[11.5px] text-muted">{plural(srv.models.length, "model", "models")}</span>
                </div>
                {srv.localityNote && <p className="text-[11.5px] text-sec">{srv.localityNote}</p>}
                {srv.models.length === 0 ? <p className="text-[12px] text-muted">This server has no models loaded yet.</p> : (
                  <div className="flex flex-wrap gap-2">
                    {srv.models.map((model) => {
                      const active = srv.active && state.defaultModel === model, busy = selectingKey === `${srv.baseUrl}::${model}`;
                      return (
                        <div key={model} className={`inline-flex items-center gap-2 rounded-[7px] border bg-card pl-2.5 pr-1.5 py-1 text-[12px] ${active ? "border-ok-border" : "border-hairline"}`}>
                          <code className="font-mono-cloak">{model}</code>
                          <button type="button" disabled={active || busy} className={`${active ? "cloak-btn-secondary" : "cloak-btn-primary"} py-0.5 px-2 text-[11px]`} onClick={async () => {
                            setSelectingKey(`${srv.baseUrl}::${model}`); setServerError(null);
                            try { onStateUpdated(await cloakIpc.setLocalServer(srv.baseUrl, model)); await onRefreshServers(); onAnnounce(`Switched Local AI to ${model} on ${extractHostPort(srv.baseUrl)}`); }
                            catch (err) { setServerError(String(err)); } finally { setSelectingKey(null); }
                          }}>{active ? "In use" : busy ? "Switching…" : "Use model"}</button>
                        </div>
                      );
                    })}
                  </div>
                )}
              </div>
            ))}
          </div>
        )}
      </SectionCard>

      <ConfirmModal open={cancelling !== null} title="Cancel download?" confirmLabel="Cancel Download" cancelLabel="Keep Downloading" danger body="What has downloaded so far is deleted from this PC." onClose={() => setCancelling(null)}
        onConfirm={async () => { const m = cancelling; setCancelling(null); if (!m) return; try { if (await cloakIpc.cancelGgufDownload(m.id)) onAnnounce(`Cancelled ${m.name}`); } catch (err) { setCatalogError(String(err)); } }} />
    </div>
  );
}

/** Approved Local Folders (RAG) manager, hosted inside Local -> Offline Packs -> Local Access. */
export function LocalFoldersSection({ platform, ragFolders, onRefreshRag, onAnnounce }: {
  platform: AppStateSnapshot["platform"]; ragFolders: RagFolderDto[];
  onRefreshRag: () => Promise<RagFolderDto[]>; onAnnounce: (msg: string) => void;
}) {
  const [addingFolder, setAddingFolder] = useState(false), [showManualFolderModal, setShowManualFolderModal] = useState(false), [manualFolderPath, setManualFolderPath] = useState(""), [ragError, setRagError] = useState<string | null>(null);
  const [reindexingId, setReindexingId] = useState<string | null>(null), [ragSize, setRagSize] = useState<RagIndexSize | null>(null), [clearingIndex, setClearingIndex] = useState(false);
  const [searchQuery, setSearchQuery] = useState(""), [searching, setSearching] = useState(false), [searchHits, setSearchHits] = useState<RagHitDto[] | null>(null);

  useEffect(() => { void cloakIpc.getRagIndexSize().then(setRagSize, (err) => setRagError(String(err))); }, [ragFolders]);

  const addFolderByPath = async (folderPath: string) => {
    const trimmed = folderPath.trim(); if (!trimmed) return setRagError("Enter a valid folder path on this PC.");
    setAddingFolder(true); setRagError(null);
    try { const added = await cloakIpc.addRagFolder(trimmed); await onRefreshRag(); setManualFolderPath(""); setShowManualFolderModal(false); onAnnounce(`Indexed ${added.name} (${added.fileCount} files, ${added.chunkCount} passages)`); }
    catch (err) { setRagError(String(err)); } finally { setAddingFolder(false); }
  };

  return (
    <>
      <SectionCard headingId="rag-heading" title="Local Folders" className="p-5 space-y-4" actions={<>
        <button type="button" onClick={() => { setRagError(null); setShowManualFolderModal(true); }} className="cloak-btn-secondary">Enter path…</button>
        <button type="button" disabled={addingFolder} className="cloak-btn-primary inline-flex items-center gap-1.5" onClick={async () => {
          setRagError(null); if (!isTauriRuntime()) return setShowManualFolderModal(true);
          try { const picked = await pickFolderDialog(); if (picked) await addFolderByPath(picked); } catch (err) { setRagError(String(err)); }
        }}><FolderPlus aria-hidden="true" className="h-3.5 w-3.5" />{addingFolder ? "Indexing…" : "Add folder…"}</button>
      </>}>
        <p className="text-[12.5px] text-sec">Indexes Markdown and plain-text notes, with their tags and links. Skips <code className="font-mono-cloak">.env</code> files, keys, <code className="font-mono-cloak">.git</code> and <code className="font-mono-cloak">.obsidian</code>. Your files never leave this PC.</p>
        {ragError && <p role="alert" className="text-[12.5px] text-err">{ragError}</p>}
        {ragFolders.length === 0 ? <SubtlePanel className="p-4 text-[12.5px] text-sec">No folders yet. Click <strong>Add folder…</strong> so Local Chat can answer from your notes and cite the exact lines.</SubtlePanel> : (
          <div className="cloak-subtle divide-y divide-hairline">
            {ragFolders.map((f) => {
              const busy = reindexingId === f.id;
              return (
                <div key={f.id} className="p-3.5 space-y-2">
                  <div className="flex flex-wrap items-start justify-between gap-2">
                    <div className="min-w-0 flex-1 space-y-0.5">
                      <div className="flex flex-wrap items-center gap-2"><BookOpen aria-hidden="true" className="h-4 w-4 shrink-0 text-sec" /><span className="text-[13.5px] font-semibold">{f.name}</span>{f.watching && <StatusPill tone="green" icon={<CheckCircle2 aria-hidden="true" className="h-3 w-3" />}>Watching</StatusPill>}</div>
                      <p className="font-mono-cloak truncate text-[11.5px] text-muted" title={f.path}>{f.path}</p>
                    </div>
                    <div className="flex shrink-0 items-center gap-1.5">
                      <button type="button" disabled={busy} className="cloak-btn-secondary inline-flex items-center gap-1" onClick={async () => { setReindexingId(f.id); setRagError(null); try { const u = await cloakIpc.reindexRagFolder(f.id); await onRefreshRag(); onAnnounce(`Reindexed ${u.name} (${u.chunkCount} passages)`); } catch (err) { setRagError(String(err)); } finally { setReindexingId(null); } }}><RefreshCw aria-hidden="true" className={`h-3.5 w-3.5 ${busy ? "animate-spin" : ""}`} />{busy ? "Reindexing…" : "Reindex"}</button>
                      <button type="button" aria-label={`Remove ${f.name}`} className="cloak-btn-secondary inline-flex items-center gap-1" onClick={async () => { setRagError(null); try { await cloakIpc.removeRagFolder(f.id); await onRefreshRag(); setSearchHits(null); onAnnounce(`Removed ${f.name} from local index`); } catch (err) { setRagError(String(err)); } }}><Trash2 aria-hidden="true" className="h-3.5 w-3.5" />Remove</button>
                    </div>
                  </div>
                  <div className="flex flex-wrap items-center gap-3.5 text-[11.5px] tabular-nums text-sec">
                    <span><strong>{f.fileCount}</strong> files</span><span><strong>{f.chunkCount}</strong> passages</span>
                    <span className="inline-flex items-center gap-1"><Hash aria-hidden="true" className="h-3 w-3" /><strong>{f.tagCount}</strong> tags</span>
                    <span className="inline-flex items-center gap-1"><Link2 aria-hidden="true" className="h-3 w-3" /><strong>{f.wikilinkCount}</strong> links</span>
                    {f.lastIndexedAt && <span className="text-muted">Indexed {formatRelativeTime(f.lastIndexedAt)}</span>}
                  </div>
                </div>
              );
            })}
          </div>
        )}
        {(ragFolders.length > 0 || (ragSize?.chunkCount ?? 0) > 0) && (
          <div className="flex flex-wrap items-center justify-between gap-2">
            <p className="text-[12px] tabular-nums text-sec">Index: {ragSize ? <><strong>{ragSize.fileCount}</strong> files · <strong>{ragSize.chunkCount}</strong> passages · <strong>{formatFileSize(ragSize.bytes)}</strong></> : "…"}</p>
            <button type="button" disabled={clearingIndex || !ragSize || ragSize.chunkCount === 0} className="cloak-btn-secondary inline-flex items-center gap-1" onClick={async () => { setClearingIndex(true); setRagError(null); try { setRagSize(await cloakIpc.clearRagIndex()); await onRefreshRag(); setSearchHits(null); onAnnounce("Cleared the folder index"); } catch (err) { setRagError(String(err)); } finally { setClearingIndex(false); } }}><Trash2 aria-hidden="true" className="h-3.5 w-3.5" />{clearingIndex ? "Clearing…" : "Clear Index"}</button>
          </div>
        )}
        <div className="space-y-3 border-t border-hairline pt-3">
          <form className="space-y-1.5" onSubmit={async (e) => { e.preventDefault(); const q = searchQuery.trim(); if (!q) return setSearchHits(null); setSearching(true); setRagError(null); try { setSearchHits(await cloakIpc.searchRag(q, 6)); } catch (err) { setRagError(String(err)); } finally { setSearching(false); } }}>
            <label htmlFor="rag-search-input" className="text-[12.5px] font-semibold block">Search notes</label>
            <div className="flex gap-2">
              <input id="rag-search-input" type="search" value={searchQuery} onChange={(e) => setSearchQuery(e.target.value)} disabled={!ragFolders.length} placeholder={ragFolders.length ? "Search words, #tags or [[links]]…" : "Add a folder to search it…"} className="cloak-input flex-1" />
              <button type="submit" disabled={searching || !ragFolders.length || !searchQuery.trim()} className="cloak-btn-secondary inline-flex items-center gap-1.5"><Search aria-hidden="true" className="h-3.5 w-3.5" />{searching ? "Searching…" : "Search"}</button>
            </div>
          </form>
          {searchHits !== null && (
            <div className="space-y-2">
              {searchHits.length === 0 ? <p className="text-[12px] text-muted">No matches for &ldquo;{searchQuery}&rdquo;.</p> : searchHits.map((hit, idx) => (
                <article key={`${hit.folderId}-${hit.relativePath}-${hit.citation}-${idx}`} className="cloak-subtle p-3 space-y-1.5">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <div className="flex flex-wrap items-center gap-2 min-w-0"><code className="font-mono-cloak text-[11.5px] font-semibold truncate text-ink">{hit.relativePath}#{hit.citation}</code>{hit.title && <span className="text-[11.5px] text-sec">· {hit.title}</span>}</div>
                    <span className="tabular-nums text-[11px] text-muted">Score {hit.score.toFixed(2)}</span>
                  </div>
                  <p className="text-[12.5px] leading-relaxed text-sec">{hit.snippet}</p>
                  {(hit.tags.length > 0 || hit.wikilinks.length > 0) && <div className="flex flex-wrap gap-1.5 pt-0.5">{hit.tags.map((t) => <span key={`tag-${t}`} className="rounded-full bg-ok-bg px-2 py-0.5 text-[11px] font-medium text-ok">#{t}</span>)}{hit.wikilinks.map((l) => <span key={`wl-${l}`} className="rounded-full bg-hover px-2 py-0.5 text-[11px] text-sec">[[{l}]]</span>)}</div>}
                </article>
              ))}
            </div>
          )}
        </div>
      </SectionCard>

      <Modal open={showManualFolderModal} title="Add Folder" subtitle="Indexed on this PC. Skips .env files, private keys and .git." onClose={() => setShowManualFolderModal(false)}>
        <form onSubmit={(e) => { e.preventDefault(); void addFolderByPath(manualFolderPath); }} className="space-y-4">
          <FormRow label="Folder path" htmlFor="manual-rag-path" error={ragError}><input id="manual-rag-path" type="text" data-autofocus value={manualFolderPath} onChange={(e) => setManualFolderPath(e.target.value)} placeholder={platform === "linux" ? "/home/you/Documents/ObsidianVault" : "C:\\Users\\you\\Documents\\ObsidianVault"} className="cloak-input font-mono-cloak w-full" /></FormRow>
          <ConfirmActionBar confirmLabel="Index Folder" busyLabel="Indexing…" busy={addingFolder} submitType="submit" onCancel={() => setShowManualFolderModal(false)} />
        </form>
      </Modal>
    </>
  );
}
