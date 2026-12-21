import { useCallback, useEffect, useRef, useState } from "react";
import { BookOpen, CheckCircle2, Copy, Download, FileCode2, FolderPlus, Gauge, HardDrive, Hash, Link2, MessageSquare, Pause, Pin, Play, Search, Server, ShieldAlert, ShieldCheck, Square, Trash2, X } from "lucide-react";
import { FREE_MEMORY_OPTS, RESPONSE_EFFORT_META, formatRelativeTime, type AppStateSnapshot, type DiscoveredLocalServerDto, type EncryptedKvCacheStatusDto, type EvaluatedMatrixModelDto, type ExtendedEvalSummaryDto, type FreeMemory, type GgufCatalogSnapshotDto, type GgufModelStatusDto, type HfRepoInspectionDto, type HfSearchResponseDto, type LocalModelCategory, type ManagedLlamaStatusDto, type ModelArtifactDto, type ModelUpdateInfoDto, type OfflineReadinessReportDto, type PinnedArtifactStoreDto, type PlatformIsolationPostureDto, type ProfileComparisonReportDto, type RagFolderDto, type RagHitDto, type RagIndexSize, type ResponseEffort, type RewordingModelDto, type UnfilteredAdapterDto, type UserModelOverridesReportDto } from "../types/cloak";
import { downloadWord, errText, formatBytes, formatGbValue, formatGib, formatInt } from "../lib/format";
export { downloadWord, formatBytesProgress } from "../lib/format";
import { useKeyedAsync, useSeqGuard } from "../lib/hooks";
import { cloakIpc, isTauriRuntime, pickFolderDialog, pickLocalFile, plural } from "../lib/ipc";
import { LOCAL_MODEL_CATEGORIES, externalDecisionLaunchCommands, isCatalogVisibleOnDesktop, isExternalDecisionModel, isFeatured32GbModel, isGgufRunnable, resolveLocalModelCategory, startManagedLlamaChecked, useModelDownloads } from "../lib/localModels";
import { moveRovingFocus } from "../lib/navigation";
import { fileManagerLabel } from "../lib/platform";
import { NON_SCIENTIFIC_CANDIDATES, SCIENTIFIC_CANDIDATES, UNCENSORED_CANDIDATES, candidateResources } from "../lib/modelCandidates";
import { checkSimpleModelDiskSpace, formatSmokeRunSummary } from "../lib/swarmClient";
import { ConfirmModal, CopySnippet, Disclosure, Modal, SegmentedControl, StatusPill } from "../components/Controls";
import { OutsideLink } from "../components/Feedback";
import { AlertBanner, CollapsiblePills, ConfirmActionBar, CopyablePathRow, FormRow, ItemRow, ModelProgressStrip, PaginatedList, RefreshButton, SectionCard, SettingRow, StatusNote, SubtlePanel, ToggleRow } from "../components/primitives";

const STANDARD_SERVERS = ["Ollama", "LM Studio", "llama-server", "vLLM", "SGLang", "Splash", "Jan"];
const ROLE_LABELS: Record<string, string> = { everyday: "Everyday", fastSmall: "Fast & small", codingTools: "Coding & tools", specialist: "Specialist" };
const GGUF_BADGE: Record<string, string> = { vision: "Vision", audio: "Audio", embeddings: "Embeddings", decision: "Decision", speculative: "Speculative", moe: "MoE" };
const CHECK_OUTCOME: Record<string, string> = { passed: "Passed", failed: "Failed", skipped: "Skipped", inconclusive: "Inconclusive" };
const MATRIX_STATUS_MSG: Record<string, string> = { offline: "Offline · Using local list", upToDate: "List unchanged", updated: "List updated" };
const VERDICT_META: Record<string, { cls: string; label: string }> = { supported: { cls: "text-ok", label: "Supported" }, experimental: { cls: "text-warn", label: "Experimental" }, unsupported: { cls: "text-sec", label: "Unsupported" }, metadataIncomplete: { cls: "text-warn", label: "Metadata incomplete" } };
const INLINE_LINK = "text-[11px] text-sec underline-offset-2 break-all";
const hostPort = (u: string) => { try { return new URL(u).host; } catch { return u; } };
const HfLink = ({ repo, label, className = "" }: { repo: string; label: string; className?: string }) => <OutsideLink href={`https://huggingface.co/${repo}`} label={repo} name={label} variant="inline" className={`${INLINE_LINK} font-mono-cloak ${className}`} />;
const PauseCancel = ({ name, onPause, onCancel }: { name: string; onPause: () => void; onCancel: () => void }) => (<><button type="button" aria-label={`Pause ${name}`} onClick={onPause} className="cloak-btn-secondary inline-flex items-center gap-1"><Pause aria-hidden="true" className="h-3 w-3" />Pause</button><button type="button" aria-label={`Cancel ${name}`} onClick={onCancel} className="cloak-btn-secondary inline-flex items-center gap-1"><X aria-hidden="true" className="h-3.5 w-3.5" />Cancel</button></>);
const DownloadBtn = ({ label, name, disabled, onClick, secondary = false }: { label: string; name: string; disabled?: boolean; onClick: () => void; secondary?: boolean }) => (
  <button type="button" aria-label={`${label} ${name}`} disabled={disabled} onClick={onClick} className={`${secondary ? "cloak-btn-secondary" : "cloak-btn-primary"} inline-flex items-center gap-1.5`}><Download aria-hidden="true" className="h-3.5 w-3.5" />{label}</button>
);
function runSeq<T>(op: ReturnType<typeof useKeyedAsync>, key: string, guard: ReturnType<typeof useSeqGuard>, seq: number, fn: () => Promise<T>, onOk: (val: T) => void, wrapErr?: (msg: string) => string) {
  return op.run(key, async () => {
    try { const val = await fn(); if (guard.isCurrent(seq)) onOk(val); }
    catch (e) { if (guard.isCurrent(seq)) throw (wrapErr ? new Error(wrapErr(errText(e))) : e); }
  });
}

interface LocalModelsProps {
  state: AppStateSnapshot;
  localServers: DiscoveredLocalServerDto[];
  onRefreshServers: () => Promise<DiscoveredLocalServerDto[]>;
  onStateUpdated: (next: AppStateSnapshot) => void;
  onOpenLocalChat: () => void;
  onOpenSwarm?: () => void;
  onOpenBio?: () => void;
  onAnnounce: (msg: string) => void;
  embedded?: boolean;
}

