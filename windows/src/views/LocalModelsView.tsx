import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { ArrowUpRight, BookOpen, CheckCircle2, Copy, Cpu, Download, FileCode2, FolderOpen, FolderPlus, Gauge, HardDrive, Hash, Link2, MemoryStick, MessageSquare, Pause, Pin, Play, RefreshCw, Search, Server, ShieldAlert, ShieldCheck, Square, Trash2, X } from "lucide-react";
import { FREE_MEMORY_OPTS, RESPONSE_EFFORT_META, formatRelativeTime, type AppStateSnapshot, type DiscoveredLocalServerDto, type EncryptedKvCacheStatusDto, type EvaluatedMatrixModelDto, type ExtendedEvalSummaryDto, type FreeMemory, type GgufCatalogSnapshotDto, type GgufModelStatusDto, type HfRepoInspectionDto, type HfSearchResponseDto, type LocalTorrentInspectDto, type ManagedLlamaStatusDto, type ModelArtifactDto, type ModelDownloadProgressEvent, type ModelShareStatusDto, type ModelUpdateInfoDto, type OfflineReadinessReportDto, type OpenFaceSelectionDto, type OpenFaceBrowseResponseDto, type PinnedArtifactStoreDto, type PlatformIsolationPostureDto, type ProfileComparisonReportDto, type RagFolderDto, type RagHitDto, type RagIndexSize, type ResponseEffort, type RewordingModelDto, type UnfilteredAdapterDto, type UserModelOverridesReportDto } from "../types/cloak";
import { downloadWord, errText, formatBytes, formatBytesProgress, formatGbValue, formatGib, formatInt } from "../lib/format";
export { downloadWord, formatBytesProgress } from "../lib/format";
import { useKeyedAsync, usePolling, useTauriEvent } from "../lib/hooks";
import { cloakIpc, isTauriRuntime, pickFolderDialog, pickLocalFile, plural } from "../lib/ipc";
import { fileManagerLabel } from "../lib/platform";
import { MODEL_CANDIDATES, candidateResources } from "../lib/modelCandidates";
import { ConfirmModal, Disclosure, Modal, SegmentedControl, StatusPill } from "../components/Controls";
import { AlertBanner, CollapsiblePills, ConfirmActionBar, FormRow, ProgressBar, SectionCard, ShowMoreFooter, SubtlePanel, ToggleRow } from "../components/primitives";

const STANDARD_SERVERS = ["Ollama", "LM Studio", "llama-server", "Splash", "Jan"];
const ROLE_LABELS: Record<string, string> = { everyday: "Everyday", fastSmall: "Fast & small", codingTools: "Coding & tools", specialist: "Specialist" };
const GGUF_BADGE: Record<string, string> = { vision: "Vision", audio: "Audio", embeddings: "Embeddings", decision: "Decision", speculative: "Speculative", moe: "MoE" };
const hostPort = (u: string) => { try { return new URL(u).host; } catch { return u; } };

const ProgressBarRow = ({ label, word, bytes, total, paused }: { label: string; word: string; bytes: number; total: number; paused: boolean }) => (
  <div className="flex min-w-0 w-full sm:min-w-[200px] flex-1 items-center gap-3 text-[11.5px] tabular-nums text-sec">
    <ProgressBar percent={(bytes / Math.max(total, 1)) * 100} label={label} tone={paused ? "warn" : "ok"} className="flex-1" />
    <span className="shrink-0">{word} · {formatBytesProgress(bytes, total)}</span>
  </div>
);
const HfLink = ({ repo, label, className = "" }: { repo: string; label: string; className?: string }) => <a href={`https://huggingface.co/${repo}`} target="_blank" rel="noreferrer" aria-label={label} className={`inline-flex items-center gap-0.5 font-mono-cloak text-[11px] text-sec underline-offset-2 hover:underline break-all ${className}`}>https://huggingface.co/{repo}<ArrowUpRight aria-hidden="true" className="h-3 w-3 shrink-0" /></a>;
const PauseCancel = ({ name, onPause, onCancel }: { name: string; onPause: () => void; onCancel: () => void }) => (<><button type="button" aria-label={`Pause ${name}`} onClick={onPause} className="cloak-btn-secondary inline-flex items-center gap-1"><Pause aria-hidden="true" className="h-3 w-3" />Pause</button><button type="button" aria-label={`Cancel ${name}`} onClick={onCancel} className="cloak-btn-secondary inline-flex items-center gap-1"><X aria-hidden="true" className="h-3.5 w-3.5" />Cancel</button></>);
const SettingRow = ({ title, subtitle, children }: { title: string; subtitle: string; children: ReactNode }) => <div className="flex flex-wrap items-center justify-between gap-3"><div className="min-w-0 flex-1"><p className="text-[13px] font-medium">{title}</p><p className="mt-0.5 min-w-0 truncate text-[12px] text-sec" title={subtitle}>{subtitle}</p></div><div className="w-[300px] max-w-full">{children}</div></div>;

export function LocalModelsView({ state, localServers, onRefreshServers, onStateUpdated, onOpenLocalChat, onAnnounce, embedded = false }: {
  state: AppStateSnapshot; localServers: DiscoveredLocalServerDto[]; onRefreshServers: () => Promise<DiscoveredLocalServerDto[]>;
  onStateUpdated: (next: AppStateSnapshot) => void; onOpenLocalChat: () => void; onAnnounce: (msg: string) => void; embedded?: boolean;
}) {
  const [lastScannedAt, setLastScannedAt] = useState<string | null>(null), [disc, setDisc] = useState({ more: false, candidates: false, advanced: false });
  const [catalog, setCatalog] = useState<GgufCatalogSnapshotDto | null>(null), [loading, setLoading] = useState(true), [llama, setLlama] = useState<ManagedLlamaStatusDto | null>(null);
  const [progress, setProgress] = useState<Record<string, ModelDownloadProgressEvent>>({}), [cancelling, setCancelling] = useState<{ id: string; name: string } | null>(null);
  const [rewording, setRewording] = useState<RewordingModelDto | null>(null), [updates, setUpdates] = useState<Record<string, ModelUpdateInfoDto>>({});
  const [updateState, setUpdateState] = useState(""), checkSeq = useRef(0);
  const [matrixAdded, setMatrixAdded] = useState<EvaluatedMatrixModelDto[]>([]), [matrixMsg, setMatrixMsg] = useState<string | null>(null), autoCheckedRef = useRef(false);
  const [meta, setMeta] = useState<{ rec: string[]; pin: string[]; ovr: UserModelOverridesReportDto | null; kv: EncryptedKvCacheStatusDto | null }>({ rec: [], pin: [], ovr: null, kv: null });
  const catOp = useKeyedAsync(), srvOp = useKeyedAsync(), rewOp = useKeyedAsync();

  const refreshCatalog = useCallback(async () => {
    try {
      const [e, l] = await Promise.all([cloakIpc.getLocalModelsEnhanced(), cloakIpc.getManagedLlamaStatus()]);
      const activeSet = new Set(e.catalog.activeDownloads ?? []);
      setCatalog(e.catalog); setLlama(l); setMeta({ rec: e.recommendedModelIds ?? [], pin: e.pinnedModelIds ?? [], ovr: e.userOverrides ?? null, kv: e.kvCache ?? null });
      setProgress((prev) => {
        let changed = false; const next = { ...prev };
        for (const [id, ev] of Object.entries(prev)) {
          if (["complete", "paused", "cancelled", "failed"].includes(ev.phase) && activeSet.has(id)) { delete next[id]; changed = true; }
        }
        return changed ? next : prev;
      });
      catOp.clearError();
    } catch (err) { catOp.setError(errText(err)); } finally { setLoading(false); }
  }, []);
  const refreshRewording = useCallback(async () => { try { setRewording(await cloakIpc.getRewordingModel()); } catch (err) { rewOp.setError(errText(err)); } }, []);
  useEffect(() => { void Promise.all([onRefreshServers(), refreshCatalog(), refreshRewording()]).then(() => setLastScannedAt(new Date().toLocaleTimeString()), (e) => srvOp.setError(errText(e))); }, [onRefreshServers, refreshCatalog, refreshRewording]);
  useTauriEvent(cloakIpc.onModelDownloadProgress, (ev) => { setProgress((p) => ({ ...p, [ev.modelId]: ev })); if (ev.phase !== "downloading" && ev.phase !== "verifying") { void refreshRewording(); void refreshCatalog(); } });

  const allModels = (catalog?.models ?? []).filter((m) => m.installed || m.isUserOverride || m.filename.toLowerCase().endsWith(".gguf"));
  const pinSet = new Set(meta.pin), recSet = new Set(meta.rec), isPinned = (m: GgufModelStatusDto) => Boolean(m.pinned || pinSet.has(m.id));
  const fitsMem = (m: GgufModelStatusDto) => catalog?.memoryGb == null || catalog.memoryGb >= m.needsMemoryGb;
  const sortAvailable = (list: GgufModelStatusDto[]) => [...list].sort((a, b) => {
    const ap = a.id === "qwen4-35b-a3b-ud-q3" && fitsMem(a) ? 0 : 1, bp = b.id === "qwen4-35b-a3b-ud-q3" && fitsMem(b) ? 0 : 1;
    return ap - bp;
  });
  const installedModels = allModels.filter((m) => m.installed), availableAll = allModels.filter((m) => !m.installed);
  const availableMain = sortAvailable(availableAll.filter((m) => m.role !== "specialist" || isPinned(m)));
  const specialistModels = availableAll.filter((m) => m.role === "specialist" && !isPinned(m));
  const canCheckUpdates = state.securityProfile === "privateCloud" && !state.offlineSessionEnforced, activeDl = new Set<string>(catalog?.activeDownloads ?? []);
  const installedIds = installedModels.filter(m => !m.isUserOverride).map(m => m.id).sort().join("\n");
  useEffect(() => {
    setUpdates({});
    setUpdateState("");
    return () => { checkSeq.current++; };
  }, [canCheckUpdates, installedIds]);
  const runUpdateCheck = useCallback((announceResult: boolean) => {
    if (!canCheckUpdates || !installedIds) return;
    void catOp.run("updates", async () => {
      const seq = ++checkSeq.current;
      setUpdates({});
      setUpdateState("");
      const reports = await cloakIpc.checkLocalModelUpdates().catch(() => null);
      if (seq !== checkSeq.current) return;
      let text = "Check failed · Try again";
      if (reports) {
        const map: Record<string, ModelUpdateInfoDto> = {};
        for (const u of reports) if (u.updateAvailable) {
          map[u.modelId] = { ...u, deltaBytes: u.deltaBytes + (map[u.modelId]?.deltaBytes ?? 0) };
        }
        setUpdates(map);
        const count = Object.keys(map).length;
        const incomplete = !reports.length || reports.some(u => !u.upstreamSha256);
        text = count ? `Publisher changes (${count})` : incomplete ? "Check incomplete" : "No changes reported";
        if (incomplete) text += " · Some publisher file hashes unavailable";
      }
      setUpdateState(text);
      if (announceResult) onAnnounce(text);
    });
  }, [canCheckUpdates, installedIds, onAnnounce]);
  useEffect(() => {
    if (!loading && canCheckUpdates && installedIds && !autoCheckedRef.current) { autoCheckedRef.current = true; runUpdateCheck(false); }
  }, [loading, canCheckUpdates, installedIds, runUpdateCheck]);
  const refreshMatrixList = () => void catOp.run("matrix", async () => {
    const started = performance.now(), known = allModels.map((m) => m.id);
    setMatrixMsg(null);
    const res = await cloakIpc.refreshModelMatrix(known).catch(() => null);
    const elapsed = performance.now() - started;
    if (elapsed < 450) await new Promise((r) => window.setTimeout(r, 450 - elapsed));
    if (res) {
      const addedSet = new Set(res.addedModelIds);
      setMatrixAdded(res.resolution.allowedModels.filter(m => addedSet.has(m.model.id)));
    }
    const msg = res?.status === "offline" ? "Offline · Using local list"
      : res?.status === "upToDate" ? "List unchanged"
      : res?.status === "updated" ? "List updated" : "Refresh unavailable · Using local list";
    setMatrixMsg(msg);
    onAnnounce(msg);
  });
  for (const k of catOp.busyKeys) if (k.startsWith("dl:")) activeDl.add(k.slice(3));
  for (const [id, ev] of Object.entries(progress)) ev.phase === "downloading" || ev.phase === "verifying" ? activeDl.add(id) : ["complete", "paused", "cancelled", "failed"].includes(ev.phase) && activeDl.delete(id);
  const anyDownloading = allModels.some((m) => activeDl.has(m.id)), unfilteredModel = allModels.find((m) => m.unfiltered) ?? null;
  const builtInToStart = allModels.find((m) => m.recommended && m.installed) ?? allModels.find((m) => m.installed) ?? null, canUseBuiltIn = Boolean(llama?.running) || builtInToStart !== null;
  const llamaBusy = catOp.isBusy("llama"), kvBusy = catOp.isBusy("kv"), adapterBusy = catOp.isBusy("adapter");
  const llamaStop = llama?.stop ?? null, repairModel = llamaStop?.fix === "repair" && !catOp.isBusy(`dl:${llamaStop.modelId}`) ? (allModels.find((m) => m.id === llamaStop.modelId) ?? null) : null;

  const pauseById = (id: string, label: string, onErr: (e: string) => void) => void cloakIpc.pauseGgufDownload(id).then((ok) => ok && onAnnounce(`Paused ${label}`), (e) => onErr(errText(e)));
  const clearProg = (id: string) => setProgress((p) => { if (!(id in p)) return p; const n = { ...p }; delete n[id]; return n; });
  const downloadModel = (m: GgufModelStatusDto) => { clearProg(m.id); void catOp.run(`dl:${m.id}`, async () => { try { if ((await cloakIpc.downloadGgufModel(m.id)).installed) onAnnounce(`Downloaded and checked ${m.name}`); } finally { await refreshCatalog(); } }); };
  const downloadAdapter = (m: GgufModelStatusDto) => { if (m.unfiltered) clearProg(m.unfiltered.id); void catOp.run("adapter", async () => { try { if ((await cloakIpc.downloadUnfilteredAdapter(m.id)).installed) onAnnounce("Downloaded and checked the Unfiltered adapter"); } finally { await refreshCatalog(); } }); };
  const startLlama = (m: GgufModelStatusDto) => void catOp.run("llama", async () => { try { const st = await cloakIpc.startManagedLlama(m.id); setLlama(st); onStateUpdated(await cloakIpc.getAppState()); await onRefreshServers(); onAnnounce(st.summary); } catch (err) { const st = await cloakIpc.getManagedLlamaStatus(); setLlama(st); if (!st.stop) throw err; } });
  const stopLlama = () => void catOp.run("llama", async () => { setLlama(await cloakIpc.stopManagedLlama()); await onRefreshServers(); onAnnounce("Stopped the local model"); });

  const renderUnfiltered = (model: GgufModelStatusDto, a: UnfilteredAdapterDto) => {
    const active = adapterBusy || activeDl.has(a.id), prog = active ? progress[a.id] : undefined, bytes = prog?.downloadedBytes ?? a.downloadedBytes, size = formatBytes(a.totalBytes);
    const status = active ? `${downloadWord(prog?.phase)} · ${formatBytes(bytes)} of ${size}` : a.installed ? `Adapter downloaded · ${size}` : a.downloadedBytes > 0 ? `Paused · ${formatBytes(bytes)} of ${size}` : state.unfilteredLocal ? `Adapter needed · ${size}` : `${size} download`;
    return (
      <ToggleRow title="Unfiltered" checked={state.unfilteredLocal} description={<>Removes refusals, about 1.5% less accurate. Applies from its next start.<span className="block tabular-nums">{status} · <HfLink repo={a.repo} label="View the Unfiltered adapter on Hugging Face" /></span></>}
        badge={active ? <button type="button" aria-label="Pause the Unfiltered adapter" onClick={() => pauseById(a.id, "the Unfiltered adapter", catOp.setError)} className="cloak-btn-secondary inline-flex items-center gap-1"><Pause aria-hidden="true" className="h-3 w-3" />Pause</button> : state.unfilteredLocal && !a.installed ? <button type="button" aria-label={`${a.downloadedBytes > 0 ? "Continue" : "Download"} the Unfiltered adapter`} onClick={() => downloadAdapter(model)} className="cloak-btn-secondary inline-flex items-center gap-1.5"><Download aria-hidden="true" className="h-3.5 w-3.5" />{a.downloadedBytes > 0 ? "Continue" : "Download"}</button> : undefined}
        onChange={(on) => void catOp.run("unfiltered", async () => { onStateUpdated(await cloakIpc.updateSettings({ unfilteredLocal: on })); if (on && !a.installed && !adapterBusy) downloadAdapter(model); })} />
    );
  };

  const renderModelCard = (model: GgufModelStatusDto) => {
    const running = llama?.running && llama.modelId === model.id, selected = model.installed && state.localServerUrl === null && state.defaultModel === model.name;
    const downloading = activeDl.has(model.id), deleting = catOp.isBusy(`del:${model.id}`), prog = downloading ? progress[model.id] : undefined;
    const paused = !model.installed && !downloading && (Boolean(model.hasPartials) || model.downloadedBytes > 0), bytes = prog?.downloadedBytes ?? model.downloadedBytes, word = downloadWord(paused ? "paused" : prog?.phase);
    const pinned = isPinned(model), update = updates[model.id], ggufBadges = (model.ggufCapabilities ?? []).filter((c) => c in GGUF_BADGE);
    const deleteModel = () => void catOp.run(`del:${model.id}`, async () => { await cloakIpc.deleteGgufModel(model.id); setProgress((p) => { const n = { ...p }; delete n[model.id]; return n; }); await refreshCatalog(); onAnnounce(`Deleted ${model.name} from this PC`); });
    const chatWithModel = () => void catOp.run(`chat:${model.id}`, async () => { onStateUpdated(await cloakIpc.setLocalServer(null, model.name)); onAnnounce(`Using built-in model ${model.name}`); onOpenLocalChat(); });
    const runnable = Boolean(catalog?.llamaServerAvailable) && model.filename.toLowerCase().endsWith(".gguf");
    return (
      <div key={model.id} className={`rounded-[8px] p-3.5 space-y-2.5 border ${running || selected ? "bg-subtle border-strong" : "bg-card border-hairline"}`}>
        <div className="flex flex-wrap items-start justify-between gap-3">
          <div className="min-w-0 flex-1 space-y-1">
            <div className="flex flex-wrap items-center gap-2">
              <span className="text-[11px] font-semibold uppercase tracking-[0.05em] text-muted">{ROLE_LABELS[model.role] ?? model.role}</span><span className="text-[13.5px] font-semibold [overflow-wrap:anywhere]">{model.name}</span>
              {(model.recommended || model.hardwareRecommended || recSet.has(model.id)) && <StatusPill tone="green">Recommended</StatusPill>}
              {model.isUserOverride && <StatusPill tone="neutral">models.user.toml</StatusPill>}
              {update?.updateAvailable && <StatusPill tone="amber">Publisher change{update.deltaBytes > 0 && " · " + formatBytes(update.deltaBytes)}</StatusPill>}
              {catalog?.memoryGb != null && catalog.memoryGb < model.needsMemoryGb && <span className="inline-flex" title="Needs more memory than this PC has"><StatusPill tone="amber">Needs {formatGbValue(model.needsMemoryGb)} RAM</StatusPill></span>}
              {running ? <StatusPill tone="green" icon={<CheckCircle2 aria-hidden="true" className="h-3 w-3" />}>Serving</StatusPill> : model.installed && <StatusPill tone="neutral">Installed</StatusPill>}
            </div>
            <p className="text-[12px] text-sec [overflow-wrap:anywhere]">{model.quant}{model.sha256Prefix ? ` · sha256:${model.sha256Prefix}` : ""}{!model.isUserOverride && <> · <HfLink repo={model.repo} label={`View ${model.name} on Hugging Face`} /></>}</p>
          </div>
          <div className="flex shrink-0 flex-wrap items-center gap-1.5">
            <button type="button" disabled={catOp.isBusy(`pin:${model.id}`)} aria-label={`${pinned ? "Unpin" : "Pin"} ${model.name}`} title={pinned ? "Unpin favorite" : "Pin to top"}
              onClick={() => void catOp.run(`pin:${model.id}`, async () => { const next = await cloakIpc.togglePinLocalModel(model.id); setMeta((p) => ({ ...p, pin: next })); onAnnounce(`${next.includes(model.id) ? "Pinned" : "Unpinned"} ${model.name}`); await refreshCatalog(); })}
              className={`cloak-btn-secondary inline-flex items-center gap-1 ${pinned ? "border-strong text-ink" : ""}`}>
              <Pin aria-hidden="true" className="h-3 w-3" />{pinned ? "Pinned" : "Pin"}
            </button>
            {model.installed ? (
              <>
                {running ? (
                  <button type="button" disabled={llamaBusy} onClick={stopLlama} className="cloak-btn-secondary inline-flex items-center gap-1"><Square aria-hidden="true" className="h-3 w-3" />Stop</button>
                ) : (
                  <button type="button" aria-label={`Start ${model.name}`} disabled={llamaBusy || !runnable}
                    title={catalog?.llamaServerAvailable ? "Run this model on this PC" : "Engine unavailable"} onClick={() => startLlama(model)} className="cloak-btn-primary inline-flex items-center gap-1">
                    <Play aria-hidden="true" className="h-3 w-3" />Start model
                  </button>
                )}
                <button type="button" aria-label={`Chat with ${model.name}`} disabled={!runnable || catOp.isBusy(`chat:${model.id}`)} title={catalog?.llamaServerAvailable ? `Select ${model.name} and start a Local Chat.` : "Engine unavailable"} onClick={chatWithModel} className="cloak-btn-secondary inline-flex items-center gap-1">
                  <MessageSquare aria-hidden="true" className="h-3 w-3" />Chat
                </button>
                <button type="button" disabled={deleting || running} aria-label={`Delete ${model.name}`} title={running ? "Stop the model before deleting it" : "Delete from this PC"} onClick={deleteModel} className="cloak-btn-secondary inline-flex items-center gap-1">
                  <Trash2 aria-hidden="true" className="h-3.5 w-3.5" />{deleting ? "Deleting…" : "Delete"}
                </button>
              </>
            ) : downloading ? (
              <PauseCancel name={model.name} onPause={() => pauseById(model.id, model.name, catOp.setError)} onCancel={() => setCancelling(model)} />
            ) : (
              <>
                <button type="button" aria-label={`${paused ? "Continue" : "Download"} ${model.name}`} disabled={anyDownloading} onClick={() => downloadModel(model)} className="cloak-btn-primary inline-flex items-center gap-1.5">
                  <Download aria-hidden="true" className="h-3.5 w-3.5" />{model.downloadedBytes > 0 ? "Continue" : "Download"}
                </button>
                {paused && <button type="button" disabled={deleting} aria-label={`Cancel ${model.name}`} onClick={deleteModel} className="cloak-btn-secondary inline-flex items-center gap-1"><Trash2 aria-hidden="true" className="h-3.5 w-3.5" />{deleting ? "Cancelling…" : "Cancel"}</button>}
              </>
            )}
          </div>
        </div>
        <div className="flex flex-wrap items-center justify-between gap-2 pt-0.5 text-[11.5px]">
          {!model.installed && (downloading || paused) ? <ProgressBarRow label={`${word} ${model.name}`} word={word} bytes={bytes} total={model.totalBytes} paused={paused} /> : <div className="flex flex-wrap items-center gap-4 tabular-nums text-sec"><span className="inline-flex items-center gap-1"><HardDrive aria-hidden="true" className="h-3.5 w-3.5" />Download: <strong>{formatGbValue(model.downloadGb)}</strong></span><span>Memory: <strong>{formatGbValue(model.workingMemoryGb)}</strong></span><span>Tested context: <strong>{model.testedContext}</strong></span></div>}
          <div className="flex flex-wrap items-center gap-1.5">
            {ggufBadges.map((c) => <span key={`gguf-${c}`} className={`rounded-full px-2 py-0.5 text-[11px] font-medium ${c === "vision" || c === "audio" ? "bg-ok-bg text-ok" : "bg-subtle border border-hairline text-ink"}`}>{GGUF_BADGE[c]}</span>)}
            {model.hasVisionMmproj && !ggufBadges.includes("vision") && <span className="rounded-full bg-ok-bg px-2 py-0.5 text-[11px] font-medium text-ok">Vision</span>}
            {(() => { const shown = new Set([...ggufBadges.map((c) => GGUF_BADGE[c].toLowerCase()), ...(model.hasVisionMmproj ? ["vision"] : [])]); return <CollapsiblePills items={model.capabilities.filter((c) => !shown.has(c.trim().toLowerCase()))} limit={4} className="flex flex-wrap items-center gap-1.5" pillClassName="max-w-[200px] truncate rounded-full bg-hover px-2 py-0.5 text-[11px] font-medium text-sec" />; })()}
          </div>
        </div>
      </div>
    );
  };

  return (
    <div className={embedded ? "space-y-5" : "mx-auto max-w-[860px] space-y-5 pb-8"}>
      {!embedded && <header className="space-y-1"><h1 className="text-[22px] font-semibold tracking-tight">Local Models</h1></header>}
      <SectionCard headingId="gguf-catalog-heading" title="Built-in Models" className="p-5 space-y-4" actions={<>
        <StatusPill tone={catalog?.gpuBackend && !/^(cpu|detecting)/i.test(catalog.gpuBackend) ? "green" : "neutral"} icon={<Cpu aria-hidden="true" className="h-3 w-3" />}>{catalog?.gpuBackend ?? "Detecting GPU…"}</StatusPill>
        {catalog?.memoryGb != null && <StatusPill tone="neutral" icon={<MemoryStick aria-hidden="true" className="h-3 w-3" />}>{catalog.memoryGb} GB RAM</StatusPill>}
        {catalog?.freeDiskBytes != null && <StatusPill tone="neutral" icon={<HardDrive aria-hidden="true" className="h-3 w-3" />}>{formatGib(catalog.freeDiskBytes)} Disk Free</StatusPill>}
        <StatusPill tone={catalog?.llamaServerAvailable ? "green" : "amber"}>{catalog?.llamaServerAvailable ? "Engine ready" : "Engine unavailable"}</StatusPill>
        <button type="button" disabled={!canCheckUpdates || !installedIds || catOp.isBusy("updates")}
          title="Compare the publisher’s files on Hugging Face with the versions in this Cloak release."
          onClick={() => runUpdateCheck(true)} className="cloak-btn-secondary inline-flex items-center gap-1">
          <RefreshCw aria-hidden="true" className={`h-3 w-3 ${catOp.isBusy("updates") ? "animate-spin" : ""}`} />{catOp.isBusy("updates") ? "Checking…" : "Check Updates"}
        </button>
      </>}>
        {llama && (
          <SubtlePanel className="flex min-h-[54px] items-center justify-between gap-3 px-3.5 py-2.5 text-[12.5px]">
            <div className="flex items-center gap-2 min-w-0"><span aria-hidden="true" className={`h-2 w-2 shrink-0 rounded-full ${llamaStop ? "bg-warn" : llama.running ? "bg-ok" : "bg-muted"}`} />{llamaStop ? <p className="min-w-0 leading-4 line-clamp-2" title={`${llamaStop.title} ${llamaStop.remedy}`}><span className="font-medium">{llamaStop.title}</span> <span className="text-sec">{llamaStop.remedy}</span></p> : <span className="min-w-0 truncate" title={llama.summary}>{llama.summary}</span>}</div>
            <div className="flex shrink-0 items-center gap-2">
              {repairModel && (<><button type="button" onClick={() => void cloakIpc.showGgufModel(repairModel.id).catch((e) => catOp.setError(errText(e)))} className="cloak-btn-secondary shrink-0">Show in {fileManagerLabel(state.platform)}</button><button type="button" disabled={catOp.hasBusyPrefix("dl:")} onClick={() => downloadModel(repairModel)} className="cloak-btn-primary shrink-0">Repair Model</button></>)}
              {llama.running && <button type="button" disabled={llamaBusy} onClick={stopLlama} className="cloak-btn-secondary inline-flex shrink-0 items-center gap-1"><Square aria-hidden="true" className="h-3 w-3" />Stop Model</button>}
            </div>
          </SubtlePanel>
        )}
        <SettingRow title="Thinking Depth" subtitle={RESPONSE_EFFORT_META[state.responseEffort].detail}><SegmentedControl<ResponseEffort> ariaLabel="Thinking depth" value={state.responseEffort} onChange={(next) => void cloakIpc.updateSettings({ responseEffort: next }).then(onStateUpdated, (e) => catOp.setError(errText(e)))} options={(Object.keys(RESPONSE_EFFORT_META) as ResponseEffort[]).map((v) => ({ value: v, label: RESPONSE_EFFORT_META[v].title }))} /></SettingRow>
        <SettingRow title="Free Memory" subtitle="Unloads the model after idle time. Applies from its next start."><SegmentedControl<FreeMemory> ariaLabel="Free memory" value={state.freeMemory} onChange={(next) => void cloakIpc.updateSettings({ freeMemory: next }).then(onStateUpdated, (e) => catOp.setError(errText(e)))} options={FREE_MEMORY_OPTS} /></SettingRow>
        {unfilteredModel?.unfiltered && renderUnfiltered(unfilteredModel, unfilteredModel.unfiltered)}
        {catOp.error && <p role="alert" className="text-[12.5px] text-err">{catOp.error}</p>}
        {!canCheckUpdates && <p className="text-[11.5px] text-muted">Publisher checks require Cloud allowed with Strict Offline Session off.</p>}
        {canCheckUpdates && !loading && catalog && (updateState || !installedIds) && <p className="text-[12px] text-sec">{installedIds ? updateState : "No installed built-in models to check"}</p>}
        {loading ? <div className="space-y-2.5" aria-busy="true">{[1, 2, 3].map((k) => <div key={k} className="cloak-subtle h-[88px]" />)}</div> : (<>
          {installedModels.length > 0 && (
            <div className="space-y-2.5">
              <p className="text-[11.5px] font-semibold uppercase tracking-[0.05em] text-muted">Installed ({formatInt(installedModels.length)})</p>
              {[...installedModels].sort((a, b) => Number(isPinned(b)) - Number(isPinned(a))).map(renderModelCard)}
              <hr className="border-hairline" />
            </div>
          )}
          <div className="space-y-2.5">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <p className="text-[11.5px] font-semibold uppercase tracking-[0.05em] text-muted">Available to Install ({formatInt(availableMain.length)})</p>
              <div className="flex flex-wrap items-center gap-2">
                {matrixMsg && <span className="text-[11.5px] font-medium text-sec">{matrixMsg}</span>}
                <button type="button" disabled={catOp.isBusy("matrix")} onClick={refreshMatrixList} className="cloak-btn-secondary inline-flex items-center gap-1 py-0.5 px-2 text-[11.5px]">
                  <RefreshCw aria-hidden="true" className={`h-3 w-3 ${catOp.isBusy("matrix") ? "animate-spin" : ""}`} />{catOp.isBusy("matrix") ? "Refreshing…" : "Refresh List"}
                </button>
              </div>
            </div>
            {matrixAdded.map((item) => (
              <div key={`new-${item.model.id}`} className="rounded-[8px] border border-info/50 bg-info-bg/40 p-3 space-y-1">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="flex flex-wrap items-center gap-2"><StatusPill tone="green">NEW</StatusPill><span className="text-[13px] font-semibold">{item.model.displayName}</span><span className="text-[11.5px] text-sec tabular-nums">{item.fitNote}</span></div>
                  <HfLink repo={item.model.repo} label={`View ${item.model.displayName} on Hugging Face`} className="text-[11.5px]" />
                </div>
                <p className="text-[12px] text-sec">{item.model.summary}</p>
              </div>
            ))}
            {availableMain.map(renderModelCard)}
          </div>
          {specialistModels.length > 0 && <Disclosure title="More models" subtitle={plural(specialistModels.length, "model", "models")} open={disc.more} onToggle={() => setDisc((p) => ({ ...p, more: !p.more }))}><div className="space-y-2.5">{specialistModels.map(renderModelCard)}</div></Disclosure>}
          <Disclosure title="Advanced · Overrides & Encrypted KV Cache" subtitle={meta.ovr?.diagnostics.length ? plural(meta.ovr.diagnostics.length, "diagnostic", "diagnostics") : "models.user.toml · XChaCha20 KV"} open={disc.advanced} onToggle={() => setDisc((p) => ({ ...p, advanced: !p.advanced }))}>
            <div className="space-y-3.5">
              <SubtlePanel className="space-y-2.5">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="min-w-0">
                    <p className="text-[13px] font-medium">Custom Model Overrides (<code className="font-mono-cloak">models.user.toml</code>)</p>
                    <p className="text-[11.5px] text-sec">Register local GGUFs (e.g. RedCat/ARTEX), draft models, context overrides, and MoE offload ratios.</p>
                  </div>
                  <div className="flex items-center gap-1.5">
                    <button type="button" onClick={() => void refreshCatalog()} className="cloak-btn-secondary">Reload</button>
                    <button type="button" onClick={() => void catOp.run("ovr", async () => { const ovr = await cloakIpc.openUserModelOverrides(); setMeta((p) => ({ ...p, ovr })); onAnnounce("Opened models.user.toml"); })} className="cloak-btn-primary inline-flex items-center gap-1.5"><FileCode2 aria-hidden="true" className="h-3.5 w-3.5" />Edit models.user.toml</button>
                  </div>
                </div>
                {meta.ovr?.path && <p className="font-mono-cloak min-w-0 truncate text-[11px] text-muted" title={meta.ovr.path}>{meta.ovr.path} · {plural(meta.ovr.overrides.length, "override", "overrides")}</p>}
                {(meta.ovr?.diagnostics.length ?? 0) > 0 && <AlertBanner tone={meta.ovr!.diagnostics.some((d) => d.severity === "error") ? "err" : "warn"} title="models.user.toml diagnostics" icon={<ShieldAlert aria-hidden="true" className="h-4 w-4" />}><ul className="space-y-0.5 font-mono-cloak text-[11px] [overflow-wrap:anywhere]">{meta.ovr!.diagnostics.map((d, i) => <li key={`${d.line}-${d.key}-${i}`}>L{d.line} [{d.severity}] {d.key}: {d.message}</li>)}</ul></AlertBanner>}
              </SubtlePanel>
              {meta.kv && (
                <SubtlePanel className="space-y-2.5">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <div className="min-w-0">
                      <p className="text-[13px] font-medium">Encrypted KV Prefix Cache (XChaCha20-Poly1305)</p>
                      <p className="text-[11.5px] tabular-nums text-sec">Mode: <strong>{meta.kv.mode === "sealed" ? "OS-sealed persistent" : "Ephemeral session key"}</strong> · {plural(meta.kv.entryCount, "prefix", "prefixes")} · {formatBytes(meta.kv.usedBytes)} / {formatBytes(meta.kv.maxBytes)}</p>
                    </div>
                    <button type="button" disabled={kvBusy} onClick={() => void catOp.run("kv", async () => { const res = await cloakIpc.shredKvCache(); setMeta((p) => ({ ...p, kv: res.status })); onAnnounce(`Shredded ${plural(res.shreddedCount, "KV cache entry", "KV cache entries")}`); })} className="cloak-btn-secondary inline-flex items-center gap-1"><Trash2 aria-hidden="true" className="h-3.5 w-3.5" />{kvBusy ? "Shredding…" : "Shred Now"}</button>
                  </div>
                  <ToggleRow title="Persist encrypted KV cache across restarts" description="Default is ephemeral (wiped on quit, chat delete, or Emergency Local Lock). Turning this on seals the cache key in your OS vault." checked={meta.kv.mode === "sealed"} disabled={kvBusy} onChange={(s) => void catOp.run("kv", async () => { const kv = await cloakIpc.setKvCachePersistent(s); setMeta((p) => ({ ...p, kv })); onAnnounce(s ? "KV prefix cache switched to OS-sealed persistent mode" : "KV prefix cache switched to ephemeral mode"); })} bordered />
                </SubtlePanel>
              )}
            </div>
          </Disclosure>
          <Disclosure title="Candidates" subtitle={plural(MODEL_CANDIDATES.length, "model", "models")} open={disc.candidates} onToggle={() => setDisc((p) => ({ ...p, candidates: !p.candidates }))}>
            <ul className="space-y-3">{MODEL_CANDIDATES.map((m) => {
              const fits = catalog?.memoryGb == null || catalog.memoryGb >= m.needsMemoryGb;
              return (
                <li key={m.id} className={`space-y-0.5 ${fits ? "" : "opacity-78"}`}>
                  <div className="flex flex-wrap items-center gap-1.5">
                    <span className="text-[13px] font-medium [overflow-wrap:anywhere]">{m.name}</span>
                    <StatusPill tone={m.experimental ? "amber" : "neutral"}>{m.experimental ? "Experimental" : "Eval candidate"}</StatusPill>
                    {!fits && <StatusPill tone="amber">Needs ≥{formatGbValue(m.needsMemoryGb)}</StatusPill>}
                    <HfLink repo={m.repo} label={`View ${m.repo} on Hugging Face`} className="ml-auto text-[12px]" />
                  </div>
                  <p className="text-[12px] tabular-nums text-sec">{m.role} · {candidateResources(m)} · {m.engine}</p>
                  <p className="text-[12px] text-muted">{m.evidence}</p>
                </li>
              );
            })}</ul>
            <p className="text-[12px] text-sec">Candidates are checked for task completion, speed, peak memory, loops and cancelling before they join Built-in Models. Cloak does not download or run them yet.</p>
          </Disclosure>
        </>)}
        {catalog?.modelsDir && <p className="font-mono-cloak text-[11px] min-w-0 truncate text-muted" title={catalog.modelsDir}>Models folder: {catalog.modelsDir}</p>}
      </SectionCard>

      <ModelStudioSection state={state} localServers={localServers} onStateUpdated={onStateUpdated} onAnnounce={onAnnounce} />

      <SectionCard headingId="rewriter-heading" title="Prompt Rewriter" className="p-5 space-y-4">
        {rewording && (() => {
          const underWay = rewOp.busy || rewording.state === "downloading", prog = underWay ? progress[rewording.id] : undefined;
          const paused = rewording.state === "notInstalled" && !underWay && rewording.downloadedBytes > 0, bytes = prog?.downloadedBytes ?? rewording.downloadedBytes, word = downloadWord(paused ? "paused" : prog?.phase);
          return (
            <div className="rounded-[8px] border border-hairline bg-card p-3.5 space-y-2.5">
              <div className="flex flex-wrap items-start justify-between gap-3">
                <div className="min-w-0 flex-1 space-y-1"><div className="flex flex-wrap items-center gap-2"><span className="text-[13.5px] font-semibold">{rewording.name}</span>{rewording.state === "installed" && <StatusPill tone="neutral">Installed</StatusPill>}</div>{rewording.blocked && <p className="text-[12px] text-sec">{rewording.blocked}</p>}</div>
                <div className="flex shrink-0 flex-wrap items-center gap-1.5">
                  {underWay ? (
                    <PauseCancel name={rewording.name} onPause={() => pauseById(rewording.id, rewording.name, rewOp.setError)} onCancel={() => setCancelling(rewording)} />
                  ) : rewording.state === "notInstalled" && (
                    <button type="button" aria-label={`${paused ? "Continue" : "Download"} ${rewording.name}`} disabled={rewording.blocked !== null} className="cloak-btn-primary inline-flex items-center gap-1.5"
                      onClick={() => void rewOp.run("dl", async () => { try { const res = await cloakIpc.downloadRewordingModel(); setRewording(res); if (res.state === "installed") onAnnounce(`Downloaded and checked ${rewording.name}`); } catch (err) { await refreshRewording(); throw err; } })}>
                      <Download aria-hidden="true" className="h-3.5 w-3.5" />{paused ? "Continue" : "Download"}
                    </button>
                  )}
                </div>
              </div>
              {underWay || paused ? <ProgressBarRow label={`${word} ${rewording.name}`} word={word} bytes={bytes} total={rewording.totalBytes} paused={paused} /> : <div className="flex flex-wrap items-center gap-4 pt-0.5 text-[11.5px] tabular-nums text-sec"><span className="inline-flex items-center gap-1"><HardDrive aria-hidden="true" className="h-3.5 w-3.5" />Download: <strong>{formatBytes(rewording.totalBytes)}</strong></span><span>Memory: <strong>{formatGbValue(rewording.needsMemoryGb)}</strong></span></div>}
            </div>
          );
        })()}
        {rewOp.error && <p role="alert" className="text-[12.5px] text-err">{rewOp.error}</p>}
        <p className="text-[12px] text-sec">Rewords your messages on this PC before they go to zkAPI, Boundless or Venice. Not used for Local AI chats.</p>
      </SectionCard>

      <SectionCard headingId="loopback-heading" title="Local Servers" className="p-5 space-y-4" actions={<>
        {state.localServerUrl !== null && (
          <>
            {!canUseBuiltIn && <span className="text-[12px] text-muted">Download a model first</span>}
            <button type="button" disabled={!canUseBuiltIn || srvOp.isBusy("builtin") || llamaBusy} className="cloak-btn-secondary"
              onClick={() => void srvOp.run("builtin", async () => {
                try {
                  if (llama?.running && llama.modelName) { onStateUpdated(await cloakIpc.setLocalServer(null, llama.modelName)); onAnnounce(`Using built-in model ${llama.modelName}`); }
                  else if (builtInToStart) { setLlama(await cloakIpc.startManagedLlama(builtInToStart.id)); onStateUpdated(await cloakIpc.getAppState()); onAnnounce(`Using built-in model ${builtInToStart.name}`); }
                  await onRefreshServers();
                } catch (err) { const st = await cloakIpc.getManagedLlamaStatus(); setLlama(st); if (!st.stop) throw err; }
              })}>Use Built-in</button>
          </>
        )}
        <button type="button" disabled={srvOp.isBusy("scan")} className="cloak-btn-secondary inline-flex items-center gap-1.5" onClick={() => void srvOp.run("scan", async () => { const found = await onRefreshServers(); setLastScannedAt(new Date().toLocaleTimeString()); onAnnounce(found.length ? `Found ${plural(found.length, "local AI server", "local AI servers")}` : "No local AI servers found"); })}><RefreshCw aria-hidden="true" className={`h-3.5 w-3.5 ${srvOp.isBusy("scan") ? "animate-spin" : ""}`} />{srvOp.isBusy("scan") ? "Scanning…" : "Rescan"}</button>
      </>}>
        <p className="text-[12px] text-sec">Looks only on this PC, never your network or the internet. {lastScannedAt ? `Last scanned at ${lastScannedAt}.` : ""}</p>
        {srvOp.error && <p role="alert" className="text-[12.5px] text-err">{srvOp.error}</p>}
        {!localServers.length ? (
          <SubtlePanel className="p-4 space-y-2.5"><p className="text-[13px] font-medium">No local AI server found yet.</p><p className="text-[12px] text-sec">Start one of these apps, then click <strong>Rescan</strong> to use its models in Chat and Connected Apps for $0:</p><div className="flex flex-wrap gap-2 pt-0.5">{STANDARD_SERVERS.map((n) => <span key={n} className="inline-flex items-center rounded-[6px] border border-hairline bg-card px-2.5 py-1 text-[11.5px] font-medium">{n}</span>)}</div></SubtlePanel>
        ) : (
          <div className="space-y-2.5">{localServers.map((srv) => (
            <div key={`${srv.kind}-${srv.baseUrl}`} className={`rounded-[8px] border p-3.5 space-y-2.5 ${srv.active ? "bg-subtle border-strong" : "bg-card border-hairline"}`}>
              <div className="flex flex-wrap items-center justify-between gap-2"><div className="flex flex-wrap items-center gap-2"><Server aria-hidden="true" className="h-4 w-4 shrink-0 text-sec" /><span className="text-[13.5px] font-semibold">{srv.kind}</span><StatusPill tone="green" icon={<CheckCircle2 aria-hidden="true" className="h-3 w-3" />}>{srv.active ? "Active" : "Live"}</StatusPill>{srv.executionLocality !== "verifiedOnDevice" && <StatusPill tone="amber">External API · locality unverified</StatusPill>}<code className="font-mono-cloak tabular-nums rounded-[5px] border border-hairline bg-subtle px-2 py-0.5 text-[11.5px] text-sec">{hostPort(srv.baseUrl)}</code></div><span className="tabular-nums text-[11.5px] text-muted">{plural(srv.models.length, "model", "models")}</span></div>
              {srv.localityNote && <p className="text-[11.5px] text-sec">{srv.localityNote}</p>}
              {!srv.models.length ? <p className="text-[12px] text-muted">This server has no models loaded yet.</p> : (
                <div className="flex flex-wrap gap-2">{srv.models.map((m) => {
                  const active = srv.active && state.defaultModel === m, key = `${srv.baseUrl}::${m}`, busy = srvOp.isBusy(key);
                  return (
                    <div key={m} className={`inline-flex max-w-full min-w-0 items-center gap-2 rounded-[7px] border bg-card pl-2.5 pr-1.5 py-1 text-[12px] ${active ? "border-ok-border" : "border-hairline"}`}>
                      <code className="font-mono-cloak min-w-0 truncate" title={m}>{m}</code>
                      <button type="button" disabled={active || busy} className={`${active ? "cloak-btn-secondary" : "cloak-btn-primary"} shrink-0 py-0.5 px-2 text-[11px]`}
                        onClick={() => void srvOp.run(key, async () => { onStateUpdated(await cloakIpc.setLocalServer(srv.baseUrl, m)); await onRefreshServers(); onAnnounce(`Switched Local AI to ${m} on ${hostPort(srv.baseUrl)}`); })}>
                        {active ? "In use" : busy ? "Switching…" : "Use model"}
                      </button>
                    </div>
                  );
                })}</div>
              )}
            </div>
          ))}</div>
        )}
      </SectionCard>

      <ConfirmModal open={cancelling !== null} title="Cancel download?" confirmLabel="Cancel Download" cancelLabel="Keep Downloading" danger body="What has downloaded so far is deleted from this PC." onClose={() => setCancelling(null)} onConfirm={() => { const m = cancelling; setCancelling(null); if (m) void cloakIpc.cancelGgufDownload(m.id).then((ok) => ok && onAnnounce(`Cancelled ${m.name}`), (e) => catOp.setError(errText(e))); }} />
    </div>
  );
}