export function LocalModelsView({
  state, localServers, onRefreshServers, onStateUpdated, onOpenLocalChat, onOpenSwarm, onOpenBio, onAnnounce, embedded = false,
}: LocalModelsProps) {
  const [lastScannedAt, setLastScannedAt] = useState<string | null>(null), [disc, setDisc] = useState({ candidates: false, advanced: false });
  const [selectedCategory, setSelectedCategory] = useState<LocalModelCategory>("everydayAgentic");
  const [catalog, setCatalog] = useState<GgufCatalogSnapshotDto | null>(null), [loading, setLoading] = useState(true), [llama, setLlama] = useState<ManagedLlamaStatusDto | null>(null);
  const [cancelling, setCancelling] = useState<{ id: string; name: string } | null>(null), [rewording, setRewording] = useState<RewordingModelDto | null>(null), [updates, setUpdates] = useState<Record<string, ModelUpdateInfoDto>>({});
  const [updateState, setUpdateState] = useState(""), checkSeq = useSeqGuard();
  const [matrixAdded, setMatrixAdded] = useState<EvaluatedMatrixModelDto[]>([]), [matrixMsg, setMatrixMsg] = useState<string | null>(null), autoCheckedRef = useRef(false);
  const [meta, setMeta] = useState<{ rec: string[]; pin: string[]; ovr: UserModelOverridesReportDto | null; kv: EncryptedKvCacheStatusDto | null }>({ rec: [], pin: [], ovr: null, kv: null });
  const catOp = useKeyedAsync(), srvOp = useKeyedAsync(), rewOp = useKeyedAsync();

  const refreshCatalog = useCallback(async () => {
    try {
      const [e, l] = await Promise.all([cloakIpc.getLocalModelsEnhanced(), cloakIpc.getManagedLlamaStatus()]);
      setCatalog(e.catalog); setLlama(l); setMeta({ rec: e.recommendedModelIds ?? [], pin: e.pinnedModelIds ?? [], ovr: e.userOverrides ?? null, kv: e.kvCache ?? null });
      catOp.clearError();
    } catch (err) { catOp.setError(errText(err)); } finally { setLoading(false); }
  }, []);
  const refreshRewording = useCallback(async () => { try { setRewording(await cloakIpc.getRewordingModel()); } catch (err) { rewOp.setError(errText(err)); } }, []);
  useEffect(() => { void Promise.all([onRefreshServers(), refreshCatalog(), refreshRewording()]).then(() => setLastScannedAt(new Date().toLocaleTimeString()), (e) => srvOp.setError(errText(e))); }, [onRefreshServers, refreshCatalog, refreshRewording]);
  const { downloads: progress } = useModelDownloads(catalog, () => { void refreshRewording(); void refreshCatalog(); });

  const allModels = (catalog?.models ?? []).filter(isCatalogVisibleOnDesktop);
  const pinSet = new Set(meta.pin), recSet = new Set(meta.rec), isPinned = (m: GgufModelStatusDto) => Boolean(m.pinned || pinSet.has(m.id));
  const fitsMem = (m: GgufModelStatusDto) => catalog?.memoryGb == null || catalog.memoryGb >= m.needsMemoryGb;
  const sortAvailable = (list: GgufModelStatusDto[]) => [...list].sort((a, b) => Number(isPinned(b)) - Number(isPinned(a)) || Number(isFeatured32GbModel(b) && fitsMem(b)) - Number(isFeatured32GbModel(a) && fitsMem(a)));
  const installedModels = allModels.filter((m) => m.installed), availableAll = allModels.filter((m) => !m.installed);
  const availableByCategory: Record<LocalModelCategory, GgufModelStatusDto[]> = {
    fastDecisions: sortAvailable(availableAll.filter((m) => resolveLocalModelCategory(m) === "fastDecisions")),
    everydayAgentic: sortAvailable(availableAll.filter((m) => resolveLocalModelCategory(m) === "everydayAgentic")),
    smarterSlower: sortAvailable(availableAll.filter((m) => resolveLocalModelCategory(m) === "smarterSlower")),
    scientific: sortAvailable(availableAll.filter((m) => resolveLocalModelCategory(m) === "scientific")),
    uncensoredAbliterated: sortAvailable(
      availableAll.filter((m) => resolveLocalModelCategory(m) === "uncensoredAbliterated" || Boolean(m.unfiltered)),
    ),
  };
  const categoryCount = (cat: LocalModelCategory) =>
    cat === "scientific" ? availableByCategory.scientific.length + SCIENTIFIC_CANDIDATES.length
      : cat === "uncensoredAbliterated" ? availableByCategory.uncensoredAbliterated.length + UNCENSORED_CANDIDATES.length
      : availableByCategory[cat].length;
  const activeCategoryMeta = LOCAL_MODEL_CATEGORIES.find((c) => c.id === selectedCategory) ?? LOCAL_MODEL_CATEGORIES[1];
  const visibleAvailable = availableByCategory[selectedCategory];
  const tabCandidates =
    selectedCategory === "scientific"
      ? SCIENTIFIC_CANDIDATES
      : selectedCategory === "uncensoredAbliterated"
        ? UNCENSORED_CANDIDATES
        : [];
  const canCheckUpdates = state.securityProfile === "privateCloud" && !state.offlineSessionEnforced;
  const installedIds = installedModels.filter(m => !m.isUserOverride).map(m => m.id).sort().join("\n");
  useEffect(() => { setUpdates({}); setUpdateState(""); return checkSeq.invalidate; }, [canCheckUpdates, installedIds, checkSeq]);
  const runUpdateCheck = useCallback((announceResult: boolean) => {
    if (!canCheckUpdates || !installedIds) return;
    const seq = checkSeq.next();
    setUpdates({}); setUpdateState("");
    void runSeq(catOp, "updates", checkSeq, seq, () => cloakIpc.checkLocalModelUpdates().catch(() => null), (reports) => {
      let text = "Check failed · Try again";
      if (reports) {
        const map: Record<string, ModelUpdateInfoDto> = {};
        for (const u of reports) if (u.updateAvailable) map[u.modelId] = { ...u, deltaBytes: u.deltaBytes + (map[u.modelId]?.deltaBytes ?? 0) };
        setUpdates(map);
        const count = Object.keys(map).length, incomplete = !reports.length || reports.some((u) => !u.upstreamSha256);
        text = (count ? `Publisher changes (${count})` : incomplete ? "Check incomplete" : "No changes reported") + (incomplete ? " · Some publisher file hashes unavailable" : "");
      }
      setUpdateState(text);
      if (announceResult) onAnnounce(text);
    });
  }, [canCheckUpdates, installedIds, onAnnounce, checkSeq]);
  useEffect(() => { if (!loading && canCheckUpdates && installedIds && !autoCheckedRef.current) { autoCheckedRef.current = true; runUpdateCheck(false); } }, [loading, canCheckUpdates, installedIds, runUpdateCheck]);
  const refreshMatrixList = () => void catOp.run("matrix", async () => {
    const started = performance.now();
    setMatrixMsg(null);
    const res = await cloakIpc.refreshModelMatrix(allModels.map((m) => m.id)).catch(() => null);
    const wait = 450 - (performance.now() - started);
    if (wait > 0) await new Promise((r) => window.setTimeout(r, wait));
    if (res) { const addedSet = new Set(res.addedModelIds); setMatrixAdded(res.resolution.allowedModels.filter((m) => addedSet.has(m.model.id))); }
    const msg = (res?.status && MATRIX_STATUS_MSG[res.status]) ?? "Refresh unavailable · Using local list";
    setMatrixMsg(msg); onAnnounce(msg);
  });
  const isDownloading = (id: string) => id in progress || catOp.isBusy(`dl:${id}`);
  const anyDownloading = allModels.some((m) => isDownloading(m.id)), unfilteredModel = allModels.find((m) => m.unfiltered) ?? null;
  const builtInToStart = allModels.find((m) => m.recommended && m.installed && isGgufRunnable(m)) ?? allModels.find((m) => m.installed && isGgufRunnable(m)) ?? null, canUseBuiltIn = Boolean(llama?.running) || builtInToStart !== null;
  const llamaBusy = catOp.isBusy("llama"), kvBusy = catOp.isBusy("kv"), adapterBusy = catOp.isBusy("adapter");
  const llamaStop = llama?.stop ?? null, repairModel = llamaStop?.fix === "repair" && !catOp.isBusy(`dl:${llamaStop.modelId}`) ? (allModels.find((m) => m.id === llamaStop.modelId) ?? null) : null;

  const updateSetting = (patch: Parameters<typeof cloakIpc.updateSettings>[0]) => void cloakIpc.updateSettings(patch).then(onStateUpdated, (e) => catOp.setError(errText(e)));
  const pauseById = (id: string, label: string, onErr: (e: string) => void) => void cloakIpc.pauseGgufDownload(id).then((ok) => ok && onAnnounce(`Paused ${label}`), (e) => onErr(errText(e)));
  const runDownload = (key: string, fn: () => Promise<{ installed: boolean }>, label: string) => void catOp.run(key, async () => { try { if ((await fn()).installed) onAnnounce(`Downloaded and checked ${label}`); } finally { await refreshCatalog(); } });
  const downloadModel = (m: GgufModelStatusDto) => runDownload(`dl:${m.id}`, () => cloakIpc.downloadGgufModel(m.id), m.name);
  const downloadAdapter = (m: GgufModelStatusDto) => runDownload("adapter", () => cloakIpc.downloadUnfilteredAdapter(m.id), "the Unfiltered adapter");
  const bootManagedLlama = async (modelId: string, announce?: string) => {
    const { status, error } = await startManagedLlamaChecked(modelId);
    if (status) setLlama(status);
    if (error) { if (!status?.stop) throw error; return; }
    onStateUpdated(await cloakIpc.getAppState()); await onRefreshServers();
    onAnnounce(announce ?? status?.summary ?? "Started the local model");
  };
  const startLlama = (m: GgufModelStatusDto) => void catOp.run("llama", () => bootManagedLlama(m.id));
  const stopLlama = () => void catOp.run("llama", async () => { setLlama(await cloakIpc.stopManagedLlama()); await onRefreshServers(); onAnnounce("Stopped the local model"); });

  const renderUnfiltered = (model: GgufModelStatusDto, a: UnfilteredAdapterDto) => {
    const active = adapterBusy || isDownloading(a.id), prog = active ? progress[a.id] : undefined, bytes = prog?.downloadedBytes ?? a.downloadedBytes, size = formatBytes(a.totalBytes);
    const status = active ? `${downloadWord(prog?.phase)} · ${formatBytes(bytes)} of ${size}` : a.installed ? `Adapter downloaded · ${size}` : a.downloadedBytes > 0 ? `Paused · ${formatBytes(bytes)} of ${size}` : state.unfilteredLocal ? `Adapter needed · ${size}` : `${size} download`;
    return (
      <ToggleRow title="Unfiltered" checked={state.unfilteredLocal} description={<>Removes refusals, about 1.5% less accurate. Applies from its next start.<span className="block tabular-nums">{status} · <HfLink repo={a.repo} label="View the Unfiltered adapter on Hugging Face" /></span></>}
        badge={active ? <button type="button" aria-label="Pause the Unfiltered adapter" onClick={() => pauseById(a.id, "the Unfiltered adapter", catOp.setError)} className="cloak-btn-secondary inline-flex items-center gap-1"><Pause aria-hidden="true" className="h-3 w-3" />Pause</button> : state.unfilteredLocal && !a.installed ? <DownloadBtn label={a.downloadedBytes > 0 ? "Continue" : "Download"} name="the Unfiltered adapter" secondary onClick={() => downloadAdapter(model)} /> : undefined}
        onChange={(on) => void catOp.run("unfiltered", async () => { onStateUpdated(await cloakIpc.updateSettings({ unfilteredLocal: on })); if (on && !a.installed && !adapterBusy) downloadAdapter(model); })} />
    );
  };

  const renderModelCard = (model: GgufModelStatusDto) => {
    const running = llama?.running && llama.modelId === model.id, selected = model.installed && state.localServerUrl === null && state.defaultModel === model.name;
    const downloading = isDownloading(model.id), deleting = catOp.isBusy(`del:${model.id}`), prog = downloading ? progress[model.id] : undefined;
    const paused = !model.installed && !downloading && (Boolean(model.hasPartials) || model.downloadedBytes > 0), bytes = prog?.downloadedBytes ?? model.downloadedBytes;
    const phase = paused ? "paused" : (prog?.phase ?? "downloading"), word = downloadWord(phase);
    const pinned = isPinned(model), update = updates[model.id], rawBadges = (model.ggufCapabilities ?? []).filter((c) => c in GGUF_BADGE);
    const ggufBadges = model.hasVisionMmproj && !rawBadges.includes("vision") ? [...rawBadges, "vision"] : rawBadges;
    const shownCaps = new Set(ggufBadges.map((c) => GGUF_BADGE[c].toLowerCase()));
    const metaTip = [model.quant, model.sha256Prefix ? `SHA-256: ${model.sha256Prefix}` : ""].filter(Boolean).join(" · ") || undefined;
    const deleteModel = () => void catOp.run(`del:${model.id}`, async () => { await cloakIpc.deleteGgufModel(model.id); await refreshCatalog(); onAnnounce(`Deleted ${model.name} from this PC`); });
    const chatWithModel = () => void catOp.run(`chat:${model.id}`, async () => { onStateUpdated(await cloakIpc.setLocalServer(null, model.name)); onAnnounce(`Using built-in model ${model.name}`); onOpenLocalChat(); });
    const runnable = Boolean(catalog?.llamaServerAvailable) && isGgufRunnable(model);
    const externalDecision = isExternalDecisionModel(model);
    const launchCmds = externalDecision ? externalDecisionLaunchCommands(model, catalog?.modelsDir) : null;
    const diskCheck = !model.installed ? checkSimpleModelDiskSpace(model.totalBytes, model.downloadedBytes, catalog?.freeDiskBytes ?? null) : null;
    const diskBlocked = diskCheck?.status === "insufficient";
    return (
      <div key={model.id} className={`rounded-[8px] p-3.5 space-y-2.5 border ${running || selected ? "bg-subtle border-strong" : "bg-card border-hairline"}`}>
        <div className="flex flex-wrap items-start justify-between gap-3">
          <div className="min-w-0 flex-1 space-y-1">
            <div className="flex flex-wrap items-center gap-x-2 gap-y-1">
              <span className="text-[11px] font-semibold uppercase tracking-[0.05em] text-muted">{ROLE_LABELS[model.role] ?? model.role}</span><span className="text-[13.5px] font-semibold [overflow-wrap:anywhere]" title={metaTip}>{model.name}</span>
              {!externalDecision && (model.recommended || model.hardwareRecommended || recSet.has(model.id)) && <span className="text-[11px] font-medium text-ok">Recommended</span>}{model.isUserOverride && <span className="rounded bg-subtle px-1.5 py-0.5 text-[10.5px] font-medium text-sec" title="From custom model list">Custom</span>}
              {update?.updateAvailable && <StatusPill tone="amber">Update available{update.deltaBytes > 0 && " · " + formatBytes(update.deltaBytes)}</StatusPill>}{!fitsMem(model) && <span className="inline-flex" title="Needs more memory than this PC has"><StatusPill tone="amber">Needs {formatGbValue(model.needsMemoryGb)} RAM</StatusPill></span>}{running && <StatusPill tone="green" icon={<CheckCircle2 aria-hidden="true" className="h-3 w-3" />}>Running</StatusPill>}
            </div>
            {!model.isUserOverride && <p className="text-[11.5px] text-sec [overflow-wrap:anywhere]" title={metaTip}><HfLink repo={model.repo} label={`View ${model.name} on Hugging Face`} /></p>}
            {externalDecision && (
              <p className="text-[11.5px] font-medium text-sec [overflow-wrap:anywhere]">
                {model.externalRuntimeNote ?? "NVIDIA Blackwell GPU · vLLM / SGLang · /v1/systemone"} — not runnable in built-in llama.cpp; Cloak auto-discovers loopback /v1/systemone & /v1/decisions servers.
              </p>
            )}
          </div>
          <div className="flex shrink-0 flex-wrap items-center gap-1.5">
            <button type="button" disabled={catOp.isBusy(`pin:${model.id}`)} aria-label={`${pinned ? "Unpin" : "Pin"} ${model.name}`} title={pinned ? "Unpin favorite" : "Pin to top"} onClick={() => void catOp.run(`pin:${model.id}`, async () => { const next = await cloakIpc.togglePinLocalModel(model.id); setMeta((p) => ({ ...p, pin: next })); onAnnounce(`${next.includes(model.id) ? "Pinned" : "Unpinned"} ${model.name}`); await refreshCatalog(); })} className={`cloak-btn-secondary inline-flex items-center gap-1 ${pinned ? "border-strong text-ink" : ""}`}><Pin aria-hidden="true" className="h-3 w-3" />{pinned ? "Pinned" : "Pin"}</button>
            {model.installed ? <>
              {!externalDecision && <>
                <button type="button" aria-label={`Chat with ${model.name}`} disabled={!runnable || catOp.isBusy(`chat:${model.id}`)} title={catalog?.llamaServerAvailable ? `Select ${model.name} and start a Local Chat.` : "Engine unavailable"} onClick={chatWithModel} className="cloak-btn-primary inline-flex items-center gap-1"><MessageSquare aria-hidden="true" className="h-3 w-3" />Chat</button>
                {running ? <button type="button" disabled={llamaBusy} onClick={stopLlama} className="cloak-btn-secondary inline-flex items-center gap-1"><Square aria-hidden="true" className="h-3 w-3" />Stop</button> : <button type="button" aria-label={`Start ${model.name}`} disabled={llamaBusy || !runnable} title={catalog?.llamaServerAvailable ? "Start this model in the background" : "Engine unavailable"} onClick={() => startLlama(model)} className="cloak-btn-secondary inline-flex items-center gap-1"><Play aria-hidden="true" className="h-3 w-3" />Start</button>}
              </>}
              {externalDecision && <span className="text-[11.5px] font-medium text-ok px-1">Staged on disk</span>}
              <button type="button" disabled={deleting || running} aria-label={`Delete ${model.name}`} title={running ? "Stop the model before deleting it" : "Delete from this PC"} onClick={deleteModel} className="cloak-btn-secondary inline-flex items-center gap-1"><Trash2 aria-hidden="true" className="h-3.5 w-3.5" />{deleting ? "Deleting…" : "Delete"}</button>
            </> : downloading ? <PauseCancel name={model.name} onPause={() => pauseById(model.id, model.name, catOp.setError)} onCancel={() => setCancelling(model)} /> : <>
              <DownloadBtn label={paused || model.downloadedBytes > 0 ? "Continue" : "Download"} name={model.name} disabled={anyDownloading || diskBlocked} onClick={() => downloadModel(model)} />
              {paused && <button type="button" disabled={deleting} aria-label={`Cancel ${model.name}`} onClick={deleteModel} className="cloak-btn-secondary inline-flex items-center gap-1"><Trash2 aria-hidden="true" className="h-3.5 w-3.5" />{deleting ? "Cancelling…" : "Cancel"}</button>}
            </>}
          </div>
        </div>
        {diskCheck?.status === "insufficient" && !downloading && (
          <p className="text-[11.5px] tabular-nums text-warn">Not enough free disk space: needs {formatBytes(diskCheck.requiredBytes)} (including verification headroom), only {formatBytes(diskCheck.availableBytes)} free.</p>
        )}
        <div className="flex flex-wrap items-center justify-between gap-2 pt-0.5 text-[11.5px]">
          {!model.installed && (downloading || paused) ? <div className="min-w-0 w-full sm:min-w-[200px] flex-1"><ModelProgressStrip phase={phase} downloadedBytes={bytes} totalBytes={model.totalBytes} label={`${word} ${model.name}`} /></div> : <div className="flex flex-wrap items-center gap-4 tabular-nums text-sec"><span className="inline-flex items-center gap-1"><HardDrive aria-hidden="true" className="h-3.5 w-3.5" />Download: <strong>{formatGbValue(model.downloadGb)}</strong></span><span>{externalDecision ? "VRAM:" : "Memory:"} <strong>{formatGbValue(model.workingMemoryGb)}</strong>{model.downloadGb > model.workingMemoryGb * 2 && " (SSD-streamed Engram)"}</span><span>Tested context: <strong>{model.testedContext}</strong></span></div>}
          <div className="flex flex-wrap items-center gap-1.5">
            {ggufBadges.map((c) => <span key={`gguf-${c}`} className={`rounded-full px-2 py-0.5 text-[11px] font-medium ${c === "vision" || c === "audio" ? "bg-ok-bg text-ok" : "bg-subtle border border-hairline text-ink"}`}>{GGUF_BADGE[c]}</span>)}
            <CollapsiblePills items={model.capabilities.filter((c) => !shownCaps.has(c.trim().toLowerCase()))} limit={4} className="flex flex-wrap items-center gap-1.5" pillClassName="max-w-[200px] truncate rounded-full bg-hover px-2 py-0.5 text-[11px] font-medium text-sec" />
          </div>
        </div>
        {launchCmds && (
          <div className="space-y-1.5 pt-1 border-t border-hairline">
            <CopySnippet value={launchCmds.vllm} label="vLLM launch command" onCopied={onAnnounce} />
            <p className="text-[11px] text-muted [overflow-wrap:anywhere]">Or with SGLang: <code className="font-mono-cloak select-all">{launchCmds.sglang}</code></p>
          </div>
        )}
      </div>
    );
  };
  const rewUnderWay = Boolean(rewording && (rewOp.busy || rewording.state === "downloading"));
  const rewProg = rewording && rewUnderWay ? progress[rewording.id] : undefined;
  const rewPaused = Boolean(rewording && rewording.state === "notInstalled" && !rewUnderWay && rewording.downloadedBytes > 0);
  const rewPhase = rewPaused ? "paused" : (rewProg?.phase ?? "downloading");

  return (
    <div className={`${embedded ? "space-y-5" : "mx-auto max-w-[860px] space-y-5 pb-8"} select-text`}>
      {!embedded && <header className="space-y-1"><h1 className="text-[22px] font-semibold tracking-tight">Local Models</h1></header>}
      <SectionCard headingId="gguf-catalog-heading" title="Built-in Models"
        subtitle={[catalog?.gpuBackend ?? "Detecting GPU…", catalog?.memoryGb != null ? `${catalog.memoryGb} GB RAM` : null, catalog?.freeDiskBytes != null ? `${formatGib(catalog.freeDiskBytes)} free` : null, catalog?.llamaServerAvailable ? "Engine ready" : null].filter(Boolean).join(" · ")}
        badge={catalog && !catalog.llamaServerAvailable ? <StatusPill tone="amber">Engine unavailable</StatusPill> : undefined}
        className="p-5 space-y-4" actions={<span title="Compare the publisher’s files on Hugging Face with the versions in this Cloak release."><RefreshButton busy={catOp.isBusy("updates")} disabled={!canCheckUpdates || !installedIds} label="Check Updates" busyLabel="Checking…" onClick={() => runUpdateCheck(true)} /></span>}>
        {llama && (
          <SubtlePanel className="flex min-h-[54px] items-center justify-between gap-3 px-3.5 py-2.5 text-[12.5px]">
            <div className="flex items-center gap-2 min-w-0"><span aria-hidden="true" className={`h-2 w-2 shrink-0 rounded-full ${llamaStop ? "bg-warn" : llama.running ? "bg-ok" : "bg-muted"}`} />{llamaStop ? <p className="min-w-0 leading-4 line-clamp-2" title={`${llamaStop.title} ${llamaStop.remedy}`}><span className="font-medium">{llamaStop.title}</span> <span className="text-sec">{llamaStop.remedy}</span></p> : <span className="min-w-0 truncate" title={llama.summary}>{llama.summary}</span>}</div>
            <div className="flex shrink-0 items-center gap-2">
              {repairModel && (<><button type="button" onClick={() => void cloakIpc.showGgufModel(repairModel.id).catch((e) => catOp.setError(errText(e)))} className="cloak-btn-secondary shrink-0">Show in {fileManagerLabel(state.platform)}</button><button type="button" disabled={catOp.hasBusyPrefix("dl:")} onClick={() => downloadModel(repairModel)} className="cloak-btn-primary shrink-0">Repair Model</button></>)}
              {llama.running && <button type="button" disabled={llamaBusy} onClick={stopLlama} className="cloak-btn-secondary inline-flex shrink-0 items-center gap-1"><Square aria-hidden="true" className="h-3 w-3" />Stop Model</button>}
            </div>
          </SubtlePanel>
        )}
        <SettingRow label="Thinking Depth" desc={<span className="block truncate" title={RESPONSE_EFFORT_META[state.responseEffort].detail}>{RESPONSE_EFFORT_META[state.responseEffort].detail}</span>}><div className="w-[300px] max-w-full"><SegmentedControl<ResponseEffort> ariaLabel="Thinking depth" value={state.responseEffort} onChange={(responseEffort) => updateSetting({ responseEffort })} options={(Object.keys(RESPONSE_EFFORT_META) as ResponseEffort[]).map((v) => ({ value: v, label: RESPONSE_EFFORT_META[v].title }))} /></div></SettingRow>
        <SettingRow label="Free Memory" desc={<span className="block truncate" title="Unloads the model after idle time. Applies from its next start.">Unloads the model after idle time. Applies from its next start.</span>}><div className="w-[300px] max-w-full"><SegmentedControl<FreeMemory> ariaLabel="Free memory" value={state.freeMemory} onChange={(freeMemory) => updateSetting({ freeMemory })} options={FREE_MEMORY_OPTS} /></div></SettingRow>
        {unfilteredModel?.unfiltered && renderUnfiltered(unfilteredModel, unfilteredModel.unfiltered)}
        <StatusNote error={catOp.error} className="text-[12.5px]" />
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
          <div className="space-y-3">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <p className="text-[11.5px] font-semibold uppercase tracking-[0.05em] text-muted">
                Available to Install (
                {formatInt(availableAll.length + SCIENTIFIC_CANDIDATES.length + UNCENSORED_CANDIDATES.length)})
              </p>
              <div className="flex flex-wrap items-center gap-2">
                {matrixMsg && <span className="text-[11.5px] font-medium text-sec">{matrixMsg}</span>}
                <RefreshButton busy={catOp.isBusy("matrix")} label="Refresh List" busyLabel="Refreshing…" onClick={refreshMatrixList} className="cloak-btn-secondary py-0.5 px-2 text-[11.5px]" />
              </div>
            </div>
            <div
              role="tablist"
              aria-label="Available local model categories"
              onKeyDown={(e) => moveRovingFocus(e, "tab", (idx) => { const next = LOCAL_MODEL_CATEGORIES[idx]; if (next) setSelectedCategory(next.id); })}
              className="flex flex-wrap gap-1.5"
            >
              {LOCAL_MODEL_CATEGORIES.map((cat) => {
                const active = selectedCategory === cat.id;
                const count = categoryCount(cat.id);
                return (
                  <button
                    key={cat.id}
                    id={`local-models-tab-${cat.id}`}
                    type="button"
                    role="tab"
                    aria-selected={active}
                    aria-controls={`local-models-panel-${cat.id}`}
                    tabIndex={active ? 0 : -1}
                    onClick={() => setSelectedCategory(cat.id)}
                    className={`inline-flex items-center gap-1.5 rounded-[7px] px-2.5 py-1.5 text-[12px] font-medium cursor-pointer transition-colors duration-150 focus-visible:outline-2 focus-visible:outline-offset-2 ${active ? "bg-cta text-cta-text shadow-[0_1px_2px_rgba(0,0,0,0.12)]" : "bg-subtle text-sec border border-hairline hover:text-ink"}`}
                  >
                    <span>{cat.label}</span>
                    <span className={`tabular-nums rounded-full px-1.5 py-0.25 text-[10.5px] font-semibold ${active ? "bg-cta-text/15 text-cta-text" : "bg-hover text-muted"}`}>{formatInt(count)}</span>
                  </button>
                );
              })}
            </div>
            <p className="text-[12px] text-sec">{activeCategoryMeta.description}</p>
            {matrixAdded.map((item) => (
              <div key={`new-${item.model.id}`} className="rounded-[8px] border border-info/50 bg-info-bg/40 p-3 space-y-1">
                <ItemRow className="" primary={<span className="text-[13px] font-semibold">{item.model.displayName}</span>}
                  badge={<><span className="text-[11px] font-semibold uppercase text-ok">New</span><span className="text-[11.5px] text-sec tabular-nums">{item.fitNote}</span></>}
                  actions={<HfLink repo={item.model.repo} label={`View ${item.model.displayName} on Hugging Face`} className="text-[11.5px]" />} />
                <p className="text-[12px] text-sec">{item.model.summary}</p>
              </div>
            ))}
            <div
              id={`local-models-panel-${selectedCategory}`}
              role="tabpanel"
              aria-labelledby={`local-models-tab-${selectedCategory}`}
              className="space-y-2.5"
            >
              {visibleAvailable.map(renderModelCard)}
              {tabCandidates.map((m) => {
                const fits = catalog?.memoryGb == null || catalog.memoryGb >= m.needsMemoryGb;
                return (
                  <div key={m.id} className={`rounded-[8px] border border-hairline bg-card p-3.5 space-y-1.5 ${fits ? "" : "opacity-80"}`}>
                    <div className="flex flex-wrap items-start justify-between gap-2">
                      <div className="min-w-0 flex-1 space-y-0.5">
                        <div className="flex flex-wrap items-center gap-x-2 gap-y-1">
                          <span className="text-[13.5px] font-semibold [overflow-wrap:anywhere]">{m.name}</span>
                          {!fits && <span className="text-[11px] font-medium text-warn">Needs ≥{formatGbValue(m.needsMemoryGb)} RAM</span>}
                        </div>
                        <p className="text-[11.5px] tabular-nums text-sec">{candidateResources(m)} · {m.engine}</p>
                      </div>
                      {onOpenBio && ["bioemu2-mlx", "esmc-300m", "esm2-650m-mlx"].includes(m.id) && (
                        <button type="button" className="cloak-btn-secondary text-[11.5px]" onClick={() => onOpenBio?.()}>
                          Open in Bio Workbench
                        </button>
                      )}
                      <HfLink repo={m.repo} label={`View ${m.repo} on Hugging Face`} className="text-[11.5px] shrink-0" />
                    </div>
                    <p className="text-[12px] text-muted">{m.evidence}</p>
                  </div>
                );
              })}
              {visibleAvailable.length === 0 && tabCandidates.length === 0 && (
                <p className="text-[12.5px] text-sec">All built-in {activeCategoryMeta.label} models are already installed above.</p>
              )}
            </div>
          </div>
          <Disclosure title="Advanced · Custom Models & Memory Cache" subtitle={meta.ovr?.diagnostics.length ? plural(meta.ovr.diagnostics.length, "issue", "issues") : "Custom list & encrypted cache"} open={disc.advanced} onToggle={() => setDisc((p) => ({ ...p, advanced: !p.advanced }))}>
            <div className="space-y-3.5">
              <SubtlePanel className="space-y-2.5">
                <ItemRow className="" primary={<span className="text-[13px]" title="models.user.toml">Custom Model List</span>}
                  secondary="Add your own local model files or adjust context and memory settings."
                  actions={<><button type="button" onClick={() => void refreshCatalog()} className="cloak-btn-secondary">Reload</button><button type="button" onClick={() => void catOp.run("ovr", async () => { const ovr = await cloakIpc.openUserModelOverrides(); setMeta((p) => ({ ...p, ovr })); onAnnounce("Opened custom model list"); })} className="cloak-btn-primary inline-flex items-center gap-1.5"><FileCode2 aria-hidden="true" className="h-3.5 w-3.5" />Edit Custom List</button></>} />
                {meta.ovr?.path && <CopyablePathRow label="Custom model list path" path={meta.ovr.path} onAnnounce={onAnnounce} extra={<span className="shrink-0 text-[11px] text-muted">· {plural(meta.ovr.overrides.length, "entry", "entries")}</span>} />}
                {(meta.ovr?.diagnostics.length ?? 0) > 0 && <AlertBanner tone={meta.ovr!.diagnostics.some((d) => d.severity === "error") ? "err" : "warn"} title="Custom model list issues" icon={<ShieldAlert aria-hidden="true" className="h-4 w-4" />}><ul className="space-y-0.5 font-mono-cloak text-[11px] [overflow-wrap:anywhere]">{meta.ovr!.diagnostics.map((d, i) => <li key={`${d.line}-${d.key}-${i}`}>L{d.line} [{d.severity}] {d.key}: {d.message}</li>)}</ul></AlertBanner>}
              </SubtlePanel>
              {meta.kv && (
                <SubtlePanel className="space-y-2.5">
                  <ItemRow className="" primary={<span className="text-[13px]" title="Encrypted KV prefix cache (XChaCha20-Poly1305)">Encrypted Memory Cache</span>}
                    secondary={<span className="tabular-nums">Mode: <strong>{meta.kv.mode === "sealed" ? "Saved across restarts" : "Cleared on quit"}</strong> · {plural(meta.kv.entryCount, "cached prompt", "cached prompts")} · {formatBytes(meta.kv.usedBytes)} / {formatBytes(meta.kv.maxBytes)}</span>}
                    actions={<button type="button" disabled={kvBusy} onClick={() => void catOp.run("kv", async () => { const res = await cloakIpc.shredKvCache(); setMeta((p) => ({ ...p, kv: res.status })); onAnnounce(`Cleared ${plural(res.shreddedCount, "cached entry", "cached entries")}`); })} className="cloak-btn-secondary inline-flex items-center gap-1"><Trash2 aria-hidden="true" className="h-3.5 w-3.5" />{kvBusy ? "Clearing…" : "Clear Cache"}</button>} />
                  <ToggleRow title="Keep encrypted cache after restart" description="By default, cached prompt memory is wiped when you quit, delete a chat, or trigger Emergency Lock. Turn this on to keep it encrypted with your OS vault." checked={meta.kv.mode === "sealed"} disabled={kvBusy} onChange={(s) => void catOp.run("kv", async () => { const kv = await cloakIpc.setKvCachePersistent(s); setMeta((p) => ({ ...p, kv })); onAnnounce(s ? "Encrypted memory cache will persist across restarts" : "Encrypted memory cache will clear on quit"); })} bordered />
                </SubtlePanel>
              )}
            </div>
          </Disclosure>
          <Disclosure title="Candidates" subtitle={plural(NON_SCIENTIFIC_CANDIDATES.length, "model", "models")} open={disc.candidates} onToggle={() => setDisc((p) => ({ ...p, candidates: !p.candidates }))}>
            <ul className="space-y-3">{NON_SCIENTIFIC_CANDIDATES.map((m) => {
              const fits = catalog?.memoryGb == null || catalog.memoryGb >= m.needsMemoryGb;
              return (
                <li key={m.id} className={`space-y-0.5 ${fits ? "" : "opacity-78"}`}>
                  <div className="flex flex-wrap items-center gap-x-2 gap-y-0.5">
                    <span className="text-[13px] font-medium [overflow-wrap:anywhere]">{m.name}</span>
                    <span className={`text-[11px] font-medium ${m.experimental ? "text-warn" : "text-muted"}`}>{m.experimental ? "Experimental" : "Under review"}</span>
                    {!fits && <span className="text-[11px] font-medium text-warn">Needs ≥{formatGbValue(m.needsMemoryGb)}</span>}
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
        {catalog?.modelsDir && <CopyablePathRow label="Models folder" path={catalog.modelsDir} onAnnounce={onAnnounce} />}
      </SectionCard>

      <ModelStudioSection state={state} localServers={localServers} onStateUpdated={onStateUpdated} onOpenSwarm={onOpenSwarm} onAnnounce={onAnnounce} />

      <SectionCard headingId="rewriter-heading" title="Prompt Rewriter" className="p-5 space-y-4">
        {rewording && (
          <div className="rounded-[8px] border border-hairline bg-card p-3.5 space-y-2.5">
            <ItemRow className="items-start" primary={<span className="text-[13.5px] font-semibold">{rewording.name}</span>}
              badge={rewording.state === "installed" ? <span className="text-[11.5px] font-medium text-ok">Ready</span> : undefined}
              secondary={rewording.blocked || undefined}
              actions={rewUnderWay ? <PauseCancel name={rewording.name} onPause={() => pauseById(rewording.id, rewording.name, rewOp.setError)} onCancel={() => setCancelling(rewording)} /> : rewording.state === "notInstalled" ? (
                <DownloadBtn label={rewPaused ? "Continue" : "Download"} name={rewording.name} disabled={rewording.blocked !== null} onClick={() => void rewOp.run("dl", async () => { try { const res = await cloakIpc.downloadRewordingModel(); setRewording(res); if (res.state === "installed") onAnnounce(`Downloaded and checked ${rewording.name}`); } catch (err) { await refreshRewording(); throw err; } })} />
              ) : undefined} />
            {rewUnderWay || rewPaused ? <ModelProgressStrip phase={rewPhase} downloadedBytes={rewProg?.downloadedBytes ?? rewording.downloadedBytes} totalBytes={rewording.totalBytes} label={`${downloadWord(rewPhase)} ${rewording.name}`} /> : <div className="flex flex-wrap items-center gap-4 pt-0.5 text-[11.5px] tabular-nums text-sec"><span className="inline-flex items-center gap-1"><HardDrive aria-hidden="true" className="h-3.5 w-3.5" />Download: <strong>{formatBytes(rewording.totalBytes)}</strong></span><span>Memory: <strong>{formatGbValue(rewording.needsMemoryGb)}</strong></span></div>}
          </div>
        )}
        <StatusNote error={rewOp.error} className="text-[12.5px]" />
        <p className="text-[12px] text-sec">Rewords your messages on this PC before they go to zkAPI, Boundless or Venice. Not used for Local AI chats.</p>
      </SectionCard>

      <SectionCard headingId="loopback-heading" title="Local Servers" className="p-5 space-y-4" actions={<>
        {state.localServerUrl !== null && <>
          {!canUseBuiltIn && <span className="text-[12px] text-muted">Download a model first</span>}
          <button type="button" disabled={!canUseBuiltIn || srvOp.isBusy("builtin") || llamaBusy} className="cloak-btn-secondary" onClick={() => void srvOp.run("builtin", async () => {
            if (llama?.running && llama.modelName) { onStateUpdated(await cloakIpc.setLocalServer(null, llama.modelName)); await onRefreshServers(); onAnnounce(`Using built-in model ${llama.modelName}`); }
            else if (builtInToStart) await bootManagedLlama(builtInToStart.id, `Using built-in model ${builtInToStart.name}`);
          })}>Use Built-in</button>
        </>}
        <RefreshButton busy={srvOp.isBusy("scan")} label="Rescan" busyLabel="Scanning…" onClick={() => void srvOp.run("scan", async () => { const found = await onRefreshServers(); setLastScannedAt(new Date().toLocaleTimeString()); onAnnounce(found.length ? `Found ${plural(found.length, "local AI server", "local AI servers")}` : "No local AI servers found"); })} />
      </>}>
        <p className="text-[12px] text-sec">Looks only on this PC, never your network or the internet. {lastScannedAt ? `Last scanned at ${lastScannedAt}.` : ""}</p>
        <StatusNote error={srvOp.error} className="text-[12.5px]" />
        {!localServers.length ? (
          <SubtlePanel className="p-4 space-y-2.5"><p className="text-[13px] font-medium">No local AI server found yet.</p><p className="text-[12px] text-sec">Start one of these apps, then click <strong>Rescan</strong> to use its models in Chat and Connected Apps for $0:</p><div className="flex flex-wrap gap-2 pt-0.5">{STANDARD_SERVERS.map((n) => <span key={n} className="inline-flex items-center rounded-[6px] border border-hairline bg-card px-2.5 py-1 text-[11.5px] font-medium">{n}</span>)}</div></SubtlePanel>
        ) : (
          <div className="space-y-2.5">{localServers.map((srv) => (
            <div key={`${srv.kind}-${srv.baseUrl}`} className={`rounded-[8px] border p-3.5 space-y-2.5 ${srv.active ? "bg-subtle border-strong" : "bg-card border-hairline"}`}>
              <ItemRow className="" primary={<span className="inline-flex items-center gap-2 text-[13.5px] font-semibold"><Server aria-hidden="true" className="h-4 w-4 shrink-0 text-sec" />{srv.kind}</span>}
                badge={<><span className="text-[11.5px] font-medium text-ok">{srv.active ? "Active" : "Live"}</span>{srv.executionLocality !== "verifiedOnDevice" && <StatusPill tone="amber">External API · locality unverified</StatusPill>}<code className="font-mono-cloak tabular-nums rounded-[5px] border border-hairline bg-subtle px-2 py-0.5 text-[11.5px] text-sec">{hostPort(srv.baseUrl)}</code></>}
                actions={<span className="tabular-nums text-[11.5px] text-muted">{plural(srv.models.length, "model", "models")}</span>} />
              {srv.localityNote && <p className="text-[11.5px] text-sec">{srv.localityNote}</p>}
              {!srv.models.length ? <p className="text-[12px] text-muted">This server has no models loaded yet.</p> : (
                <div className="flex flex-wrap gap-2">{srv.models.map((m) => {
                  const active = srv.active && state.defaultModel === m, key = `${srv.baseUrl}::${m}`, busy = srvOp.isBusy(key);
                  return (
                    <div key={m} className={`inline-flex max-w-full min-w-0 items-center gap-2 rounded-[7px] border bg-card pl-2.5 pr-1.5 py-1 text-[12px] ${active ? "border-ok-border" : "border-hairline"}`}>
                      <code className="font-mono-cloak min-w-0 truncate" title={m}>{m}</code>
                      <button type="button" disabled={active || busy} className={`${active ? "cloak-btn-secondary" : "cloak-btn-primary"} shrink-0 py-0.5 px-2 text-[11px]`} onClick={() => void srvOp.run(key, async () => { onStateUpdated(await cloakIpc.setLocalServer(srv.baseUrl, m)); await onRefreshServers(); onAnnounce(`Switched Local AI to ${m} on ${hostPort(srv.baseUrl)}`); })}>{active ? "In use" : busy ? "Switching…" : "Use model"}</button>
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

function ModelStudioSection({ state, localServers, onStateUpdated, onOpenSwarm, onAnnounce }: {
  state: AppStateSnapshot; localServers: DiscoveredLocalServerDto[];
  onStateUpdated: (next: AppStateSnapshot) => void; onOpenSwarm?: () => void; onAnnounce: (msg: string) => void;
}) {
  const [hf, setHf] = useState({ repo: "", query: "", inspection: null as HfRepoInspectionDto | null, cand: "", searchRes: null as HfSearchResponseDto | null });
  const [pins, setPins] = useState<PinnedArtifactStoreDto | null>(null), [posture, setPosture] = useState<PlatformIsolationPostureDto | null>(null);
  const [readiness, setReadiness] = useState<OfflineReadinessReportDto | null>(null), [extSummary, setExtSummary] = useState<Record<string, ExtendedEvalSummaryDto>>({});
  const [recipe, setRecipe] = useState({ open: false, draft: "" }), [msg, setMsg] = useState<string | null>(null);
  const [cmp, setCmp] = useState({ open: false, prompt: "Summarize the trade-offs of running local quantized models in 3 bullet points.", baseId: "", candId: "", report: null as ProfileComparisonReportDto | null });
  const op = useKeyedAsync(), offline = Boolean(state.offlineSessionEnforced), onlineAllowed = !offline && state.securityProfile === "privateCloud";

  const refreshPins = useCallback(async () => { try { setPins(await cloakIpc.listPinnedModelArtifacts()); } catch { /* preview */ } }, []);
  useEffect(() => { void refreshPins(); void cloakIpc.getPlatformIsolationPosture().then(setPosture).catch(() => undefined); }, [refreshPins]);

  const runPinOp = (key: string, fn: () => Promise<{ pins?: PinnedArtifactStoreDto; msg?: string; announce?: string } | void>) =>
    void op.run(key, async () => {
      setMsg(null);
      const res = await fn();
      if (res?.pins) setPins(res.pins);
      if (res?.msg) setMsg(res.msg);
      if (res?.announce) onAnnounce(res.announce);
    });
  const inspectRepo = (ref: string, preferred?: string | null) => {
    const trimmed = ref.trim();
    if (!trimmed || !onlineAllowed) return;
    runPinOp("inspect", async () => { const inspection = await cloakIpc.inspectHfGgufRepo(trimmed, preferred ?? null); setHf((p) => ({ ...p, inspection, cand: inspection.selectedCandidateId ?? "" })); });
  };
  const importLocal = async () => {
    op.clearError(); setMsg(null);
    const picked = await pickLocalFile("Import Local GGUF", ["gguf"]);
    if (!picked) return;
    runPinOp("local", async () => { const art = await cloakIpc.inspectLocalGguf(picked); return { pins: await cloakIpc.pinModelArtifact(art), msg: `Pinned ${art.displayName} side-by-side (local file verified offline).`, announce: `Pinned ${art.displayName}` }; });
  };
  const verdict = (s: string) => VERDICT_META[s] ?? { cls: "text-warn", label: s };
  const activeSmokeServer = localServers.find((s) => s.active && s.models.length > 0) ?? localServers.find((s) => s.models.length > 0) ?? null;
  const inspection = hf.inspection, inspVerdict = inspection ? verdict(inspection.compatibility.status) : null, inspArt = inspection?.selectedArtifact ?? null;
  const inspCand = inspection?.candidates.find((c) => c.id === (hf.cand || inspection.selectedCandidateId)) ?? null;
  const baseArtifactId = cmp.baseId || pins?.artifacts[0]?.artifactId || "", candArtifactId = cmp.candId || pins?.artifacts[1]?.artifactId || "";

  return (
    <SectionCard headingId="studio-heading" title="Import & Test Custom Models" className="p-5 space-y-4" actions={<>
      <button type="button" disabled={op.busy} onClick={() => void op.run("readiness", async () => setReadiness(await cloakIpc.checkLocalOfflineReadiness("Local chat & notes", false, false)))} className="cloak-btn-secondary inline-flex items-center gap-1.5"><ShieldCheck aria-hidden="true" className="h-3.5 w-3.5" />{op.isBusy("readiness") ? "Checking…" : "Offline Check"}</button>
      <button type="button" onClick={() => setRecipe((p) => ({ ...p, open: !p.open }))} className="cloak-btn-secondary">Import Setup</button>
      <button type="button" disabled={op.isBusy("local")} onClick={() => void importLocal()} className="cloak-btn-secondary inline-flex items-center gap-1.5"><FolderPlus aria-hidden="true" className="h-3.5 w-3.5" />{op.isBusy("local") ? "Inspecting…" : "Import Local File…"}</button>
    </>}>
      <ToggleRow title="Strict Offline Session" description="Blocks Hugging Face lookup and downloads while keeping installed models, cached metadata, and local model import usable." checked={offline} onChange={(next) => void op.run("offline", async () => { onStateUpdated(await cloakIpc.updateSettings({ offlineSessionEnforced: next })); onAnnounce(next ? "Offline Session enabled" : "Offline Session disabled"); })} />
      <div className="grid gap-2 sm:grid-cols-2">
        <form className="flex gap-1.5" onSubmit={(e) => { e.preventDefault(); inspectRepo(hf.repo); }}>
          <input value={hf.repo} onChange={(e) => setHf((p) => ({ ...p, repo: e.target.value }))} disabled={!onlineAllowed || op.busy} placeholder="Inspect HF repo (e.g. Qwen/Qwen3-8B-GGUF)" className="cloak-input flex-1" />
          <button type="submit" disabled={!onlineAllowed || op.busy || !hf.repo.trim()} className="cloak-btn-primary">{op.isBusy("inspect") ? "Inspecting…" : "Inspect"}</button>
        </form>
        <form className="flex gap-1.5" onSubmit={(e) => { e.preventDefault(); const q = hf.query.trim(); if (q && onlineAllowed) void op.run("search", async () => { const searchRes = await cloakIpc.searchHfGgufRepos(q, 8); setHf((p) => ({ ...p, searchRes })); }); }}>
          <input value={hf.query} onChange={(e) => setHf((p) => ({ ...p, query: e.target.value }))} disabled={!onlineAllowed || op.busy} placeholder="Search Hugging Face models…" className="cloak-input flex-1" />
          <button type="submit" disabled={!onlineAllowed || op.busy || !hf.query.trim()} className="cloak-btn-secondary inline-flex items-center gap-1"><Search aria-hidden="true" className="h-3.5 w-3.5" />{op.isBusy("search") ? "Searching…" : "Search"}</button>
        </form>
      </div>
      <p className="text-[11.5px] text-sec">{offline ? "Offline Session is enabled. Turn it off above to access Hugging Face; local model import remains available." : state.securityProfile === "localOnly" ? "Direct Hugging Face lookups are off in Local only mode (zero external egress). Switch to All modes to browse or download, or import a local file." : state.securityProfile === "anonCloud" ? "Direct Hugging Face lookups are paused under Anon only. Switch to All modes to download, or import a local file." : "Direct HTTPS lookup to huggingface.co. Chat prompts are never sent."}</p>
      <StatusNote notice={msg} error={op.error} />

      {recipe.open && (
        <SubtlePanel className="p-3 space-y-2 text-[12px]">
          <p className="font-medium">Import Model Setup</p>
          <p className="text-[11.5px] text-sec">Copies another Cloak machine&apos;s pinned model and settings side-by-side (no weights, prompts, or secrets).</p>
          <textarea rows={3} value={recipe.draft} onChange={(e) => setRecipe((p) => ({ ...p, draft: e.target.value }))} placeholder="Paste shared Cloak model setup…" className="cloak-input font-mono-cloak w-full text-[11px]" />
          <ConfirmActionBar confirmLabel="Import & Pin" disabled={op.busy || !recipe.draft.trim()} onCancel={() => setRecipe((p) => ({ ...p, open: false }))} onConfirm={() => runPinOp("imprecipe", async () => { const pins = await cloakIpc.importModelRecipeBundle(recipe.draft); setRecipe({ open: false, draft: "" }); return { pins, msg: "Imported model setup side-by-side.", announce: "Imported model setup" }; })} />
        </SubtlePanel>
      )}

      {readiness && (
        <SubtlePanel className="p-3 space-y-1.5 text-[12px]">
          <ItemRow className="" primary={<span className="font-semibold">Offline Readiness: {readiness.workflowName}</span>} actions={readiness.readyOffline ? <span className="text-[11.5px] font-medium text-ok">Ready offline</span> : <StatusPill tone="amber">Action needed</StatusPill>} />
          <ul className="space-y-1 text-[11.5px]">{readiness.items.map((it) => <li key={it.id} className="flex items-start gap-2"><span className={it.ready ? "text-ok font-semibold" : "text-warn font-semibold"}>{it.ready ? "✓" : "!"}</span><span><strong>{it.label}:</strong> <span className="text-sec">{it.detail}</span></span></li>)}</ul>
          <p className="text-[11px] text-muted">{readiness.summary}</p>
        </SubtlePanel>
      )}

      {hf.searchRes && hf.searchRes.hits.length > 0 && (
        <div className="space-y-1.5">
          <p className="text-[11px] font-semibold uppercase tracking-[0.05em] text-muted">Hugging Face Results ({hf.searchRes.hits.length})</p>
          <div className="cloak-subtle divide-y divide-hairline">{hf.searchRes.hits.slice(0, 6).map((h) => (
            <ItemRow key={h.repoId} className="px-3 py-2" primary={h.repoId} badge={h.gated ? <span className="text-[11px] font-medium text-warn">Gated</span> : undefined}
              secondary={<span className="tabular-nums">{h.downloads.toLocaleString()} downloads · {h.likes.toLocaleString()} likes</span>}
              actions={<button type="button" disabled={!onlineAllowed || op.busy} onClick={() => { setHf((p) => ({ ...p, repo: h.repoId })); inspectRepo(h.repoId); }} className="cloak-btn-secondary">Inspect</button>} />
          ))}</div>
        </div>
      )}

      {inspection && inspVerdict && (
        <SubtlePanel className="p-3.5 space-y-2.5 text-[12px]">
          <ItemRow className="" primary={<span className="font-semibold text-[13px]">{inspection.repoId}</span>}
            badge={<><span className={`text-[11.5px] font-medium ${inspVerdict.cls}`}>{inspVerdict.label}</span>{inspection.commitSha && <code className="font-mono-cloak text-[11px] text-sec">rev {inspection.commitSha.slice(0, 10)}</code>}</>}
            actions={<HfLink repo={inspection.repoId} label={`Open ${inspection.repoId} on Hugging Face`} />} />
          {inspection.gatedNotice && <p className="text-warn">{inspection.gatedNotice}</p>}
          {"reason" in inspection.compatibility && <p className="text-sec">{inspection.compatibility.reason}</p>}
          {inspection.candidates.length > 1 && (
            <select aria-label="Model file variant" value={hf.cand} onChange={(e) => { setHf((p) => ({ ...p, cand: e.target.value })); inspectRepo(inspection.repoId, e.target.value); }} className="cloak-input w-full">
              {inspection.candidates.map((c) => <option key={c.id} value={c.id}>{c.quantLabel} · {c.filename}{c.splitShardCount > 1 ? ` (${c.splitShardCount} shards)` : ""}</option>)}
            </select>
          )}
          {inspArt && (
            <div className="space-y-1.5">
              {inspArt.resourceEstimate.downloadBytesKnown != null && <p className="text-sec tabular-nums">Download size: <strong>{formatBytes(inspArt.resourceEstimate.downloadBytesKnown)}</strong>{inspArt.resourceEstimate.hasMissingFileSizes ? " (partial sizes)" : ""}{inspArt.splitShardCount > 1 ? ` · ${inspArt.splitShardCount} parts` : ""}{inspArt.hasMmprojSibling ? " + vision support" : ""}</p>}
              <p className="text-sec tabular-nums">{inspArt.resourceEstimate.fitSummary}</p>
              <p className="text-[11px] text-muted" title={inspection.inspectStats ? `Checked via ${inspection.inspectStats.requestsUsed} bounded requests (${formatBytes(inspection.inspectStats.bytesFetched)})` : undefined}>Performance: {inspArt.resourceEstimate.performanceStatus}</p>
              {inspArt.resourceEstimate.fitsDisk === false && <p className="text-[11.5px] text-warn">Not enough free disk space for this model and verification headroom.</p>}
              <div className="flex flex-wrap gap-2 pt-1">
                {inspCand && inspCand.downloadSpecs.length > 0 && inspection.compatibility.status !== "unsupported" && !inspection.gated ? (
                  <button type="button" disabled={op.busy || !onlineAllowed || inspArt.resourceEstimate.fitsDisk === false} onClick={() => runPinOp("install", async () => ({ pins: await cloakIpc.installHfModelArtifact(inspArt, inspCand.downloadSpecs), msg: `Installed & verified ${inspArt.displayName} side-by-side.`, announce: `Installed ${inspArt.displayName}` }))} className="cloak-btn-primary inline-flex items-center gap-1.5"><Download aria-hidden="true" className="h-3.5 w-3.5" />{op.isBusy("install") ? "Installing…" : "Install & Pin"}</button>
                ) : inspection.compatibility.status !== "unsupported" && (
                  <button type="button" disabled={op.busy} onClick={() => runPinOp("pin", async () => ({ pins: await cloakIpc.pinModelArtifact(inspArt), msg: `Pinned ${inspArt.displayName} side-by-side.` }))} className="cloak-btn-secondary">Pin Metadata</button>
                )}
              </div>
            </div>
          )}
        </SubtlePanel>
      )}

      {pins && pins.artifacts.length > 0 && (
        <div className="space-y-2">
          <p className="text-[11px] font-semibold uppercase tracking-[0.05em] text-muted">Pinned Models ({pins.artifacts.length})</p>
          {pins.artifacts.map((art: ModelArtifactDto) => {
            const active = pins.activeArtifactId === art.artifactId, v = verdict(art.compatibility.status);
            const prof = pins.profiles.find((p) => p.artifactId === art.artifactId);
            const run = [...pins.evaluations].reverse().find((e) => e.artifactId === art.artifactId && (!prof || e.profileFingerprint === prof.fingerprint));
            const smoke = run ? formatSmokeRunSummary(run) : null;
            return (
              <div key={art.artifactId} className={`rounded-[8px] border p-3 space-y-1.5 text-[12px] ${active ? "bg-subtle border-strong" : "bg-card border-hairline"}`}>
                <ItemRow className="" primary={<span className="font-semibold">{art.displayName}</span>}
                  badge={<><span className={`text-[11.5px] font-medium ${v.cls}`}>{v.label}</span>{active && <StatusPill tone="green">Active</StatusPill>}</>}
                  actions={<>
                    {!active && <button type="button" onClick={() => runPinOp(`act:${art.artifactId}`, async () => ({ pins: await cloakIpc.setActivePinnedModelArtifact(art.artifactId), announce: `Active Connected Apps model set to ${art.displayName}` }))} className="cloak-btn-secondary">Set Active</button>}
                    <button type="button" disabled={!activeSmokeServer || op.busy} title={activeSmokeServer ? `Run Quick Health Check (streaming smoke-v2) on ${activeSmokeServer.baseUrl}` : "Start a local server first"} onClick={() => activeSmokeServer && runPinOp(`smoke:${art.artifactId}`, async () => { await cloakIpc.runLocalModelSmokeCheck(activeSmokeServer.baseUrl, activeSmokeServer.models[0], art.artifactId, true); await refreshPins(); return { announce: `Streaming smoke-v2 check recorded for ${art.displayName}` }; })} className="cloak-btn-secondary">{op.isBusy(`smoke:${art.artifactId}`) ? "Checking…" : "Quick Health Check"}</button>
                    <button type="button" disabled={!activeSmokeServer || op.busy} title="Runs warmup, 3 timed samples, and structured output checks" onClick={() => activeSmokeServer && runPinOp(`ext:${art.artifactId}`, async () => { const s = await cloakIpc.runLocalModelExtendedEval(activeSmokeServer.baseUrl, activeSmokeServer.models[0], art.artifactId); setExtSummary((p) => ({ ...p, [art.artifactId]: s })); await refreshPins(); return { msg: `Speed test complete for ${art.displayName} (${s.samplesCollected} samples, p50 ${s.p50Ms ?? "—"} ms).`, announce: `Speed test recorded for ${art.displayName}` }; })} className="cloak-btn-secondary inline-flex items-center gap-1"><Gauge aria-hidden="true" className="h-3 w-3" />{op.isBusy(`ext:${art.artifactId}`) ? "Testing…" : "Speed Test"}</button>
                    <button type="button" disabled={op.busy} title="Copy shareable setup for another Cloak machine (no weights, prompts, or secrets)" onClick={() => runPinOp(`exp:${art.artifactId}`, async () => { const json = await cloakIpc.exportModelRecipeBundle(art.artifactId); await navigator.clipboard.writeText(json).catch(() => undefined); return { msg: `Copied model setup for ${art.displayName} (no weights, prompts, or secrets).`, announce: `Copied setup for ${art.displayName}` }; })} className="cloak-btn-secondary inline-flex items-center gap-1"><Copy aria-hidden="true" className="h-3 w-3" />Copy Setup</button>
                    <button type="button" aria-label={`Remove pin ${art.displayName}`} onClick={() => runPinOp(`rm:${art.artifactId}`, async () => ({ pins: await cloakIpc.removePinnedModelArtifact(art.artifactId) }))} className="cloak-btn-secondary"><Trash2 aria-hidden="true" className="h-3.5 w-3.5" /></button>
                  </>} />
                <p className={`text-[11.5px] ${art.filesVerified ? "text-ok" : "text-sec"}`}>{art.badgeText}</p>
                <p className="text-[11.5px] text-sec tabular-nums">{art.resourceEstimate.fitSummary}</p>
                {run && smoke ? (
                  <div className="space-y-1 pt-0.5 text-[11.5px] tabular-nums">
                    <p className={smoke.tone === "warn" ? "text-warn font-medium" : "text-ok font-medium"}>
                      Health check ({smoke.suiteLabel}): {smoke.passedCount}/{run.checks.length} passed
                      {smoke.inconclusiveCount > 0 && <span className="font-normal"> · {smoke.inconclusiveCount} inconclusive</span>}
                      {extSummary[art.artifactId]?.p50Ms != null ? <span className="font-normal text-muted"> · median {extSummary[art.artifactId].p50Ms} ms</span> : ""}
                    </p>
                    {smoke.metricsLine && <p className="text-[11px] text-sec">{smoke.metricsLine}</p>}
                    {run.checks.length > 0 && <details className="text-[11px] text-sec"><summary className="block w-full cursor-pointer font-medium text-sec hover:text-ink">Check details ({run.checks.length})</summary><ul className="mt-1 space-y-0.5 pl-3">{run.checks.map((c) => <li key={c.id}><span className="font-medium text-ink">{c.title}:</span> {CHECK_OUTCOME[c.outcome] ?? c.outcome}{c.outcome === "passed" && c.durationMs > 0 ? ` · ${c.durationMs} ms` : ""}{c.outcome !== "passed" && c.detail ? ` — ${c.detail}` : ""}</li>)}</ul></details>}
                  </div>
                ) : <p className="text-[11px] text-muted">Health check not run yet on this PC.</p>}
              </div>
            );
          })}
          {pins.artifacts.length >= 2 && (
            <Disclosure title="Side-by-Side Model Comparison" subtitle="Baseline stays untouched · Local API fees: $0" open={cmp.open} onToggle={() => setCmp((p) => ({ ...p, open: !p.open }))}>
              <div className="space-y-2.5 text-[12px]">
                <div className="grid gap-2 sm:grid-cols-2">
                  {([["Baseline", "Baseline model", "baseId", baseArtifactId], ["Candidate", "Candidate model", "candId", candArtifactId]] as const).map(([prefix, ariaLabel, field, value]) => (
                    <select key={prefix} aria-label={ariaLabel} value={value} onChange={(e) => setCmp((p) => ({ ...p, [field]: e.target.value }))} className="cloak-input">
                      {pins.artifacts.map((a) => <option key={a.artifactId} value={a.artifactId}>{prefix}: {a.displayName}</option>)}
                    </select>
                  ))}
                </div>
                <div className="flex gap-1.5">
                  <input value={cmp.prompt} onChange={(e) => setCmp((p) => ({ ...p, prompt: e.target.value }))} placeholder="Prompt to run against both models…" className="cloak-input flex-1" />
                  <button type="button" disabled={!activeSmokeServer || op.busy || !cmp.prompt.trim()} onClick={() => activeSmokeServer && void op.run("cmp", async () => { const report = await cloakIpc.compareLocalModelProfiles(cmp.prompt, baseArtifactId, activeSmokeServer.baseUrl, activeSmokeServer.models[0], candArtifactId, activeSmokeServer.baseUrl, activeSmokeServer.models[0]); setCmp((p) => ({ ...p, report })); })} className="cloak-btn-primary shrink-0">{op.isBusy("cmp") ? "Comparing…" : "Compare"}</button>
                </div>
                {cmp.report && (
                  <div className="space-y-2">
                    <div className="grid gap-2 sm:grid-cols-2">{[cmp.report.baseline, cmp.report.candidate].map((side, i) => (
                      <SubtlePanel key={`${side.artifactId}-${i}`} className="p-2.5 space-y-1">
                        <div className="flex items-center justify-between gap-1"><span className="font-semibold truncate">{side.label}</span><span className={`text-[11px] font-medium ${side.outcome === "passed" ? "text-ok" : "text-warn"}`}>{CHECK_OUTCOME[side.outcome] ?? side.outcome}</span></div>
                        <p className="text-[11px] tabular-nums text-muted">{side.latencyMs} ms{side.tokPerSec != null ? ` · ${side.tokPerSec.toFixed(1)} tok/s` : ""}</p>
                        <p className="text-[11.5px] whitespace-pre-wrap text-sec">{side.error ?? side.reply}</p>
                      </SubtlePanel>
                    ))}</div>
                    <p className="text-[11px] text-muted">{cmp.report.costNote} {cmp.report.baselinePreservedNote}</p>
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
      <SubtlePanel className="flex flex-wrap items-center justify-between gap-2 p-3 text-[12px]">
        <div className="space-y-0.5 min-w-0">
          <p className="font-semibold">OpenFace Model Hub &amp; Swarm</p>
          <p className="text-[11.5px] text-sec">Search the Ed25519-verified catalog offline, preview verified model cards, download with 8× parallel HTTPS or confined P2P, and deduplicate local AI caches.</p>
        </div>
        {onOpenSwarm && <button type="button" onClick={onOpenSwarm} className="cloak-btn-primary shrink-0 text-[11.5px]">Open Swarm</button>}
      </SubtlePanel>
    </SectionCard>
  );
}

/** Approved Local Folders (RAG) manager, hosted inside Local -> Offline Packs -> Local Access. */
export function LocalFoldersSection({ platform, ragFolders, onRefreshRag, onAnnounce }: { platform: AppStateSnapshot["platform"]; ragFolders: RagFolderDto[]; onRefreshRag: () => Promise<RagFolderDto[]>; onAnnounce: (msg: string) => void }) {
  const [showManual, setShowManual] = useState(false), [manualPath, setManualPath] = useState(""), [ragSize, setRagSize] = useState<RagIndexSize | null>(null);
  const [query, setQuery] = useState(""), [hits, setHits] = useState<RagHitDto[] | null>(null), op = useKeyedAsync(), searchSeq = useSeqGuard();
  useEffect(() => { void cloakIpc.getRagIndexSize().then(setRagSize, (e) => op.setError(errText(e))); }, [ragFolders]);
  const addByPath = (raw: string) => { const t = raw.trim(); if (!t) return op.setError("Enter a valid folder path on this PC."); void op.run("add", async () => { const a = await cloakIpc.addRagFolder(t); await onRefreshRag(); setManualPath(""); setShowManual(false); onAnnounce(`Indexed ${a.name} (${plural(a.fileCount, "file", "files")}, ${plural(a.chunkCount, "passage", "passages")})`); }); };

  return (
    <>
      <SectionCard headingId="rag-heading" title="Local Folders" className="p-5 space-y-4" actions={<>
        <button type="button" onClick={() => { op.clearError(); setShowManual(true); }} className="cloak-btn-secondary">Enter path…</button>
        <button type="button" disabled={op.isBusy("add")} className="cloak-btn-primary inline-flex items-center gap-1.5" onClick={async () => { op.clearError(); if (!isTauriRuntime()) return setShowManual(true); try { const p = await pickFolderDialog(); if (p) addByPath(p); } catch (e) { op.setError(errText(e)); } }}><FolderPlus aria-hidden="true" className="h-3.5 w-3.5" />{op.isBusy("add") ? "Indexing…" : "Add folder…"}</button>
      </>}>
        <p className="text-[12.5px] text-sec">Indexes Markdown and plain-text notes, with their tags and links. Skips <code className="font-mono-cloak">.env</code> files, keys, <code className="font-mono-cloak">.git</code> and <code className="font-mono-cloak">.obsidian</code>. Your files never leave this PC.</p>
        <StatusNote error={op.error} className="text-[12.5px]" />
        <PaginatedList items={ragFolders} step={50} as="div" className="cloak-subtle divide-y divide-hairline"
          empty={<SubtlePanel className="p-4 text-[12.5px] text-sec">No folders yet. Click <strong>Add folder…</strong> so Local Chat can answer from your notes and cite the exact lines.</SubtlePanel>}
          renderItem={(f) => {
            const busy = op.isBusy(`re:${f.id}`), removing = op.isBusy(`rm:${f.id}`);
            return (
              <div key={f.id} className="p-3.5 space-y-2">
                <ItemRow className="items-start" primary={<span className="inline-flex items-center gap-2 text-[13.5px] font-semibold"><BookOpen aria-hidden="true" className="h-4 w-4 shrink-0 text-sec" />{f.name}</span>}
                  badge={f.watching ? <span className="text-[11.5px] font-medium text-ok">Watching</span> : undefined}
                  secondary={<span className="font-mono-cloak block truncate text-muted" title={f.path}>{f.path}</span>}
                  actions={<>
                    <RefreshButton busy={busy} disabled={removing} label="Reindex" busyLabel="Reindexing…" onClick={() => void op.run(`re:${f.id}`, async () => { const u = await cloakIpc.reindexRagFolder(f.id); await onRefreshRag(); onAnnounce(`Reindexed ${u.name} (${plural(u.chunkCount, "passage", "passages")})`); })} />
                    <button type="button" disabled={removing || busy} aria-label={`Remove ${f.name}`} className="cloak-btn-secondary inline-flex items-center gap-1" onClick={() => void op.run(`rm:${f.id}`, async () => { searchSeq.invalidate(); await cloakIpc.removeRagFolder(f.id); await onRefreshRag(); setHits(null); onAnnounce(`Removed ${f.name} from local index`); })}><Trash2 aria-hidden="true" className="h-3.5 w-3.5" />Remove</button>
                  </>} />
                <div className="flex flex-wrap items-center gap-3.5 text-[11.5px] tabular-nums text-sec"><span>{plural(f.fileCount, "file", "files")}</span><span>{plural(f.chunkCount, "passage", "passages")}</span><span className="inline-flex items-center gap-1"><Hash aria-hidden="true" className="h-3 w-3" />{plural(f.tagCount, "tag", "tags")}</span><span className="inline-flex items-center gap-1"><Link2 aria-hidden="true" className="h-3 w-3" />{plural(f.wikilinkCount, "link", "links")}</span>{f.lastIndexedAt && <span className="text-muted">Indexed {formatRelativeTime(f.lastIndexedAt)}</span>}</div>
              </div>
            );
          }} />
        {(ragFolders.length > 0 || (ragSize?.chunkCount ?? 0) > 0) && (
          <div className="flex flex-wrap items-center justify-between gap-2">
            <p className="text-[12px] tabular-nums text-sec">Index: {ragSize ? `${plural(ragSize.fileCount, "file", "files")} · ${plural(ragSize.chunkCount, "passage", "passages")} · ${formatBytes(ragSize.bytes)}` : "…"}</p>
            <button type="button" disabled={op.isBusy("clear") || !ragSize || ragSize.chunkCount === 0} className="cloak-btn-secondary inline-flex items-center gap-1" onClick={() => void op.run("clear", async () => { searchSeq.invalidate(); setRagSize(await cloakIpc.clearRagIndex()); await onRefreshRag(); setHits(null); onAnnounce("Cleared the folder index"); })}><Trash2 aria-hidden="true" className="h-3.5 w-3.5" />{op.isBusy("clear") ? "Clearing…" : "Clear Index"}</button>
          </div>
        )}
        <div className="space-y-3 border-t border-hairline pt-3">
          <form className="space-y-1.5" onSubmit={(e) => { e.preventDefault(); const q = query.trim(); if (!q) { searchSeq.invalidate(); return setHits(null); } void runSeq(op, "search", searchSeq, searchSeq.next(), () => cloakIpc.searchRag(q, 6), setHits); }}>
            <label htmlFor="rag-search-input" className="text-[12.5px] font-semibold block">Search notes</label>
            <div className="flex gap-2"><input id="rag-search-input" type="search" value={query} onChange={(e) => setQuery(e.target.value)} disabled={!ragFolders.length} placeholder={ragFolders.length ? "Search words, #tags or [[links]]…" : "Add a folder to search it…"} className="cloak-input min-w-0 flex-1" /><button type="submit" disabled={op.isBusy("search") || !ragFolders.length || !query.trim()} className="cloak-btn-secondary shrink-0 inline-flex items-center gap-1.5"><Search aria-hidden="true" className="h-3.5 w-3.5" />{op.isBusy("search") ? "Searching…" : "Search"}</button></div>
          </form>
          {hits !== null && (
            <div className="space-y-2">{!hits.length ? <p className="text-[12px] text-muted">No matches for &ldquo;{query}&rdquo;.</p> : hits.map((h, idx) => (
              <article key={`${h.folderId}-${h.relativePath}-${h.citation}-${idx}`} className="cloak-subtle p-3 space-y-1.5">
                <ItemRow className="" primary={<code className="font-mono-cloak text-[11.5px] font-semibold truncate text-ink" title={`${h.relativePath}#${h.citation}`}>{h.relativePath}#{h.citation}</code>}
                  badge={h.title ? <span className="text-[11.5px] text-sec">· {h.title}</span> : undefined}
                  actions={<span className="tabular-nums text-[11px] text-muted">Score {h.score.toFixed(2)}</span>} />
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