function ModelStudioSection({ state, localServers, onStateUpdated, onAnnounce }: {
  state: AppStateSnapshot; localServers: DiscoveredLocalServerDto[];
  onStateUpdated: (next: AppStateSnapshot) => void; onAnnounce: (msg: string) => void;
}) {
  const [repoInput, setRepoInput] = useState(""), [searchQuery, setSearchQuery] = useState("");
  const [inspection, setInspection] = useState<HfRepoInspectionDto | null>(null), [selectedCand, setSelectedCand] = useState<string>("");
  const [searchRes, setSearchRes] = useState<HfSearchResponseDto | null>(null), [pins, setPins] = useState<PinnedArtifactStoreDto | null>(null);
  const [posture, setPosture] = useState<PlatformIsolationPostureDto | null>(null), [readiness, setReadiness] = useState<OfflineReadinessReportDto | null>(null);
  const [extSummary, setExtSummary] = useState<Record<string, ExtendedEvalSummaryDto>>({});
  const [showImportRecipe, setShowImportRecipe] = useState(false), [recipeDraft, setRecipeDraft] = useState("");
  const [showCompare, setShowCompare] = useState(false), [comparePrompt, setComparePrompt] = useState("Summarize the trade-offs of running local quantized models in 3 bullet points.");
  const [baseId, setBaseId] = useState(""), [candId, setCandId] = useState(""), [comparison, setComparison] = useState<ProfileComparisonReportDto | null>(null);
  const [msg, setMsg] = useState<string | null>(null), op = useKeyedAsync();
  const offline = Boolean(state.offlineSessionEnforced), onlineAllowed = !offline && state.securityProfile !== "anonCloud";

  const refreshPins = useCallback(async () => { try { setPins(await cloakIpc.listPinnedModelArtifacts()); } catch { /* preview */ } }, []);
  useEffect(() => {
    void refreshPins();
    void cloakIpc.getPlatformIsolationPosture().then(setPosture).catch(() => undefined);
  }, [refreshPins]);

  const inspectRepo = (ref: string, preferred?: string | null) => {
    const trimmed = ref.trim();
    if (!trimmed || !onlineAllowed) return;
    void op.run("inspect", async () => {
      setMsg(null);
      const res = await cloakIpc.inspectHfGgufRepo(trimmed, preferred ?? null);
      setInspection(res); setSelectedCand(res.selectedCandidateId ?? "");
    });
  };
  const importLocal = async () => {
    op.clearError(); setMsg(null);
    const picked = await pickLocalFile("Import Local GGUF", ["gguf"]);
    if (!picked) return;
    await op.run("local", async () => {
      const art = await cloakIpc.inspectLocalGguf(picked);
      const store = await cloakIpc.pinModelArtifact(art);
      setPins(store); setMsg(`Pinned ${art.displayName} side-by-side (local file verified offline).`);
      onAnnounce(`Pinned ${art.displayName}`);
    });
  };
  const verdictTone = (s: string): "green" | "amber" | "neutral" => (s === "supported" ? "green" : s === "unsupported" ? "neutral" : "amber");
  const verdictLabel = (s: string) => ({ supported: "Supported", experimental: "Experimental", unsupported: "Unsupported", metadataIncomplete: "Metadata incomplete" }[s] ?? s);
  const activeSmokeServer = localServers.find((s) => s.active && s.models.length > 0) ?? localServers.find((s) => s.models.length > 0) ?? null;

  return (
    <SectionCard headingId="studio-heading" title="Import & Pin GGUF Models" className="p-5 space-y-4" actions={<>
      <button type="button" disabled={op.busy} onClick={() => void op.run("readiness", async () => { setReadiness(await cloakIpc.checkLocalOfflineReadiness("Local chat & notes", false, false)); })} className="cloak-btn-secondary inline-flex items-center gap-1.5">
        <ShieldCheck aria-hidden="true" className="h-3.5 w-3.5" />{op.isBusy("readiness") ? "Checking…" : "Offline Check"}
      </button>
      <button type="button" onClick={() => setShowImportRecipe((v) => !v)} className="cloak-btn-secondary">Import Recipe</button>
      <button type="button" disabled={op.isBusy("local")} onClick={() => void importLocal()} className="cloak-btn-secondary inline-flex items-center gap-1.5">
        <FolderPlus aria-hidden="true" className="h-3.5 w-3.5" />{op.isBusy("local") ? "Inspecting…" : "Import Local GGUF…"}
      </button>
    </>}>
      <ToggleRow title="Strict Offline Session" description="Blocks Hugging Face lookup and downloads while keeping installed models, cached metadata, and local GGUF import usable." checked={offline} onChange={(next) => void op.run("offline", async () => { onStateUpdated(await cloakIpc.updateSettings({ offlineSessionEnforced: next })); onAnnounce(next ? "Offline Session enabled" : "Offline Session disabled"); })} />
      <div className="grid gap-2 sm:grid-cols-2">
        <form className="flex gap-1.5" onSubmit={(e) => { e.preventDefault(); inspectRepo(repoInput); }}>
          <input value={repoInput} onChange={(e) => setRepoInput(e.target.value)} disabled={!onlineAllowed || op.busy} placeholder="Inspect HF repo (e.g. Qwen/Qwen3-8B-GGUF)" className="cloak-input flex-1" />
          <button type="submit" disabled={!onlineAllowed || op.busy || !repoInput.trim()} className="cloak-btn-primary">{op.isBusy("inspect") ? "Inspecting…" : "Inspect"}</button>
        </form>
        <form className="flex gap-1.5" onSubmit={(e) => { e.preventDefault(); const q = searchQuery.trim(); if (!q || !onlineAllowed) return; void op.run("search", async () => { setSearchRes(await cloakIpc.searchHfGgufRepos(q, 8)); }); }}>
          <input value={searchQuery} onChange={(e) => setSearchQuery(e.target.value)} disabled={!onlineAllowed || op.busy} placeholder="Search GGUF repos on Hugging Face…" className="cloak-input flex-1" />
          <button type="submit" disabled={!onlineAllowed || op.busy || !searchQuery.trim()} className="cloak-btn-secondary inline-flex items-center gap-1"><Search aria-hidden="true" className="h-3.5 w-3.5" />{op.isBusy("search") ? "Searching…" : "Search"}</button>
        </form>
      </div>
      <p className="text-[11.5px] text-sec">{offline ? "Offline Session is enabled. Turn it off above to access Hugging Face; local GGUF import remains available." : state.securityProfile === "anonCloud" ? "Direct Hugging Face lookups are paused under zkAPI only. Switch to Local PC only or Cloud allowed, or import a local GGUF." : "Direct HTTPS lookup to huggingface.co. Chat prompts are never sent."}</p>
      {op.error && <p role="alert" className="text-[12.5px] text-err">{op.error}</p>}
      {msg && <p className="text-[12px] text-sec">{msg}</p>}

      {showImportRecipe && (
        <SubtlePanel className="p-3 space-y-2 text-[12px]">
          <p className="font-medium">Import Portable Model Recipe (JSON)</p>
          <p className="text-[11.5px] text-sec">Reproduces another Cloak machine&apos;s pinned revision &amp; execution profile side-by-side (zero weights, prompts, or secrets).</p>
          <textarea rows={3} value={recipeDraft} onChange={(e) => setRecipeDraft(e.target.value)} placeholder='Paste Cloak recipe JSON…' className="cloak-input font-mono-cloak w-full text-[11px]" />
          <div className="flex justify-end gap-1.5">
            <button type="button" onClick={() => setShowImportRecipe(false)} className="cloak-btn-secondary">Cancel</button>
            <button type="button" disabled={op.busy || !recipeDraft.trim()} onClick={() => void op.run("imprecipe", async () => { const st = await cloakIpc.importModelRecipeBundle(recipeDraft); setPins(st); setRecipeDraft(""); setShowImportRecipe(false); setMsg("Imported portable model recipe side-by-side."); onAnnounce("Imported portable model recipe"); })} className="cloak-btn-primary">Pin Side-by-Side</button>
          </div>
        </SubtlePanel>
      )}

      {readiness && (
        <SubtlePanel className="p-3 space-y-1.5 text-[12px]">
          <div className="flex items-center justify-between gap-2">
            <span className="font-semibold">Offline Workflow Readiness: {readiness.workflowName}</span>
            <StatusPill tone={readiness.readyOffline ? "green" : "amber"}>{readiness.readyOffline ? "Ready Offline" : "Action Needed"}</StatusPill>
          </div>
          <ul className="space-y-1 text-[11.5px]">
            {readiness.items.map((it) => (
              <li key={it.id} className="flex items-start gap-2"><span className={it.ready ? "text-ok font-semibold" : "text-warn font-semibold"}>{it.ready ? "✓" : "!"}</span><span><strong>{it.label}:</strong> <span className="text-sec">{it.detail}</span></span></li>
            ))}
          </ul>
          <p className="text-[11px] text-muted">{readiness.summary}</p>
        </SubtlePanel>
      )}

      {searchRes && searchRes.hits.length > 0 && (
        <div className="space-y-1.5">
          <p className="text-[11px] font-semibold uppercase tracking-[0.05em] text-muted">Hugging Face GGUF Results ({searchRes.hits.length})</p>
          <div className="cloak-subtle divide-y divide-hairline">{searchRes.hits.slice(0, 6).map((h) => (
            <div key={h.repoId} className="flex items-center justify-between gap-2 px-3 py-2 text-[12px]">
              <div className="min-w-0"><span className="font-medium">{h.repoId}</span>{h.gated && <span className="ml-2"><StatusPill tone="amber">Gated</StatusPill></span>}<span className="block text-[11px] text-sec tabular-nums">{h.downloads.toLocaleString()} downloads · {h.likes.toLocaleString()} likes</span></div>
              <button type="button" disabled={!onlineAllowed || op.busy} onClick={() => { setRepoInput(h.repoId); inspectRepo(h.repoId); }} className="cloak-btn-secondary shrink-0">Inspect</button>
            </div>
          ))}</div>
        </div>
      )}

      {inspection && (
        <SubtlePanel className="p-3.5 space-y-2.5 text-[12px]">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex flex-wrap items-center gap-2"><span className="font-semibold text-[13px]">{inspection.repoId}</span><StatusPill tone={verdictTone(inspection.compatibility.status)}>{verdictLabel(inspection.compatibility.status)}</StatusPill>{inspection.commitSha && <code className="font-mono-cloak text-[11px] text-sec">commit {inspection.commitSha.slice(0, 10)}</code>}</div>
            <HfLink repo={inspection.repoId} label={`Open ${inspection.repoId} on Hugging Face`} />
          </div>
          {inspection.gatedNotice && <p className="text-warn">{inspection.gatedNotice}</p>}
          {"reason" in inspection.compatibility && <p className="text-sec">{inspection.compatibility.reason}</p>}
          {inspection.candidates.length > 1 && (
            <select aria-label="GGUF variant" value={selectedCand} onChange={(e) => { setSelectedCand(e.target.value); inspectRepo(inspection.repoId, e.target.value); }} className="cloak-input w-full">
              {inspection.candidates.map((c) => <option key={c.id} value={c.id}>{c.quantLabel} · {c.filename}{c.splitShardCount > 1 ? ` (${c.splitShardCount} shards)` : ""}</option>)}
            </select>
          )}
          {inspection.selectedArtifact && (() => {
            const art = inspection.selectedArtifact, cand = inspection.candidates.find((c) => c.id === (selectedCand || inspection.selectedCandidateId));
            return (
              <div className="space-y-1.5">
                {art.resourceEstimate.downloadBytesKnown != null && <p className="text-sec tabular-nums">Download size: <strong>{formatBytes(art.resourceEstimate.downloadBytesKnown)}</strong>{art.resourceEstimate.hasMissingFileSizes ? " (partial sizes)" : ""}{art.splitShardCount > 1 ? ` · ${art.splitShardCount} split shards` : ""}{art.hasMmprojSibling ? " + vision mmproj" : ""}</p>}
                <p className="text-sec tabular-nums">{art.resourceEstimate.fitSummary}</p>
                <p className="text-[11px] text-muted">Performance: {art.resourceEstimate.performanceStatus}{inspection.inspectStats ? ` · Bounded inspection: ${inspection.inspectStats.requestsUsed} Range req (${formatBytes(inspection.inspectStats.bytesFetched)})` : ""}</p>
                <div className="flex flex-wrap gap-2 pt-1">
                  {cand && cand.downloadSpecs.length > 0 && inspection.compatibility.status !== "unsupported" && !inspection.gated ? (
                    <button type="button" disabled={op.busy || !onlineAllowed} onClick={() => void op.run("install", async () => { const store = await cloakIpc.installHfModelArtifact(art, cand.downloadSpecs); setPins(store); setMsg(`Installed & verified ${art.displayName} side-by-side.`); onAnnounce(`Installed ${art.displayName}`); })} className="cloak-btn-primary inline-flex items-center gap-1.5">
                      <Download aria-hidden="true" className="h-3.5 w-3.5" />{op.isBusy("install") ? "Installing…" : "Install & Pin Side-by-Side"}
                    </button>
                  ) : inspection.compatibility.status !== "unsupported" && (
                    <button type="button" disabled={op.busy} onClick={() => void op.run("pin", async () => { setPins(await cloakIpc.pinModelArtifact(art)); setMsg(`Pinned ${art.displayName} side-by-side.`); })} className="cloak-btn-secondary">Pin Metadata Side-by-Side</button>
                  )}
                </div>
              </div>
            );
          })()}
        </SubtlePanel>
      )}

      {pins && pins.artifacts.length > 0 && (
        <div className="space-y-2">
          <p className="text-[11px] font-semibold uppercase tracking-[0.05em] text-muted">Pinned Configurations ({pins.artifacts.length})</p>
          {pins.artifacts.map((art: ModelArtifactDto) => {
            const active = pins.activeArtifactId === art.artifactId;
            const prof = pins.profiles.find((p) => p.artifactId === art.artifactId);
            const run = [...pins.evaluations].reverse().find((e) => e.artifactId === art.artifactId && (!prof || e.profileFingerprint === prof.fingerprint));
            return (
              <div key={art.artifactId} className={`rounded-[8px] border p-3 space-y-1.5 text-[12px] ${active ? "bg-subtle border-strong" : "bg-card border-hairline"}`}>
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="flex flex-wrap items-center gap-2"><span className="font-semibold">{art.displayName}</span><StatusPill tone={verdictTone(art.compatibility.status)}>{verdictLabel(art.compatibility.status)}</StatusPill>{active && <StatusPill tone="green">Active for Connected Apps</StatusPill>}</div>
                  <div className="flex items-center gap-1.5">
                    {!active && <button type="button" onClick={() => void op.run(`act:${art.artifactId}`, async () => { setPins(await cloakIpc.setActivePinnedModelArtifact(art.artifactId)); onAnnounce(`Active Connected Apps model set to ${art.displayName}`); })} className="cloak-btn-secondary">Set Active</button>}
                    <button type="button" disabled={!activeSmokeServer || op.busy} title={activeSmokeServer ? `Run Quick Smoke Check on ${activeSmokeServer.baseUrl}` : "Start a local server first"} onClick={() => activeSmokeServer && void op.run(`smoke:${art.artifactId}`, async () => { await cloakIpc.runLocalModelSmokeCheck(activeSmokeServer.baseUrl, activeSmokeServer.models[0], art.artifactId, true); await refreshPins(); onAnnounce(`Smoke check recorded for ${art.displayName}`); })} className="cloak-btn-secondary">{op.isBusy(`smoke:${art.artifactId}`) ? "Checking…" : "Quick Smoke Check"}</button>
                    <button type="button" disabled={!activeSmokeServer || op.busy} title="Warmup + 3 timed samples + JSON & tool fixtures" onClick={() => activeSmokeServer && void op.run(`ext:${art.artifactId}`, async () => { const s = await cloakIpc.runLocalModelExtendedEval(activeSmokeServer.baseUrl, activeSmokeServer.models[0], art.artifactId); setExtSummary((p) => ({ ...p, [art.artifactId]: s })); await refreshPins(); setMsg(`Extended bench complete for ${art.displayName} (${s.samplesCollected} samples, p50 ${s.p50Ms ?? "—"} ms).`); onAnnounce(`Extended bench recorded for ${art.displayName}`); })} className="cloak-btn-secondary inline-flex items-center gap-1"><Gauge aria-hidden="true" className="h-3 w-3" />{op.isBusy(`ext:${art.artifactId}`) ? "Running…" : "Extended Bench"}</button>
                    <button type="button" disabled={op.busy} title="Copy secret-free portable recipe JSON for another Cloak machine" onClick={() => void op.run(`exp:${art.artifactId}`, async () => { const json = await cloakIpc.exportModelRecipeBundle(art.artifactId); await navigator.clipboard.writeText(json).catch(() => undefined); setMsg(`Copied portable recipe for ${art.displayName} (zero weights, prompts, or secrets).`); onAnnounce(`Copied recipe for ${art.displayName}`); })} className="cloak-btn-secondary inline-flex items-center gap-1"><Copy aria-hidden="true" className="h-3 w-3" />Recipe</button>
                    <button type="button" aria-label={`Remove pin ${art.displayName}`} onClick={() => void op.run(`rm:${art.artifactId}`, async () => { setPins(await cloakIpc.removePinnedModelArtifact(art.artifactId)); })} className="cloak-btn-secondary"><Trash2 aria-hidden="true" className="h-3.5 w-3.5" /></button>
                  </div>
                </div>
                <p className={`text-[11.5px] ${art.filesVerified ? "text-ok" : "text-sec"}`}>{art.badgeText}</p>
                <p className="text-[11.5px] text-sec tabular-nums">{art.resourceEstimate.fitSummary}</p>
                {run ? (
                  <div className="flex flex-wrap items-center gap-1.5 pt-0.5">{run.checks.map((c) => <StatusPill key={c.id} tone={c.outcome === "passed" ? "green" : c.outcome === "failed" ? "amber" : "neutral"}>{c.title}: {c.outcome}</StatusPill>)}{run.tokPerSec != null && <span className="text-[11px] tabular-nums text-sec">{run.tokPerSec.toFixed(1)} tok/s</span>}{extSummary[art.artifactId]?.p50Ms != null && <span className="text-[11px] tabular-nums text-muted">p50 {extSummary[art.artifactId].p50Ms} ms · p95 {extSummary[art.artifactId].p95Ms ?? "—"} ms</span>}</div>
                ) : <p className="text-[11px] text-muted">Performance: Not measured on this device under current profile.</p>}
              </div>
            );
          })}
          {pins.artifacts.length >= 2 && (
            <Disclosure title="Side-by-Side Model Comparison" subtitle="Baseline stays untouched · Local API fees: $0" open={showCompare} onToggle={() => setShowCompare((v) => !v)}>
              <div className="space-y-2.5 text-[12px]">
                <div className="grid gap-2 sm:grid-cols-2">
                  <select aria-label="Baseline model" value={baseId || pins.artifacts[0].artifactId} onChange={(e) => setBaseId(e.target.value)} className="cloak-input">
                    {pins.artifacts.map((a) => <option key={`b-${a.artifactId}`} value={a.artifactId}>Baseline: {a.displayName}</option>)}
                  </select>
                  <select aria-label="Candidate model" value={candId || pins.artifacts[1].artifactId} onChange={(e) => setCandId(e.target.value)} className="cloak-input">
                    {pins.artifacts.map((a) => <option key={`c-${a.artifactId}`} value={a.artifactId}>Candidate: {a.displayName}</option>)}
                  </select>
                </div>
                <div className="flex gap-1.5">
                  <input value={comparePrompt} onChange={(e) => setComparePrompt(e.target.value)} placeholder="Prompt to run against both profiles…" className="cloak-input flex-1" />
                  <button type="button" disabled={!activeSmokeServer || op.busy || !comparePrompt.trim()} onClick={() => activeSmokeServer && void op.run("cmp", async () => {
                    const b = baseId || pins.artifacts[0].artifactId, c = candId || pins.artifacts[1].artifactId;
                    setComparison(await cloakIpc.compareLocalModelProfiles(comparePrompt, b, activeSmokeServer.baseUrl, activeSmokeServer.models[0], c, activeSmokeServer.baseUrl, activeSmokeServer.models[0]));
                  })} className="cloak-btn-primary shrink-0">{op.isBusy("cmp") ? "Comparing…" : "Compare"}</button>
                </div>
                {comparison && (
                  <div className="space-y-2">
                    <div className="grid gap-2 sm:grid-cols-2">
                      {[comparison.baseline, comparison.candidate].map((side, i) => (
                        <SubtlePanel key={`${side.artifactId}-${i}`} className="p-2.5 space-y-1">
                          <div className="flex items-center justify-between gap-1"><span className="font-semibold truncate">{side.label}</span><StatusPill tone={side.outcome === "passed" ? "green" : "amber"}>{side.outcome}</StatusPill></div>
                          <p className="text-[11px] tabular-nums text-muted">{side.latencyMs} ms{side.tokPerSec != null ? ` · ${side.tokPerSec.toFixed(1)} tok/s` : ""}</p>
                          <p className="text-[11.5px] whitespace-pre-wrap text-sec">{side.error ?? side.reply}</p>
                        </SubtlePanel>
                      ))}
                    </div>
                    <p className="text-[11px] text-muted">{comparison.costNote} {comparison.baselinePreservedNote}</p>
                  </div>
                )}
              </div>
            </Disclosure>
          )}
        </div>
      )}
      <div className="space-y-1 border-t border-hairline pt-2.5 text-[11px] text-muted">
        <p>Verified pinned models sync automatically to Connected Apps, paired Regents Mobile App (E2EE LAN/Tailscale), and Taskmarket recommendations.</p>
        {posture && <p><strong>Workspace isolation ({posture.platform}):</strong> {posture.mechanism} — {posture.note}</p>}
      </div>
      <ModelSharingPanel platform={state.platform} securityProfile={state.securityProfile} offlineSessionEnforced={Boolean(state.offlineSessionEnforced)} />
    </SectionCard>
  );
}

function OpenFaceSources({ selection: s }: { selection: OpenFaceSelectionDto }) {
  const archive = `https://huggingface.co/${s.repoType === "dataset" ? "datasets/" : ""}${s.repoId}/tree/${s.revision}`;
  const torrent = `${s.mirrorUrl}/api/v1/torrents/${s.infohashV2.toLowerCase()}.torrent`;
  return <div className="text-[11px] text-sec [overflow-wrap:anywhere]">
    {[archive, torrent].map(url => <a key={url} href={url} className="block underline" target="_blank" rel="noreferrer">{url}</a>)}
  </div>;
}

function ModelSharingPanel({ platform, securityProfile, offlineSessionEnforced }: { platform: AppStateSnapshot["platform"]; securityProfile: AppStateSnapshot["securityProfile"]; offlineSessionEnforced: boolean }) {
  const [open, setOpen] = useState(false), [status, setStatus] = useState<ModelShareStatusDto | null>(null);
  const [mirrorUrl, setMirrorUrl] = useState("https://openface.co"), [query, setQuery] = useState(""), [health, setHealth] = useState("all"), [safeOnly, setSafeOnly] = useState(true);
  const [browse, setBrowse] = useState<OpenFaceBrowseResponseDto | null>(null), [browsing, setBrowsing] = useState(false);
  const [browseLimit, setBrowseLimit] = useState(8), [installsLimit, setInstallsLimit] = useState(8);
  const [downloadError, setDownloadError] = useState<{ attempt: string; reason: string; earlier: boolean } | null>(null);
  const [msg, setMsg] = useState<string | null>(null), [err, setErr] = useState<string | null>(null);
  const [input, setInput] = useState(""), [result, setResult] = useState<LocalTorrentInspectDto | null>(null);
  const [pendingP2p, setPendingP2p] = useState<OpenFaceSelectionDto | null>(null);
  const [checking, setChecking] = useState<OpenFaceSelectionDto[]>([]);
  const [dismissed, setDismissed] = useState<string[]>([]);
  const [pendingSeedId, setPendingSeedId] = useState<string | null>(null);
  const browseSeqRef = useRef(0), inspectSeqRef = useRef(0);
  const [statusError, setStatusError] = useState<string | null>(null);
  const [stopResult, setStopResult] = useState<string | null>(null);
  const statusRequest = useRef(0), lastApplied = useRef(0);
  const sharing = useKeyedAsync();
  const unavailable = offlineSessionEnforced ? "Peer sharing is off during an offline session."
    : securityProfile !== "privateCloud" ? "Peer sharing requires All modes."
    : !status || statusError ? null
    : !status.posture.sandboxEnforced ? status.posture.detail || "Peer sharing needs a supported sandbox."
    : !status.workerBinaryAvailable ? "The sharing helper is missing. Reinstall Cloak to use peer sharing." : null;
  const p2pAllowed = Boolean(status && !statusError && !unavailable);
  const httpsAllowed = !offlineSessionEnforced && securityProfile !== "anonCloud";
  const refreshStatus = useCallback(async () => {
    const request = ++statusRequest.current;
    try {
      const snapshot = await cloakIpc.getModelShareStatus();
      if (request < lastApplied.current) return;
      setStatus(snapshot);
      setStatusError(null);
    } catch (e) {
      if (request < lastApplied.current) return;
      setStatusError(errText(e) || "Try again.");
    }
    lastApplied.current = request;
  }, []);
  const live = (status?.liveTransfers ?? []).filter(t => !dismissed.includes(t.id));
  const inProgress = (hash: string) => checking.some(c => c.infohashV1 === hash)
    || live.some(t => t.infohashV1 === hash && ["checking", "downloading", "verifying", "stopping"].includes(t.phase));
  const canStop = (phase: string) => ["checking", "starting", "downloading", "seeding"].includes(phase);
  const transferInProgress = (phase: string) => canStop(phase) || phase === "verifying" || phase === "stopping";
  const ongoing = live.filter((t) => transferInProgress(t.phase));
  const recent = live.filter((t) => !transferInProgress(t.phase)).slice(0, 12);
  const seedBlock = (id: string) => {
    const seed = ongoing.find((t) => t.kind === "seed" && t.installId === id);
    if (seed?.phase === "stopping") return "Waiting for sharing to stop.";
    return status?.seedBlocks?.[id] ?? (seed ? "Already sharing this model." : null);
  };
  const seedBlocked = !p2pAllowed || Boolean(pendingSeedId && seedBlock(pendingSeedId));
  useEffect(() => { if (open) void refreshStatus(); }, [open, refreshStatus, securityProfile, offlineSessionEnforced]);
  useEffect(() => { if (!p2pAllowed) setPendingP2p(null); }, [p2pAllowed]);
  useEffect(() => { if (seedBlocked) setPendingSeedId(null); }, [seedBlocked]);
  usePolling(open && (ongoing.length > 0 || checking.length > 0 || sharing.busy), 1500, refreshStatus);

  const invalidateBrowse = () => {
    browseSeqRef.current++;
    setBrowse(null); setPendingP2p(null); setBrowsing(false);
  };
  const runBrowse = () => {
    invalidateBrowse();
    const seq = browseSeqRef.current;
    setBrowsing(true); setErr(null); setDownloadError(null); setBrowseLimit(8);
    void cloakIpc.browseOpenFaceCatalog({ mirrorUrl, query, health: health === "all" ? null : health, safeOnly })
      .then((r) => { if (browseSeqRef.current === seq) { setBrowse(r); setBrowsing(false); } }, (e) => { if (browseSeqRef.current === seq) { setErr(`OpenFace search failed. ${errText(e)}`); setBrowsing(false); } });
  };
  const startDl = (selection: OpenFaceSelectionDto, useP2p: boolean) => {
    const seq = browseSeqRef.current;
    setDownloadError(null); setMsg(null);
    setChecking(prev => [...prev, selection]);
    void cloakIpc.startOpenFaceDownload({ selection, useP2p, allowDht: true, explicitP2pConsent: useP2p })
      .then(() => setMsg(`Started ${useP2p ? "P2P" : "HTTPS"} for ${selection.repoId}.`), e => {
        const current = seq === browseSeqRef.current && browse?.items.some(row => row.selection.id === selection.id);
        const { repoId, revision, subset, partIndex, partTotal, mirrorUrl } = selection;
        const part = partTotal > 0 ? ` · Part ${partIndex} of ${partTotal}` : "";
        const attempt = `${useP2p ? "P2P" : "HTTPS"} download failed for ${repoId} at ${revision} ${subset}${part} from ${mirrorUrl}.`;
        setDownloadError({ attempt, reason: errText(e), earlier: !current });
        if (current) setBrowse(null);
      })
      .finally(() => { setChecking(prev => prev.filter(c => c.id !== selection.id)); refreshStatus(); });
  };
  const startSeed = (installId: string) => {
    setErr(null); setMsg(null); setStopResult(null);
    void sharing.run(`seed:${installId}`, async () => {
      const started = cloakIpc.startModelShareSeed({ installId, uploadCapBps: 1_048_576, allowDht: true, explicitSeedConsent: true });
      void refreshStatus();
      try {
        await started;
      } catch (e) {
        // Stop reports the outcome when it takes over a pending start.
        if (errText(e) !== "Sharing cancelled.") throw e;
      } finally {
        await refreshStatus();
      }
    });
  };
  const stopAll = (id?: string) => {
    setErr(null); setMsg(null); setStopResult(null);
    void sharing.run(`stop:${id ?? "all"}`, async () => {
      const { stopped } = await cloakIpc.stopModelShare(id ?? null).finally(refreshStatus);
      setStopResult(stopped === 0 ? "No transfers stopped." : stopped === 1 ? "Stopped one transfer." : `Stopped ${stopped} transfers.`);
    });
  };
  const inspect = () => {
    const t = input.trim(); if (!t) return;
    const seq = ++inspectSeqRef.current;
    setErr(null); setResult(null);
    void cloakIpc.inspectLocalTorrent(t).then((r) => { if (inspectSeqRef.current === seq) setResult(r); }, (e) => { if (inspectSeqRef.current === seq) setErr(errText(e)); });
  };
  const installs = Object.values(status?.coordinator.installs ?? {}).sort((a, b) => a.installId.localeCompare(b.installId));
  const friendlyKind = (k: string) => k === "download-https" ? "HTTPS" : k === "download-p2p" ? "P2P · No upload" : k === "seed" ? "Upload" : k;
  return (
    <>
      <Disclosure title="Model Sharing" subtitle="OpenFace & ModelTorrent · Peer sharing is opt-in" open={open} onToggle={() => setOpen((v) => !v)}>
        <div className="space-y-3 text-[12px] [overflow-wrap:anywhere]">
          {statusError ? (
            <div role="alert" className="flex flex-wrap items-center gap-2 text-err">
              <span>Couldn’t refresh sharing status. {statusError}</span>
              <button type="button" className="cloak-btn-secondary" onClick={refreshStatus}>Retry</button>
            </div>
          ) : !status && <p role="status">Checking sharing status…</p>}
          {status && (
            <div className="flex flex-wrap items-center justify-between gap-1.5">
              <div className="flex min-w-0 flex-wrap items-center gap-1.5">
                <StatusPill tone={p2pAllowed ? "green" : "amber"}>{p2pAllowed ? "P2P available" : "P2P unavailable"}</StatusPill>
                <span className="text-muted">{status.posture.sandboxMode} · {status.capabilities.engineName} {status.capabilities.engineVersion}</span>
              </div>
              {ongoing.some((t) => canStop(t.phase)) && <button type="button" disabled={sharing.hasBusyPrefix("stop:")} onClick={() => stopAll()} className="cloak-btn-secondary shrink-0 text-err">{sharing.isBusy("stop:all") ? "Stopping…" : "Stop All"}</button>}
            </div>
          )}
          {(unavailable || p2pAllowed) && <p className="text-[11.5px] text-sec">{unavailable ?? status?.posture.detail}</p>}
          {stopResult && <p role="status" className="text-sec">{stopResult}</p>}
          {sharing.error && <p role="alert" className="text-err">{sharing.error}</p>}
          {checking.filter(c => !live.some(t => t.phase === "checking" && t.selection?.id === c.id)).map(c =>
            <div role="status" className="[overflow-wrap:anywhere]" key={c.id}>Checking files for {c.repoId}…<OpenFaceSources selection={c} /></div>)}
          {live.length > 0 && (
            <div className="space-y-1.5 border-t border-hairline pt-2">
              <p className="font-semibold text-[11.5px]">Transfers</p>
              {[...ongoing, ...recent].map((t) => {
                const active = transferInProgress(t.phase), choice = t.selection;
                const stopping = sharing.isBusy("stop:all") || sharing.isBusy(`stop:${t.id}`);
                const reason = t.kind === "seed" && t.phase === "completed" ? status?.coordinator.shares?.[t.id]?.pauseReasons[0] : null;
                const pct = t.totalBytes > 0 ? Math.min(100, Math.max(0, (t.downloadedBytes / t.totalBytes) * 100)) : 0;
                return (
                  <SubtlePanel key={t.id} className="p-2 space-y-1 text-[11px]">
                    <div className="flex flex-wrap items-center justify-between gap-2 min-w-0">
                      <div className="flex flex-wrap items-center gap-1.5 min-w-0 flex-auto">
                        <strong dir="auto" className="min-w-0">{t.repoId || t.id}</strong>
                        <span className="text-muted">{friendlyKind(t.kind)}</span>
                        <StatusPill tone={t.phase === "failed" ? "amber" : t.phase === "completed" ? "green" : "neutral"}>{t.phase === "verifying" ? "Verifying SHA-256…" : t.phase === "completed" && t.kind !== "seed" ? "Verified" : t.phase}</StatusPill>
                      </div>
                      {canStop(t.phase) && <button type="button" disabled={stopping} onClick={() => stopAll(t.id)} className="cloak-btn-secondary shrink-0 text-[11px]">{stopping ? "Stopping…" : "Stop"}</button>}
                    </div>
                    {choice && <>
                      <p className="font-mono-cloak [overflow-wrap:anywhere]">{choice.revision} {choice.subset} {choice.partTotal > 0 && `· Part ${choice.partIndex} of ${choice.partTotal}`}</p>
                      <OpenFaceSources selection={choice} />
                    </>}
                    {choice && t.phase === "failed" && httpsAllowed && !inProgress(choice.infohashV1) &&
                      (t.kind === "download-https" || (p2pAllowed && status?.workerBinaryAvailable)) &&
                      <button type="button" className="cloak-btn-secondary" onClick={() => t.kind === "download-https" ? startDl(choice, false) : setPendingP2p(choice)}>Retry {t.kind === "download-https" ? "HTTPS" : "P2P"}</button>}
                    {!active && <button type="button" className="cloak-btn-secondary" onClick={() => setDismissed(prev => [...prev, t.id])}>Dismiss</button>}
                    {t.kind !== "seed" && t.totalBytes > 0 && (t.phase === "downloading" || t.phase === "verifying") && <ProgressBar percent={pct} label={t.repoId} tone="ok" />}
                    {t.phase === "verifying" && <p className="text-sec">Download finished. Cloak is checking the files. This step can’t be cancelled.</p>}
                    {reason && <p className="text-sec">{reason}</p>}
                    <p dir="ltr" className="tabular-nums text-muted">{t.kind !== "seed" && <>↓{formatBytes(t.downloadedBytes)} / {formatBytes(t.totalBytes)} · </>}↑{formatBytes(t.uploadedBytes)} · {plural(t.livePeers, "peer", "peers")}</p>
                    {t.error && <p className="text-err [overflow-wrap:anywhere]">{t.error}</p>}
                  </SubtlePanel>
                );
              })}
            </div>
          )}
          <div className="space-y-2 border-t border-hairline pt-2.5">
            <form className="flex flex-wrap gap-1.5" onSubmit={(e) => { e.preventDefault(); if (httpsAllowed && !browsing) runBrowse(); }}>
              <input value={query} onChange={(e) => { invalidateBrowse(); setQuery(e.target.value); }} maxLength={160} placeholder="Search OpenFace models (Qwen, Whisper, BGE)…" className="cloak-input min-w-0 flex-auto" />
              <select value={health} onChange={(e) => { invalidateBrowse(); setHealth(e.target.value); }} className="cloak-input w-28 shrink-0">
                <option value="all">All health</option><option value="endangered">Endangered</option><option value="vulnerable">Vulnerable</option>
              </select>
              <label className="inline-flex shrink-0 items-center gap-1 text-[11.5px] text-sec"><input type="checkbox" checked={safeOnly} onChange={(e) => { invalidateBrowse(); setSafeOnly(e.target.checked); }} />Hide pickle files</label>
              <button type="submit" disabled={browsing || !httpsAllowed} className="cloak-btn-secondary shrink-0">{browsing ? "Loading…" : "Browse OpenFace"}</button>
            </form>
            <div className="flex flex-wrap items-center gap-1.5">
              <span className="shrink-0 text-[11px] text-muted">Mirror:</span>
              <input dir="ltr" value={mirrorUrl} onChange={(e) => { invalidateBrowse(); setMirrorUrl(e.target.value); }} maxLength={256} className="cloak-input font-mono-cloak text-[11px] min-w-0 flex-auto" />
              {mirrorUrl.trim() !== "https://openface.co" && <button type="button" onClick={() => { invalidateBrowse(); setMirrorUrl("https://openface.co"); }} className="cloak-btn-secondary shrink-0 text-[11px]">Reset</button>}
            </div>
            {!httpsAllowed && <p>Browsing requires Local-only or All modes with Offline off.</p>}
            {browse && (
              <div className="space-y-1.5">
                {browse.stats && <p className="text-[11px] tabular-nums text-muted">Swarm: {plural(browse.stats.verified_repos, "indexed repo", "indexed repos")} · {plural(browse.stats.active_swarm_seeders, "active seeder", "active seeders")} · {formatInt(browse.stats.endangered_count)} endangered</p>}
                {browse.items.length === 0 ? (
                  <SubtlePanel className="p-2.5 text-[11.5px] text-sec">No listings on this page matched{query.trim() ? ` "${query.trim()}"` : ""}.{(safeOnly || health !== "all") ? " Try showing pickle files or setting health to All." : ""}</SubtlePanel>
                ) : (
                  <>
                    {browse.items.slice(0, browseLimit).map((item) => {
                      const extraFmts = Math.max(0, item.formats.length - 4);
                      const { selection, downloadIssue } = item;
                      const active = inProgress(selection.infohashV1);
                      const peerIssue = !item.locallyVerifiedWitnesses ? "P2P requires an approved OpenFace signature."
                        : !p2pAllowed || !status?.workerBinaryAvailable ? "P2P requires All modes and a confined transfer helper." : null;
                      return (
                        <SubtlePanel key={selection.id} className="p-2.5 space-y-1">
                          <div className="flex flex-wrap items-center justify-between gap-2 min-w-0">
                            <span className="font-semibold [overflow-wrap:anywhere]">{item.repoId}</span>
                            <div className="flex flex-wrap items-center gap-1.5">
                              <span className="text-[11px] tabular-nums text-muted">{formatBytes(item.totalSizeBytes)}</span>
                              <button type="button" disabled={active || !!downloadIssue || !httpsAllowed} onClick={() => startDl(selection, false)} className="cloak-btn-secondary text-[11px]">HTTPS</button>
                              <button type="button" disabled={active || !!downloadIssue || !!peerIssue} onClick={() => setPendingP2p(selection)} className="cloak-btn-secondary text-[11px]" title={p2pAllowed ? "Join confined verified-first swarm (0 B upload until SHA-256)" : "Requires All modes + OS worker confinement"}>P2P</button>
                            </div>
                          </div>
                          <p className="font-mono-cloak [overflow-wrap:anywhere]">{item.repoType} · {item.revision} {selection.subset} {selection.partTotal > 0 && `· Part ${selection.partIndex} of ${selection.partTotal}`}</p>
                          {downloadIssue ? <p className="text-sec">{downloadIssue}</p> : <>
                            <OpenFaceSources selection={selection} />
                            {active && <p>A transfer for these files is in progress.</p>}
                            {(!httpsAllowed || peerIssue) && <p className="text-sec">{!httpsAllowed ? "Downloads require Local-only or All modes with Offline off." : peerIssue}</p>}
                            <details><summary>{plural(item.files.length, "file", "files")}</summary>
                              {item.files.map(file => <p key={file.path} className="[overflow-wrap:anywhere]">
                                <a href={file.url} target="_blank" rel="noreferrer" className="underline">{file.url}</a> · {plural(file.size, "byte", "bytes")} · SHA-256 {file.sha256}
                              </p>)}
                            </details>
                          </>}
                          <div className="flex flex-wrap items-center gap-1.5 text-[11px] text-muted tabular-nums">
                            <StatusPill tone={item.health === "endangered" ? "amber" : "green"}>{item.health || "Availability unknown"}</StatusPill>
                            {item.pickleWarningFiles.length > 0 && <StatusPill tone="amber">Caution: Pickle ({item.pickleWarningFiles.length})</StatusPill>}
                            <span>License: {item.license || "Unspecified"}</span>
                            <span>· {plural(item.seederCount, "seeder", "seeders")}</span>
                            <span>· {item.locallyVerifiedWitnesses > 0 ? `OpenFace: ${plural(item.locallyVerifiedWitnesses, "witness", "witnesses")} verified` : item.validSignatureCount ? "Valid signature · Unapproved signer" : "No verified signature"}</span>
                            {item.formats.length > 0 && <span className="font-mono-cloak">· {item.formats.slice(0, 4).join(", ")}{extraFmts > 0 ? ` +${extraFmts}` : ""}</span>}
                          </div>
                        </SubtlePanel>
                      );
                    })}
                    <ShowMoreFooter shown={Math.min(browseLimit, browse.items.length)} total={browse.items.length} onMore={() => setBrowseLimit((n) => n + 12)} />
                  </>
                )}
                <p dir="auto" className="text-[11px] text-muted">{browse.note}</p>
              </div>
            )}
          </div>
          {installs.length > 0 && (
            <div className="space-y-1 border-t border-hairline pt-2">
              <p className="font-semibold text-[11.5px]">Verified Local Bundles ({installs.length})</p>
              {installs.slice(0, installsLimit).map((inst) => {
                const starting = sharing.isBusy(`seed:${inst.installId}`);
                const reason = seedBlock(inst.installId);
                return (
                  <SubtlePanel key={inst.installId} className="p-2 flex flex-wrap items-center justify-between gap-2 text-[11px] min-w-0">
                    <div className="min-w-0 flex-1 basis-48">
                      <p dir="auto" className="font-semibold">{inst.repoId || inst.installId}</p>
                      <p dir="ltr" className="font-mono-cloak text-muted tabular-nums">{inst.installId}{inst.licenseSpdx ? ` · ${inst.licenseSpdx}` : ""} · {formatBytes(inst.totalBytes)}</p>
                      {!starting && reason && <p className="text-sec">{reason}</p>}
                    </div>
                    <button type="button" aria-label={`Show ${inst.repoId ?? inst.installId} in ${fileManagerLabel(platform)}`} title={`Show in ${fileManagerLabel(platform)}`} onClick={() => { setErr(null); void cloakIpc.showModelShareInstall(inst.installId).catch((e) => setErr(errText(e))); }} className="cloak-btn-secondary shrink-0"><FolderOpen aria-hidden="true" className="h-3.5 w-3.5" /></button>
                    <button type="button" disabled={!p2pAllowed || starting || Boolean(reason)} onClick={() => setPendingSeedId(inst.installId)} className="cloak-btn-secondary shrink-0 text-[11px]">{starting ? "Starting…" : "Seed (1 MiB/s)"}</button>
                  </SubtlePanel>
                );
              })}
              {installs.length > installsLimit && <ShowMoreFooter shown={installsLimit} total={installs.length} onMore={() => setInstallsLimit((n) => n + 12)} />}
            </div>
          )}
          {msg && <p dir="auto" role="status" className="text-[11.5px] text-sec [overflow-wrap:anywhere]">{msg}</p>}
          {err && <p dir="auto" role="alert" className="text-[11.5px] text-err [overflow-wrap:anywhere]">{err}</p>}
          {downloadError && <div dir="ltr" role="alert" className="text-[11.5px] text-err [overflow-wrap:anywhere]">
            {downloadError.earlier ? <>
              Earlier {downloadError.attempt} Review the latest listing before retrying.
              <details><summary>Original download error</summary>{downloadError.reason}</details>
            </> : <>{downloadError.attempt} {downloadError.reason}</>}
          </div>}
          <form className="flex gap-1.5 border-t border-hairline pt-2.5" onSubmit={(e) => { e.preventDefault(); inspect(); }}>
            <input value={input} onChange={(e) => setInput(e.target.value)} maxLength={2048} placeholder="Local .torrent (v1 or OpenFace hybrid v2) or magnet: URI (100% offline, zero sockets)…" className="cloak-input font-mono-cloak min-w-0 flex-1" />
            <button type="submit" disabled={!input.trim()} className="cloak-btn-secondary shrink-0">Inspect</button>
          </form>
          {result && (
            <SubtlePanel className="p-2.5 space-y-1 text-[11.5px]">
              {result.torrent ? (() => {
                const b = Number(result.torrent.totalBytesDecimal);
                const sizeText = Number.isFinite(b) && b >= 0 ? `${formatBytes(b)} (${b.toLocaleString()} bytes)` : `${result.torrent.totalBytesDecimal} B`;
                const p = result.torrent.pickleWarningFiles ?? [];
                return (
                  <>
                    <p className="font-semibold [overflow-wrap:anywhere]">{result.torrent.name} · {plural(result.torrent.fileCount, "file", "files")} · {sizeText} · {result.torrent.isHybridV2 ? "Hybrid v1+v2" : "v1"} · Inspect Only</p>
                    <p className="font-mono-cloak text-[11px] text-muted break-all">infohash_v1: {result.torrent.infohashV1}</p>
                    {result.torrent.infohashV2 && <p className="font-mono-cloak text-[11px] text-muted break-all">infohash_v2: {result.torrent.infohashV2}</p>}
                    {p.length > 0 && <p className="text-[11px] text-warn [overflow-wrap:anywhere]" title={p.join("\n")}>Caution: {plural(p.length, "pickle file", "pickle files")} ({p.slice(0, 3).join(", ")}{p.length > 3 ? ` +${p.length - 3} more` : ""})</p>}
                  </>
                );
              })() : result.magnet ? (
                <>
                  <p className="font-semibold [overflow-wrap:anywhere]">{result.magnet.displayName ?? "Magnet URI"} · {result.magnet.isHybridV2 ? "OpenFace Hybrid v1+v2" : "v1"} · Inspect Only</p>
                  <p className="font-mono-cloak text-[11px] text-muted break-all">infohash_v1: {result.magnet.infohashV1}</p>
                  {result.magnet.infohashV2 && <p className="font-mono-cloak text-[11px] text-muted break-all">infohash_v2: {result.magnet.infohashV2}</p>}
                  <p className="text-[11px] text-sec">{result.magnet.note}</p>
                </>
              ) : null}
            </SubtlePanel>
          )}
          <div dir="ltr" className="flex flex-wrap gap-3 text-[11px] font-mono-cloak text-muted [overflow-wrap:anywhere]">
            <a href="https://openface.co" target="_blank" rel="noreferrer" className="underline underline-offset-2 hover:text-ink">https://openface.co</a>
            <a href="https://github.com/openface-ai/openface" target="_blank" rel="noreferrer" className="underline underline-offset-2 hover:text-ink">https://github.com/openface-ai/openface</a>
            <a href="https://github.com/TheFreeIntelligenceCompany/modeltorrent" target="_blank" rel="noreferrer" className="underline underline-offset-2 hover:text-ink">https://github.com/TheFreeIntelligenceCompany/modeltorrent</a>
            <a href="https://github.com/ikatson/rqbit" target="_blank" rel="noreferrer" className="underline underline-offset-2 hover:text-ink">https://github.com/ikatson/rqbit</a>
          </div>
        </div>
      </Disclosure>
      <ConfirmModal open={pendingP2p !== null} title="Join Public BitTorrent Swarm?" confirmLabel="Download via Confined P2P" onClose={() => setPendingP2p(null)} onConfirm={() => { if (pendingP2p) startDl(pendingP2p, true); setPendingP2p(null); }} body={<p dir="ltr" className="text-[12.5px] text-sec [overflow-wrap:anywhere]">Downloading <strong>{pendingP2p?.repoId} at {pendingP2p?.revision}</strong> from {pendingP2p?.mirrorUrl} over BitTorrent exposes your IP address to public trackers and peers. Cloak runs the worker inside OS confinement with model-payload upload disabled until every file passes full SHA-256 verification. Seeding stays OFF afterward unless you separately enable it.</p>} />
      <ConfirmModal open={pendingSeedId !== null && !seedBlocked} title="Share this model?" confirmLabel="Start Seeding" onClose={() => setPendingSeedId(null)} onConfirm={() => { if (pendingSeedId) startSeed(pendingSeedId); setPendingSeedId(null); }} body={<p className="text-[12.5px] text-sec [overflow-wrap:anywhere]">Cloak will share <strong>{status?.coordinator.installs?.[pendingSeedId ?? ""]?.repoId ?? pendingSeedId}</strong> read-only. Public BitTorrent peers and trackers can see your IP address. Uploads are capped at 1 MiB/s for up to 24 hours or 10 GiB. Click Stop or leave All modes to end sharing. Cloak waits up to three seconds for confirmation and warns you if it can’t confirm.</p>} />
    </>
  );
}

/** Approved Local Folders (RAG) manager, hosted inside Local -> Offline Packs -> Local Access. */
export function LocalFoldersSection({ platform, ragFolders, onRefreshRag, onAnnounce }: { platform: AppStateSnapshot["platform"]; ragFolders: RagFolderDto[]; onRefreshRag: () => Promise<RagFolderDto[]>; onAnnounce: (msg: string) => void }) {
  const [showManual, setShowManual] = useState(false), [manualPath, setManualPath] = useState(""), [ragSize, setRagSize] = useState<RagIndexSize | null>(null);
  const [query, setQuery] = useState(""), [hits, setHits] = useState<RagHitDto[] | null>(null), [folderLimit, setFolderLimit] = useState(50), op = useKeyedAsync(), searchSeqRef = useRef(0);
  useEffect(() => { void cloakIpc.getRagIndexSize().then(setRagSize, (e) => op.setError(errText(e))); }, [ragFolders]);
  const addByPath = (raw: string) => { const t = raw.trim(); if (!t) return op.setError("Enter a valid folder path on this PC."); void op.run("add", async () => { const a = await cloakIpc.addRagFolder(t); await onRefreshRag(); setManualPath(""); setShowManual(false); onAnnounce(`Indexed ${a.name} (${plural(a.fileCount, "file", "files")}, ${plural(a.chunkCount, "passage", "passages")})`); }); };

  return (
    <>
      <SectionCard headingId="rag-heading" title="Local Folders" className="p-5 space-y-4" actions={<>
        <button type="button" onClick={() => { op.clearError(); setShowManual(true); }} className="cloak-btn-secondary">Enter path…</button>
        <button type="button" disabled={op.isBusy("add")} className="cloak-btn-primary inline-flex items-center gap-1.5" onClick={async () => { op.clearError(); if (!isTauriRuntime()) return setShowManual(true); try { const p = await pickFolderDialog(); if (p) addByPath(p); } catch (e) { op.setError(errText(e)); } }}><FolderPlus aria-hidden="true" className="h-3.5 w-3.5" />{op.isBusy("add") ? "Indexing…" : "Add folder…"}</button>
      </>}>
        <p className="text-[12.5px] text-sec">Indexes Markdown and plain-text notes, with their tags and links. Skips <code className="font-mono-cloak">.env</code> files, keys, <code className="font-mono-cloak">.git</code> and <code className="font-mono-cloak">.obsidian</code>. Your files never leave this PC.</p>
        {op.error && <p role="alert" className="text-[12.5px] text-err">{op.error}</p>}
        {!ragFolders.length ? <SubtlePanel className="p-4 text-[12.5px] text-sec">No folders yet. Click <strong>Add folder…</strong> so Local Chat can answer from your notes and cite the exact lines.</SubtlePanel> : (
          <div>
            <div className="cloak-subtle divide-y divide-hairline">{ragFolders.slice(0, folderLimit).map((f) => { const busy = op.isBusy(`re:${f.id}`), removing = op.isBusy(`rm:${f.id}`); return (
              <div key={f.id} className="p-3.5 space-y-2">
                <div className="flex flex-wrap items-start justify-between gap-2">
                  <div className="min-w-0 flex-1 space-y-0.5"><div className="flex flex-wrap items-center gap-2"><BookOpen aria-hidden="true" className="h-4 w-4 shrink-0 text-sec" /><span className="text-[13.5px] font-semibold [overflow-wrap:anywhere]">{f.name}</span>{f.watching && <StatusPill tone="green" icon={<CheckCircle2 aria-hidden="true" className="h-3 w-3" />}>Watching</StatusPill>}</div><p className="font-mono-cloak min-w-0 truncate text-[11.5px] text-muted" title={f.path}>{f.path}</p></div>
                  <div className="flex shrink-0 items-center gap-1.5">
                    <button type="button" disabled={busy || removing} className="cloak-btn-secondary inline-flex items-center gap-1" onClick={() => void op.run(`re:${f.id}`, async () => { const u = await cloakIpc.reindexRagFolder(f.id); await onRefreshRag(); onAnnounce(`Reindexed ${u.name} (${plural(u.chunkCount, "passage", "passages")})`); })}><RefreshCw aria-hidden="true" className={`h-3.5 w-3.5 ${busy ? "animate-spin" : ""}`} />{busy ? "Reindexing…" : "Reindex"}</button>
                    <button type="button" disabled={removing || busy} aria-label={`Remove ${f.name}`} className="cloak-btn-secondary inline-flex items-center gap-1" onClick={() => void op.run(`rm:${f.id}`, async () => { searchSeqRef.current += 1; await cloakIpc.removeRagFolder(f.id); await onRefreshRag(); setHits(null); onAnnounce(`Removed ${f.name} from local index`); })}><Trash2 aria-hidden="true" className="h-3.5 w-3.5" />Remove</button>
                  </div>
                </div>
                <div className="flex flex-wrap items-center gap-3.5 text-[11.5px] tabular-nums text-sec"><span>{plural(f.fileCount, "file", "files")}</span><span>{plural(f.chunkCount, "passage", "passages")}</span><span className="inline-flex items-center gap-1"><Hash aria-hidden="true" className="h-3 w-3" />{plural(f.tagCount, "tag", "tags")}</span><span className="inline-flex items-center gap-1"><Link2 aria-hidden="true" className="h-3 w-3" />{plural(f.wikilinkCount, "link", "links")}</span>{f.lastIndexedAt && <span className="text-muted">Indexed {formatRelativeTime(f.lastIndexedAt)}</span>}</div>
              </div>
            ); })}</div>
            <ShowMoreFooter shown={Math.min(folderLimit, ragFolders.length)} total={ragFolders.length} onMore={() => setFolderLimit((n) => n + 50)} />
          </div>
        )}
        {(ragFolders.length > 0 || (ragSize?.chunkCount ?? 0) > 0) && (
          <div className="flex flex-wrap items-center justify-between gap-2">
            <p className="text-[12px] tabular-nums text-sec">Index: {ragSize ? `${plural(ragSize.fileCount, "file", "files")} · ${plural(ragSize.chunkCount, "passage", "passages")} · ${formatBytes(ragSize.bytes)}` : "…"}</p>
            <button type="button" disabled={op.isBusy("clear") || !ragSize || ragSize.chunkCount === 0} className="cloak-btn-secondary inline-flex items-center gap-1" onClick={() => void op.run("clear", async () => { searchSeqRef.current += 1; setRagSize(await cloakIpc.clearRagIndex()); await onRefreshRag(); setHits(null); onAnnounce("Cleared the folder index"); })}><Trash2 aria-hidden="true" className="h-3.5 w-3.5" />{op.isBusy("clear") ? "Clearing…" : "Clear Index"}</button>
          </div>
        )}
        <div className="space-y-3 border-t border-hairline pt-3">
          <form className="space-y-1.5" onSubmit={(e) => { e.preventDefault(); const q = query.trim(); if (!q) { searchSeqRef.current += 1; return setHits(null); } const seq = ++searchSeqRef.current; void op.run("search", async () => { const res = await cloakIpc.searchRag(q, 6); if (searchSeqRef.current === seq) setHits(res); }); }}>
            <label htmlFor="rag-search-input" className="text-[12.5px] font-semibold block">Search notes</label>
            <div className="flex gap-2"><input id="rag-search-input" type="search" value={query} onChange={(e) => setQuery(e.target.value)} disabled={!ragFolders.length} placeholder={ragFolders.length ? "Search words, #tags or [[links]]…" : "Add a folder to search it…"} className="cloak-input min-w-0 flex-1" /><button type="submit" disabled={op.isBusy("search") || !ragFolders.length || !query.trim()} className="cloak-btn-secondary shrink-0 inline-flex items-center gap-1.5"><Search aria-hidden="true" className="h-3.5 w-3.5" />{op.isBusy("search") ? "Searching…" : "Search"}</button></div>
          </form>
          {hits !== null && (
            <div className="space-y-2">{!hits.length ? <p className="text-[12px] text-muted">No matches for &ldquo;{query}&rdquo;.</p> : hits.map((h, idx) => (
              <article key={`${h.folderId}-${h.relativePath}-${h.citation}-${idx}`} className="cloak-subtle p-3 space-y-1.5">
                <div className="flex flex-wrap items-center justify-between gap-2"><div className="flex flex-wrap items-center gap-2 min-w-0"><code className="font-mono-cloak text-[11.5px] font-semibold min-w-0 truncate text-ink" title={`${h.relativePath}#${h.citation}`}>{h.relativePath}#{h.citation}</code>{h.title && <span className="text-[11.5px] text-sec">· {h.title}</span>}</div><span className="tabular-nums text-[11px] text-muted">Score {h.score.toFixed(2)}</span></div>
                <p className="text-[12.5px] leading-relaxed text-sec [overflow-wrap:anywhere]">{h.snippet}</p>
                {(h.tags.length > 0 || h.wikilinks.length > 0) && (
                  <div className="flex flex-wrap gap-1.5 pt-0.5">
                    <CollapsiblePills items={h.tags.map((t) => `#${t}`)} limit={4} className="flex flex-wrap gap-1.5" pillClassName="max-w-[200px] truncate rounded-full bg-ok-bg px-2 py-0.5 text-[11px] font-medium text-ok" />
                    <CollapsiblePills items={h.wikilinks.map((l) => `[[${l}]]`)} limit={4} className="flex flex-wrap gap-1.5" pillClassName="max-w-[200px] truncate rounded-full bg-hover px-2 py-0.5 text-[11px] text-sec" />
                  </div>
                )}
              </article>
            ))}</div>
          )}
        </div>
      </SectionCard>
      <Modal open={showManual} title="Add Folder" subtitle="Indexed on this PC. Skips .env files, private keys and .git." onClose={() => setShowManual(false)}>
        <form onSubmit={(e) => { e.preventDefault(); addByPath(manualPath); }} className="space-y-4">
          <FormRow label="Folder path" htmlFor="manual-rag-path" error={op.error}><input id="manual-rag-path" type="text" data-autofocus value={manualPath} onChange={(e) => setManualPath(e.target.value)} placeholder={platform === "linux" ? "/home/you/Documents/ObsidianVault" : "C:\\Users\\you\\Documents\\ObsidianVault"} className="cloak-input font-mono-cloak w-full" /></FormRow>
          <ConfirmActionBar confirmLabel="Index Folder" busyLabel="Indexing…" busy={op.isBusy("add")} submitType="submit" onCancel={() => setShowManual(false)} />
        </form>
      </Modal>
    </>
  );
}
