import { useCallback, useEffect, useState } from "react";
import {
  ArrowUpRight,
  BookOpen,
  CheckCircle2,
  Cpu,
  Download,
  FolderPlus,
  HardDrive,
  Hash,
  Link2,
  MemoryStick,
  Pause,
  Play,
  RefreshCw,
  Search,
  Server,
  Square,
  Trash2,
  X,
} from "lucide-react";
import {
  RESPONSE_EFFORT_META,
  formatRelativeTime,
  type AppStateSnapshot,
  type DiscoveredLocalServerDto,
  type FreeMemory,
  type GgufCatalogSnapshotDto,
  type GgufModelStatusDto,
  type ManagedLlamaStatusDto,
  type ModelDownloadProgressEvent,
  type RagFolderDto,
  type RagHitDto,
  type RagIndexSize,
  type ResponseEffort,
  type RewordingModelDto,
  type UnfilteredAdapterDto,
} from "../types/cloak";
import { cloakIpc, isTauriRuntime, pickFolderDialog, plural } from "../lib/ipc";
import { MODEL_CANDIDATES, candidateResources } from "../lib/modelCandidates";
import { Disclosure, Modal, SegmentedControl, StatusPill, Switch } from "../components/Controls";

interface LocalModelsViewProps {
  state: AppStateSnapshot;
  localServers: DiscoveredLocalServerDto[];
  ragFolders: RagFolderDto[];
  onRefreshServers: () => Promise<DiscoveredLocalServerDto[]>;
  onRefreshRag: () => Promise<RagFolderDto[]>;
  onStateUpdated: (next: AppStateSnapshot) => void;
  onAnnounce: (msg: string) => void;
}

const STANDARD_LOCAL_SERVERS = ["Ollama", "LM Studio", "llama-server", "Splash", "Jan"];

function extractHostPort(baseUrl: string): string {
  try {
    const parsed = new URL(baseUrl);
    return parsed.host;
  } catch {
    return baseUrl;
  }
}

function roleLabel(role: string): string {
  switch (role) {
    case "everyday":
      return "Everyday";
    case "fastSmall":
      return "Fast & small";
    case "codingTools":
      return "Coding & tools";
    case "specialist":
      return "Specialist";
    default:
      return role;
  }
}

/** "1.2 of 9.1 GB", as the Mac's download row reads. */
export function formatBytesProgress(downloaded: number, total: number): string {
  const toGb = (b: number) => (b / (1024 * 1024 * 1024)).toFixed(1);
  return `${toGb(downloaded)} of ${toGb(total)} GB`;
}

/** A file size the way the Mac's index line shows it (`ByteCountFormatter`, `.file`). */
function formatFileSize(bytes: number): string {
  if (bytes < 1_000_000) return `${Math.round(bytes / 1_000)} KB`;
  if (bytes < 1_000_000_000) return `${(bytes / 1_000_000).toFixed(1)} MB`;
  return `${(bytes / 1_000_000_000).toFixed(1)} GB`;
}

/** The word a download's state shows beside its amount (`DownloadSection.status` on the Mac). */
export function downloadWord(phase: string | undefined): string {
  switch (phase) {
    case "verifying":
      return "Checking";
    case "paused":
      return "Paused";
    default:
      return "Downloading";
  }
}

export function LocalModelsView({
  state,
  localServers,
  ragFolders,
  onRefreshServers,
  onRefreshRag,
  onStateUpdated,
  onAnnounce,
}: LocalModelsViewProps) {
  const [scanning, setScanning] = useState(false);
  const [serverError, setServerError] = useState<string | null>(null);
  const [selectingKey, setSelectingKey] = useState<string | null>(null);
  const [lastScannedAt, setLastScannedAt] = useState<string | null>(null);
  const [showMoreModels, setShowMoreModels] = useState(false);
  const [showCandidates, setShowCandidates] = useState(false);

  // Live GGUF catalog + Managed llama-server state
  const [catalog, setCatalog] = useState<GgufCatalogSnapshotDto | null>(null);
  const [catalogLoading, setCatalogLoading] = useState(true);
  const [catalogError, setCatalogError] = useState<string | null>(null);
  const [managedLlama, setManagedLlama] = useState<ManagedLlamaStatusDto | null>(null);
  const [llamaBusy, setLlamaBusy] = useState(false);
  const [downloadingId, setDownloadingId] = useState<string | null>(null);
  const [downloadProgress, setDownloadProgress] = useState<
    Record<string, ModelDownloadProgressEvent>
  >({});
  const [deletingId, setDeletingId] = useState<string | null>(null);
  /** The download whose Cancel waits for its confirmation: a built-in model's or the rewording model's. */
  const [cancelling, setCancelling] = useState<{ id: string; name: string } | null>(null);
  const [adapterDownloading, setAdapterDownloading] = useState(false);
  /** The model that rewords Chat's messages on this PC (`Prompt Rewriter` on the Mac). */
  const [rewording, setRewording] = useState<RewordingModelDto | null>(null);
  /** Its download, started here, is under way. */
  const [rewordingBusy, setRewordingBusy] = useState(false);
  const [rewordingError, setRewordingError] = useState<string | null>(null);

  // RAG folder state
  const [addingFolder, setAddingFolder] = useState(false);
  const [showManualFolderModal, setShowManualFolderModal] = useState(false);
  const [manualFolderPath, setManualFolderPath] = useState("");
  const [ragError, setRagError] = useState<string | null>(null);
  const [reindexingId, setReindexingId] = useState<string | null>(null);
  const [ragSize, setRagSize] = useState<RagIndexSize | null>(null);
  const [clearingIndex, setClearingIndex] = useState(false);

  // Instant Local Search Preview state
  const [searchQuery, setSearchQuery] = useState("");
  const [searching, setSearching] = useState(false);
  const [searchHits, setSearchHits] = useState<RagHitDto[] | null>(null);

  const refreshCatalogAndRuntime = useCallback(async () => {
    try {
      const [cat, llama] = await Promise.all([
        cloakIpc.listGgufCatalog(),
        cloakIpc.getManagedLlamaStatus(),
      ]);
      setCatalog(cat);
      setManagedLlama(llama);
      setCatalogError(null);
    } catch (err) {
      setCatalogError(String(err));
    } finally {
      setCatalogLoading(false);
    }
  }, []);

  const refreshRewording = useCallback(async () => {
    try {
      setRewording(await cloakIpc.getRewordingModel());
    } catch (err) {
      setRewordingError(String(err));
    }
  }, []);

  useEffect(() => {
    let active = true;
    void (async () => {
      try {
        await Promise.all([
          onRefreshServers(),
          onRefreshRag(),
          refreshCatalogAndRuntime(),
          refreshRewording(),
        ]);
        if (active) setLastScannedAt(new Date().toLocaleTimeString());
      } catch (err) {
        if (active) setServerError(String(err));
      }
    })();

    let unlisten: (() => void) | undefined;
    void cloakIpc
      .onModelDownloadProgress((ev) => {
        if (!active) return;
        setDownloadProgress((prev) => ({ ...prev, [ev.modelId]: ev }));
        // Any download that ends changes the room the rewording model has, as on the Mac.
        if (ev.phase !== "downloading" && ev.phase !== "verifying") {
          void refreshRewording();
          void refreshCatalogAndRuntime();
        }
      })
      .then((fn) => {
        if (active) unlisten = fn;
        else fn();
      });
    return () => {
      active = false;
      unlisten?.();
    };
  }, [onRefreshServers, onRefreshRag, refreshCatalogAndRuntime, refreshRewording]);

  // The index line follows every change to the folder list: add, remove, reindex or clear.
  useEffect(() => {
    void cloakIpc.getRagIndexSize().then(setRagSize, (err) => setRagError(String(err)));
  }, [ragFolders]);

  const allModels = (catalog?.models ?? []).filter((model) => model.installed || model.filename.toLowerCase().endsWith(".gguf"));
  const primaryModels = allModels.filter((m) => m.role !== "specialist");
  const specialistModels = allModels.filter((m) => m.role === "specialist");
  const activeDownloadSet = new Set<string>(catalog?.activeDownloads ?? []);
  if (downloadingId) activeDownloadSet.add(downloadingId);
  for (const [id, ev] of Object.entries(downloadProgress)) {
    if (ev.phase === "downloading" || ev.phase === "verifying") {
      activeDownloadSet.add(id);
    } else if (
      ev.phase === "complete" ||
      ev.phase === "paused" ||
      ev.phase === "cancelled" ||
      ev.phase === "failed"
    ) {
      activeDownloadSet.delete(id);
    }
  }
  const anyModelDownloading = allModels.some((m) => activeDownloadSet.has(m.id));
  // The Inkling models share one Unfiltered adapter; this row shows it.
  const unfilteredModel = allModels.find((m) => m.unfiltered) ?? null;

  const handleRescan = async () => {
    setScanning(true);
    setServerError(null);
    try {
      const found = await onRefreshServers();
      setLastScannedAt(new Date().toLocaleTimeString());
      onAnnounce(
        found.length > 0
          ? `Found ${plural(found.length, "local AI server", "local AI servers")}`
          : "No local AI servers found"
      );
    } catch (err) {
      setServerError(String(err));
    } finally {
      setScanning(false);
    }
  };

  const handleSelectServerModel = async (baseUrl: string, model: string) => {
    const key = `${baseUrl}::${model}`;
    setSelectingKey(key);
    setServerError(null);
    try {
      const next = await cloakIpc.setLocalServer(baseUrl, model);
      onStateUpdated(next);
      await onRefreshServers();
      onAnnounce(`Switched Local AI to ${model} on ${extractHostPort(baseUrl)}`);
    } catch (err) {
      setServerError(String(err));
    } finally {
      setSelectingKey(null);
    }
  };

  // Use Built-in goes back to the running built-in model, or starts the recommended downloaded one.
  const builtInToStart =
    allModels.find((m) => m.recommended && m.installed) ?? allModels.find((m) => m.installed) ?? null;
  const canUseBuiltIn = Boolean(managedLlama?.running) || builtInToStart !== null;
  // Why the last start stopped; Repair Model and Show in File Explorer sit beside a changed model,
  // as on the Mac's status screen, and a missing one's Download is on its card below.
  const llamaStop = managedLlama?.stop ?? null;
  const repairModel =
    llamaStop?.fix === "repair" && downloadingId !== llamaStop.modelId
      ? (allModels.find((m) => m.id === llamaStop.modelId) ?? null)
      : null;

  const handleUseBuiltIn = async () => {
    setSelectingKey("builtin");
    setServerError(null);
    try {
      if (managedLlama?.running && managedLlama.modelName) {
        onStateUpdated(await cloakIpc.setLocalServer(null, managedLlama.modelName));
        onAnnounce(`Using built-in model ${managedLlama.modelName}`);
      } else if (builtInToStart) {
        const status = await cloakIpc.startManagedLlama(builtInToStart.id);
        setManagedLlama(status);
        onStateUpdated(await cloakIpc.getAppState());
        onAnnounce(`Using built-in model ${builtInToStart.name}`);
      }
      await onRefreshServers();
    } catch (err) {
      // A stop with a fix shows in the model bar in plain words.
      const status = await cloakIpc.getManagedLlamaStatus();
      setManagedLlama(status);
      if (!status.stop) setServerError(String(err));
    } finally {
      setSelectingKey(null);
    }
  };

  const handleDownloadModel = async (model: GgufModelStatusDto) => {
    setDownloadingId(model.id);
    setCatalogError(null);
    try {
      const result = await cloakIpc.downloadGgufModel(model.id);
      if (result.installed) onAnnounce(`Downloaded and checked ${model.name}`);
    } catch (err) {
      setCatalogError(String(err));
    } finally {
      setDownloadingId(null);
      await refreshCatalogAndRuntime();
    }
  };

  const handlePauseDownload = async (model: GgufModelStatusDto) => {
    try {
      if (await cloakIpc.pauseGgufDownload(model.id)) onAnnounce(`Paused ${model.name}`);
    } catch (err) {
      setCatalogError(String(err));
    }
  };

  const handleCancelDownload = async () => {
    const model = cancelling;
    setCancelling(null);
    if (!model) return;
    try {
      if (await cloakIpc.cancelGgufDownload(model.id)) onAnnounce(`Cancelled ${model.name}`);
    } catch (err) {
      setCatalogError(String(err));
    }
  };

  /** Downloads the rewording model, or continues it; each file's SHA-256 is checked. */
  const handleDownloadRewording = async (model: RewordingModelDto) => {
    setRewordingBusy(true);
    setRewordingError(null);
    try {
      const result = await cloakIpc.downloadRewordingModel();
      setRewording(result);
      if (result.state === "installed") onAnnounce(`Downloaded and checked ${model.name}`);
    } catch (err) {
      setRewordingError(String(err));
      await refreshRewording();
    } finally {
      setRewordingBusy(false);
    }
  };

  const handlePauseRewording = async (model: RewordingModelDto) => {
    try {
      if (await cloakIpc.pauseGgufDownload(model.id)) onAnnounce(`Paused ${model.name}`);
    } catch (err) {
      setRewordingError(String(err));
    }
  };

  const handleThinkingDepth = async (next: ResponseEffort) => {
    try {
      onStateUpdated(await cloakIpc.setResponseEffort(next));
    } catch (err) {
      setCatalogError(String(err));
    }
  };

  const handleFreeMemory = async (next: FreeMemory) => {
    try {
      onStateUpdated(await cloakIpc.setFreeMemory(next));
    } catch (err) {
      setCatalogError(String(err));
    }
  };

  const handleDownloadAdapter = async (model: GgufModelStatusDto) => {
    setAdapterDownloading(true);
    setCatalogError(null);
    try {
      const adapter = await cloakIpc.downloadUnfilteredAdapter(model.id);
      if (adapter.installed) onAnnounce("Downloaded and checked the Unfiltered adapter");
    } catch (err) {
      setCatalogError(String(err));
    } finally {
      setAdapterDownloading(false);
      await refreshCatalogAndRuntime();
    }
  };

  const handlePauseAdapter = async (adapter: UnfilteredAdapterDto) => {
    try {
      if (await cloakIpc.pauseGgufDownload(adapter.id)) onAnnounce("Paused the Unfiltered adapter");
    } catch (err) {
      setCatalogError(String(err));
    }
  };

  // Turning Unfiltered on starts the adapter's download when it isn't on this PC yet (the Mac's toggle).
  const handleUnfiltered = async (on: boolean, model: GgufModelStatusDto, adapter: UnfilteredAdapterDto) => {
    try {
      onStateUpdated(await cloakIpc.setUnfilteredLocal(on));
    } catch (err) {
      setCatalogError(String(err));
      return;
    }
    if (on && !adapter.installed && !adapterDownloading) await handleDownloadAdapter(model);
  };

  const renderUnfiltered = (model: GgufModelStatusDto, adapter: UnfilteredAdapterDto) => {
    const adapterActive = adapterDownloading || activeDownloadSet.has(adapter.id);
    const prog = adapterActive ? downloadProgress[adapter.id] : undefined;
    const bytes = prog?.downloadedBytes ?? adapter.downloadedBytes;
    const size = formatFileSize(adapter.totalBytes);
    const status = adapterActive
      ? `${downloadWord(prog?.phase)} · ${formatFileSize(bytes)} of ${size}`
      : adapter.installed
        ? `Adapter downloaded · ${size}`
        : adapter.downloadedBytes > 0
          ? `Paused · ${formatFileSize(bytes)} of ${size}`
          : state.unfilteredLocal
            ? `Adapter needed · ${size}`
            : `${size} download`;

    return (
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="min-w-0 flex-1">
          <p className="text-[13px] font-medium">Unfiltered</p>
          <p className="mt-0.5 truncate text-[12px]" style={{ color: "var(--text-secondary)" }}>
            Removes refusals, about 1.5% less accurate. Applies from its next start.
          </p>
          {/* One line in every state, so the row keeps its height as the download goes. */}
          <p className="mt-0.5 truncate text-[12px] tabular-nums" style={{ color: "var(--text-secondary)" }}>
            {status}
            {" · "}
            <a
              href={`https://huggingface.co/${adapter.repo}`}
              target="_blank"
              rel="noreferrer"
              aria-label="View the Unfiltered adapter on Hugging Face"
              className="inline-flex items-center gap-0.5 underline-offset-2 hover:underline"
              style={{ color: "var(--text-secondary)" }}
            >
              Hugging Face
              <ArrowUpRight aria-hidden="true" className="h-3 w-3" />
            </a>
          </p>
        </div>
        <div className="flex w-[300px] max-w-full items-center justify-end gap-2">
          {adapterActive ? (
            <button
              type="button"
              aria-label="Pause the Unfiltered adapter"
              onClick={() => void handlePauseAdapter(adapter)}
              className="cloak-btn-secondary inline-flex items-center gap-1"
            >
              <Pause aria-hidden="true" className="h-3 w-3" />
              Pause
            </button>
          ) : (
            state.unfilteredLocal &&
            !adapter.installed && (
              <button
                type="button"
                aria-label={`${adapter.downloadedBytes > 0 ? "Continue" : "Download"} the Unfiltered adapter`}
                onClick={() => void handleDownloadAdapter(model)}
                className="cloak-btn-secondary inline-flex items-center gap-1.5"
              >
                <Download aria-hidden="true" className="h-3.5 w-3.5" />
                {adapter.downloadedBytes > 0 ? "Continue" : "Download"}
              </button>
            )
          )}
          <Switch
            label="Unfiltered"
            checked={state.unfilteredLocal}
            onChange={(on) => void handleUnfiltered(on, model, adapter)}
          />
        </div>
      </div>
    );
  };

  const handleDeleteModel = async (model: GgufModelStatusDto) => {
    setDeletingId(model.id);
    setCatalogError(null);
    try {
      await cloakIpc.deleteGgufModel(model.id);
      setDownloadProgress((prev) => {
        const next = { ...prev };
        delete next[model.id];
        return next;
      });
      await refreshCatalogAndRuntime();
      onAnnounce(`Deleted ${model.name} from this PC`);
    } catch (err) {
      setCatalogError(String(err));
    } finally {
      setDeletingId(null);
    }
  };

  const handleStartLlama = async (model: GgufModelStatusDto) => {
    setLlamaBusy(true);
    setCatalogError(null);
    try {
      const status = await cloakIpc.startManagedLlama(model.id);
      setManagedLlama(status);
      const nextState = await cloakIpc.getAppState();
      onStateUpdated(nextState);
      await onRefreshServers();
      onAnnounce(status.summary);
    } catch (err) {
      // A stop with a fix shows in the model bar in plain words.
      const status = await cloakIpc.getManagedLlamaStatus();
      setManagedLlama(status);
      if (!status.stop) setCatalogError(String(err));
    } finally {
      setLlamaBusy(false);
    }
  };

  /** Show in File Explorer, beside Repair Model: the model's folder; nothing in it is changed. */
  const handleShowModel = async (modelId: string) => {
    try {
      await cloakIpc.showGgufModel(modelId);
    } catch (err) {
      setCatalogError(String(err));
    }
  };

  const handleStopLlama = async () => {
    setLlamaBusy(true);
    setCatalogError(null);
    try {
      const status = await cloakIpc.stopManagedLlama();
      setManagedLlama(status);
      await onRefreshServers();
      onAnnounce("Stopped the local model");
    } catch (err) {
      setCatalogError(String(err));
    } finally {
      setLlamaBusy(false);
    }
  };

  const addFolderByPath = async (folderPath: string) => {
    const trimmed = folderPath.trim();
    if (!trimmed) {
      setRagError("Enter a valid folder path on this PC.");
      return;
    }
    setAddingFolder(true);
    setRagError(null);
    try {
      const added = await cloakIpc.addRagFolder(trimmed);
      await onRefreshRag();
      setManualFolderPath("");
      setShowManualFolderModal(false);
      onAnnounce(
        `Indexed ${added.name} (${added.fileCount} files, ${added.chunkCount} passages)`
      );
    } catch (err) {
      setRagError(String(err));
    } finally {
      setAddingFolder(false);
    }
  };

  const handleAddFolderClick = async () => {
    setRagError(null);
    if (!isTauriRuntime()) {
      setShowManualFolderModal(true);
      return;
    }
    try {
      const picked = await pickFolderDialog();
      if (picked) {
        await addFolderByPath(picked);
      }
    } catch (err) {
      setRagError(String(err));
    }
  };

  const handleReindexFolder = async (folder: RagFolderDto) => {
    setReindexingId(folder.id);
    setRagError(null);
    try {
      const updated = await cloakIpc.reindexRagFolder(folder.id);
      await onRefreshRag();
      onAnnounce(`Reindexed ${updated.name} (${updated.chunkCount} passages)`);
    } catch (err) {
      setRagError(String(err));
    } finally {
      setReindexingId(null);
    }
  };

  const handleRemoveFolder = async (folder: RagFolderDto) => {
    setRagError(null);
    try {
      await cloakIpc.removeRagFolder(folder.id);
      await onRefreshRag();
      setSearchHits(null);
      onAnnounce(`Removed ${folder.name} from local index`);
    } catch (err) {
      setRagError(String(err));
    }
  };

  const handleClearIndex = async () => {
    setClearingIndex(true);
    setRagError(null);
    try {
      setRagSize(await cloakIpc.clearRagIndex());
      await onRefreshRag();
      setSearchHits(null);
      onAnnounce("Cleared the folder index");
    } catch (err) {
      setRagError(String(err));
    } finally {
      setClearingIndex(false);
    }
  };

  const handleSearchRag = async (e: React.FormEvent) => {
    e.preventDefault();
    const q = searchQuery.trim();
    if (!q) {
      setSearchHits(null);
      return;
    }
    setSearching(true);
    setRagError(null);
    try {
      const hits = await cloakIpc.searchRag(q, 6);
      setSearchHits(hits);
    } catch (err) {
      setRagError(String(err));
    } finally {
      setSearching(false);
    }
  };

  const renderModelCard = (model: GgufModelStatusDto) => {
    const isRunningHere =
      managedLlama?.running && managedLlama.modelId === model.id;
    const isSelected = state.localServerUrl === null && state.defaultModel === model.name;
    const isDownloading = activeDownloadSet.has(model.id);
    const isDeleting = deletingId === model.id;
    const prog = isDownloading ? downloadProgress[model.id] : undefined;
    const isPaused = !model.installed && !isDownloading && model.downloadedBytes > 0;
    const shownBytes = prog?.downloadedBytes ?? model.downloadedBytes;
    const shownPercent = Math.min(100, (shownBytes / Math.max(model.totalBytes, 1)) * 100);

    return (
      <div
        key={model.id}
        className="rounded-[8px] p-3.5 space-y-2.5"
        style={{
          background: isRunningHere || isSelected ? "var(--bg-card-subtle)" : "var(--bg-card)",
          border:
            isRunningHere || isSelected
              ? "1px solid var(--border-strong)"
              : "1px solid var(--border-hairline)",
        }}
      >
        <div className="flex flex-wrap items-start justify-between gap-3">
          <div className="min-w-0 flex-1 space-y-1">
            <div className="flex flex-wrap items-center gap-2">
              <span
                className="text-[11px] font-semibold uppercase tracking-[0.05em]"
                style={{ color: "var(--text-muted)" }}
              >
                {roleLabel(model.role)}
              </span>
              <span className="text-[13.5px] font-semibold">{model.name}</span>
              {model.recommended && <StatusPill tone="green">Recommended</StatusPill>}
              {catalog?.memoryGb != null && catalog.memoryGb < model.needsMemoryGb && (
                <span className="inline-flex" title="Needs more memory than this PC has">
                  <StatusPill tone="amber">Needs {model.needsMemoryGb} GB RAM</StatusPill>
                </span>
              )}
              {isRunningHere && (
                <StatusPill
                  tone="green"
                  icon={<CheckCircle2 aria-hidden="true" className="h-3 w-3" />}
                >
                  Serving
                </StatusPill>
              )}
              {!isRunningHere && model.installed && (
                <StatusPill tone="neutral">Installed</StatusPill>
              )}
            </div>
            <p className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
              {model.quant}
              {model.sha256Prefix ? ` · sha256:${model.sha256Prefix}` : ""}
              {" · "}
              <a
                href={`https://huggingface.co/${model.repo}`}
                target="_blank"
                rel="noreferrer"
                aria-label={`View ${model.name} on Hugging Face`}
                className="inline-flex items-center gap-0.5 underline-offset-2 hover:underline"
                style={{ color: "var(--text-secondary)" }}
              >
                Hugging Face
                <ArrowUpRight aria-hidden="true" className="h-3 w-3" />
              </a>
            </p>
          </div>

          <div className="flex shrink-0 flex-wrap items-center gap-1.5">
            {model.installed ? (
              <>
                {isRunningHere ? (
                  <button
                    type="button"
                    disabled={llamaBusy}
                    onClick={() => void handleStopLlama()}
                    className="cloak-btn-secondary inline-flex items-center gap-1"
                  >
                    <Square aria-hidden="true" className="h-3 w-3" />
                    Stop
                  </button>
                ) : (
                  <button
                    type="button"
                    aria-label={`Start ${model.name}`}
                    disabled={llamaBusy || !catalog?.llamaServerAvailable || !model.filename.toLowerCase().endsWith(".gguf")}
                    title={
                      catalog?.llamaServerAvailable
                        ? "Run this model on this PC"
                        : "Engine unavailable"
                    }
                    onClick={() => void handleStartLlama(model)}
                    className="cloak-btn-primary inline-flex items-center gap-1"
                  >
                    <Play aria-hidden="true" className="h-3 w-3" />
                    Start model
                  </button>
                )}
                <button
                  type="button"
                  disabled={isDeleting || isRunningHere}
                  aria-label={`Delete ${model.name}`}
                  title={isRunningHere ? "Stop the model before deleting it" : "Delete from this PC"}
                  onClick={() => void handleDeleteModel(model)}
                  className="cloak-btn-secondary inline-flex items-center gap-1"
                >
                  <Trash2 aria-hidden="true" className="h-3.5 w-3.5" />
                  {isDeleting ? "Deleting…" : "Delete"}
                </button>
              </>
            ) : isDownloading ? (
              <>
                <button
                  type="button"
                  aria-label={`Pause ${model.name}`}
                  onClick={() => void handlePauseDownload(model)}
                  className="cloak-btn-secondary inline-flex items-center gap-1"
                >
                  <Pause aria-hidden="true" className="h-3 w-3" />
                  Pause
                </button>
                <button
                  type="button"
                  aria-label={`Cancel ${model.name}`}
                  onClick={() => setCancelling(model)}
                  className="cloak-btn-secondary inline-flex items-center gap-1"
                >
                  <X aria-hidden="true" className="h-3.5 w-3.5" />
                  Cancel
                </button>
              </>
            ) : (
              <>
                <button
                  type="button"
                  aria-label={`${isPaused ? "Continue" : "Download"} ${model.name}`}
                  disabled={anyModelDownloading}
                  onClick={() => void handleDownloadModel(model)}
                  className="cloak-btn-primary inline-flex items-center gap-1.5"
                >
                  <Download aria-hidden="true" className="h-3.5 w-3.5" />
                  {isPaused ? "Continue" : "Download"}
                </button>
                {isPaused && (
                  <button
                    type="button"
                    disabled={isDeleting}
                    aria-label={`Delete ${model.name}`}
                    onClick={() => void handleDeleteModel(model)}
                    className="cloak-btn-secondary inline-flex items-center gap-1"
                  >
                    <Trash2 aria-hidden="true" className="h-3.5 w-3.5" />
                    {isDeleting ? "Deleting…" : "Delete"}
                  </button>
                )}
              </>
            )}
          </div>
        </div>

        <div className="flex flex-wrap items-center justify-between gap-2 pt-0.5 text-[11.5px]">
          {isDownloading || isPaused ? (
            // The download's progress takes the place of the size line, so the card keeps its height.
            <div
              className="flex min-w-[240px] flex-1 items-center gap-3 tabular-nums"
              style={{ color: "var(--text-secondary)" }}
            >
              <div
                className="h-[5px] flex-1 overflow-hidden rounded-full"
                style={{ background: "var(--bg-hover)" }}
                role="progressbar"
                aria-label={`${downloadWord(isPaused ? "paused" : prog?.phase)} ${model.name}`}
                aria-valuemin={0}
                aria-valuemax={100}
                aria-valuenow={Math.round(shownPercent)}
              >
                <div
                  className="h-full w-full origin-left rounded-full transition-transform duration-150 ease-[var(--ease-out)]"
                  style={{
                    transform: `scaleX(${Math.max(0, Math.min(1, shownPercent / 100))})`,
                    background: isPaused ? "var(--text-muted)" : "var(--status-green)",
                  }}
                />
              </div>
              <span className="shrink-0">
                {downloadWord(isPaused ? "paused" : prog?.phase)} ·{" "}
                {formatBytesProgress(shownBytes, model.totalBytes)}
              </span>
            </div>
          ) : (
            <div
              className="flex flex-wrap items-center gap-4 tabular-nums"
              style={{ color: "var(--text-secondary)" }}
            >
              <span className="inline-flex items-center gap-1">
                <HardDrive aria-hidden="true" className="h-3.5 w-3.5" />
                Download: <strong>{model.downloadGb.toFixed(1)} GB</strong>
              </span>
              <span>
                Memory: <strong>{model.workingMemoryGb.toFixed(1)} GB</strong>
              </span>
              <span>
                Tested context: <strong>{model.testedContext}</strong>
              </span>
            </div>
          )}

          <div className="flex flex-wrap gap-1.5">
            {model.hasVisionMmproj && (
              <span
                className="rounded-full px-2 py-0.5 text-[11px] font-medium"
                style={{
                  background: "var(--status-green-bg)",
                  color: "var(--status-green)",
                }}
              >
                Vision
              </span>
            )}
            {model.capabilities.map((cap) => (
              <span
                key={cap}
                className="rounded-full px-2 py-0.5 text-[11px] font-medium"
                style={{
                  background: "var(--bg-hover)",
                  color: "var(--text-secondary)",
                }}
              >
                {cap}
              </span>
            ))}
          </div>
        </div>
      </div>
    );
  };

  /** The rewording model's row: its size, its download with Pause and Cancel, and why it can't download or run. */
  const renderRewording = (model: RewordingModelDto) => {
    const underWay = rewordingBusy || model.state === "downloading";
    const prog = underWay ? downloadProgress[model.id] : undefined;
    const isPaused = model.state === "notInstalled" && !underWay && model.downloadedBytes > 0;
    const shownBytes = prog?.downloadedBytes ?? model.downloadedBytes;
    const shownPercent = Math.min(100, (shownBytes / Math.max(model.totalBytes, 1)) * 100);
    const word = downloadWord(isPaused ? "paused" : prog?.phase);

    return (
      <div
        className="rounded-[8px] p-3.5 space-y-2.5"
        style={{ background: "var(--bg-card)", border: "1px solid var(--border-hairline)" }}
      >
        <div className="flex flex-wrap items-start justify-between gap-3">
          <div className="min-w-0 flex-1 space-y-1">
            <div className="flex flex-wrap items-center gap-2">
              <span className="text-[13.5px] font-semibold">{model.name}</span>
              {model.state === "installed" && <StatusPill tone="neutral">Installed</StatusPill>}
            </div>
            {model.blocked && (
              <p className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
                {model.blocked}
              </p>
            )}
          </div>

          <div className="flex shrink-0 flex-wrap items-center gap-1.5">
            {underWay ? (
              <>
                <button
                  type="button"
                  aria-label={`Pause ${model.name}`}
                  onClick={() => void handlePauseRewording(model)}
                  className="cloak-btn-secondary inline-flex items-center gap-1"
                >
                  <Pause aria-hidden="true" className="h-3 w-3" />
                  Pause
                </button>
                <button
                  type="button"
                  aria-label={`Cancel ${model.name}`}
                  onClick={() => setCancelling(model)}
                  className="cloak-btn-secondary inline-flex items-center gap-1"
                >
                  <X aria-hidden="true" className="h-3.5 w-3.5" />
                  Cancel
                </button>
              </>
            ) : (
              model.state === "notInstalled" && (
                <button
                  type="button"
                  aria-label={`${isPaused ? "Continue" : "Download"} ${model.name}`}
                  disabled={model.blocked !== null}
                  onClick={() => void handleDownloadRewording(model)}
                  className="cloak-btn-primary inline-flex items-center gap-1.5"
                >
                  <Download aria-hidden="true" className="h-3.5 w-3.5" />
                  {isPaused ? "Continue" : "Download"}
                </button>
              )
            )}
          </div>
        </div>

        {underWay || isPaused ? (
          <div className="flex items-center gap-3 pt-0.5 text-[11.5px] tabular-nums" style={{ color: "var(--text-secondary)" }}>
            <div
              className="h-[5px] flex-1 overflow-hidden rounded-full"
              style={{ background: "var(--bg-hover)" }}
              role="progressbar"
              aria-label={`${word} ${model.name}`}
              aria-valuemin={0}
              aria-valuemax={100}
              aria-valuenow={Math.round(shownPercent)}
            >
              <div
                className="h-full w-full origin-left rounded-full transition-transform duration-150 ease-[var(--ease-out)]"
                style={{
                  transform: `scaleX(${Math.max(0, Math.min(1, shownPercent / 100))})`,
                  background: isPaused ? "var(--text-muted)" : "var(--status-green)",
                }}
              />
            </div>
            <span className="shrink-0">
              {word} · {formatBytesProgress(shownBytes, model.totalBytes)}
            </span>
          </div>
        ) : (
          <div className="flex flex-wrap items-center gap-4 pt-0.5 text-[11.5px] tabular-nums" style={{ color: "var(--text-secondary)" }}>
            <span className="inline-flex items-center gap-1">
              <HardDrive aria-hidden="true" className="h-3.5 w-3.5" />
              Download: <strong>{formatFileSize(model.totalBytes)}</strong>
            </span>
            <span>
              Memory: <strong>{model.needsMemoryGb} GB</strong>
            </span>
          </div>
        )}
      </div>
    );
  };

  return (
    <div className="mx-auto max-w-[860px] space-y-5 pb-8">
      <header className="space-y-1">
        <h1 className="text-[22px] font-semibold tracking-tight">Local Models</h1>
      </header>

      {/* ================================================================
          1. Built-in GGUF Catalog & Managed llama-server Runtime
         ================================================================ */}
      <section aria-labelledby="gguf-catalog-heading" className="cloak-card p-5 space-y-4">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div>
            <h2 id="gguf-catalog-heading" className="text-[15px] font-semibold tracking-tight">
              Built-in Models
            </h2>
          </div>

          <div className="flex flex-wrap items-center gap-2">
            <StatusPill
              tone="green"
              icon={<Cpu aria-hidden="true" className="h-3 w-3" />}
            >
              {catalog?.gpuBackend ?? "Detecting GPU…"}
            </StatusPill>
            {catalog?.memoryGb != null && (
              <StatusPill
                tone="neutral"
                icon={<MemoryStick aria-hidden="true" className="h-3 w-3" />}
              >
                {catalog.memoryGb} GB RAM
              </StatusPill>
            )}
            <StatusPill
              tone={catalog?.llamaServerAvailable ? "green" : "amber"}
            >
              {catalog?.llamaServerAvailable ? "Engine ready" : "Engine unavailable"}
            </StatusPill>
          </div>
        </div>

        {/* Managed llama-server Live Bar; its height holds two lines, so a stop moves nothing below. */}
        {managedLlama && (
          <div
            className="flex min-h-[54px] items-center justify-between gap-3 rounded-[8px] px-3.5 py-2.5 text-[12.5px]"
            style={{
              background: "var(--bg-card-subtle)",
              border: "1px solid var(--border-hairline)",
            }}
          >
            <div className="flex items-center gap-2 min-w-0">
              <span
                aria-hidden="true"
                className="h-2 w-2 shrink-0 rounded-full"
                style={{
                  background: llamaStop
                    ? "var(--status-amber)"
                    : managedLlama.running
                      ? "var(--status-green)"
                      : "var(--text-muted)",
                }}
              />
              {llamaStop ? (
                <p className="min-w-0 leading-4 line-clamp-2" title={`${llamaStop.title} ${llamaStop.remedy}`}>
                  <span className="font-medium">{llamaStop.title}</span>{" "}
                  <span style={{ color: "var(--text-secondary)" }}>{llamaStop.remedy}</span>
                </p>
              ) : (
                <span className="truncate">{managedLlama.summary}</span>
              )}
            </div>
            <div className="flex shrink-0 items-center gap-2">
              {repairModel && (
                <>
                  <button
                    type="button"
                    onClick={() => void handleShowModel(repairModel.id)}
                    className="cloak-btn-secondary shrink-0"
                  >
                    Show in File Explorer
                  </button>
                  <button
                    type="button"
                    disabled={downloadingId !== null}
                    onClick={() => void handleDownloadModel(repairModel)}
                    className="cloak-btn-primary shrink-0"
                  >
                    Repair Model
                  </button>
                </>
              )}
              {managedLlama.running && (
                <button
                  type="button"
                  disabled={llamaBusy}
                  onClick={() => void handleStopLlama()}
                  className="cloak-btn-secondary inline-flex shrink-0 items-center gap-1"
                >
                  <Square aria-hidden="true" className="h-3 w-3" />
                  Stop Model
                </button>
              )}
            </div>
          </div>
        )}

        <div className="flex flex-wrap items-center justify-between gap-3">
          <div className="min-w-0 flex-1">
            <p className="text-[13px] font-medium">Thinking Depth</p>
            <p className="mt-0.5 truncate text-[12px]" style={{ color: "var(--text-secondary)" }}>
              {RESPONSE_EFFORT_META[state.responseEffort].detail}
            </p>
          </div>
          <div className="w-[300px] max-w-full">
            <SegmentedControl<ResponseEffort>
              ariaLabel="Thinking depth"
              value={state.responseEffort}
              onChange={(next) => void handleThinkingDepth(next)}
              options={(Object.keys(RESPONSE_EFFORT_META) as ResponseEffort[]).map((value) => ({
                value,
                label: RESPONSE_EFFORT_META[value].title,
              }))}
            />
          </div>
        </div>

        <div className="flex flex-wrap items-center justify-between gap-3">
          <div className="min-w-0 flex-1">
            <p className="text-[13px] font-medium">Free Memory</p>
            <p className="mt-0.5 text-[12px]" style={{ color: "var(--text-secondary)" }}>
              Unloads the model after idle time. Applies from its next start.
            </p>
          </div>
          <div className="w-[300px] max-w-full">
            <SegmentedControl<FreeMemory>
              ariaLabel="Free memory"
              value={state.freeMemory}
              onChange={(next) => void handleFreeMemory(next)}
              options={[
                { value: "fiveMinutes", label: "5 min" },
                { value: "fifteenMinutes", label: "15 min" },
                { value: "oneHour", label: "1 hour" },
                { value: "never", label: "Never" },
              ]}
            />
          </div>
        </div>

        {unfilteredModel?.unfiltered && renderUnfiltered(unfilteredModel, unfilteredModel.unfiltered)}

        {catalogError && (
          <p role="alert" className="text-[12.5px]" style={{ color: "var(--status-red)" }}>
            {catalogError}
          </p>
        )}

        {catalogLoading ? (
          <div className="space-y-2.5" aria-busy="true">
            {[1, 2, 3].map((k) => (
              <div
                key={k}
                className="h-[88px] rounded-[8px]"
                style={{
                  background: "var(--bg-card-subtle)",
                  border: "1px solid var(--border-hairline)",
                }}
              />
            ))}
          </div>
        ) : (
          <>
            <div className="space-y-2.5">
              {primaryModels.map(renderModelCard)}
            </div>

            {specialistModels.length > 0 && (
              <Disclosure
                title="More models"
                subtitle={`${specialistModels.length} models`}
                open={showMoreModels}
                onToggle={() => setShowMoreModels((v) => !v)}
              >
                <div className="space-y-2.5">
                  {specialistModels.map(renderModelCard)}
                </div>
              </Disclosure>
            )}

            {/* The Mac's "More models & Evaluation Catalog…" (`SettingsView.swift:2943`). */}
            <Disclosure
              title="Candidates"
              subtitle={`${MODEL_CANDIDATES.length} models`}
              open={showCandidates}
              onToggle={() => setShowCandidates((v) => !v)}
            >
              <ul className="space-y-3">
                {MODEL_CANDIDATES.map((model) => {
                  const fits = catalog?.memoryGb == null || catalog.memoryGb >= model.needsMemoryGb;
                  return (
                    <li key={model.id} className="space-y-0.5" style={{ opacity: fits ? 1 : 0.78 }}>
                      <div className="flex flex-wrap items-center gap-1.5">
                        <span className="text-[13px] font-medium">{model.name}</span>
                        <StatusPill tone={model.experimental ? "amber" : "neutral"}>
                          {model.experimental ? "Experimental" : "Eval candidate"}
                        </StatusPill>
                        {!fits && <StatusPill tone="amber">Needs ≥{model.needsMemoryGb} GB</StatusPill>}
                        <a
                          href={`https://huggingface.co/${model.repo}`}
                          target="_blank"
                          rel="noreferrer"
                          aria-label={`View ${model.repo} on Hugging Face`}
                          className="ml-auto inline-flex items-center gap-0.5 text-[12px] underline-offset-2 hover:underline"
                          style={{ color: "var(--text-secondary)" }}
                        >
                          Hugging Face
                          <ArrowUpRight aria-hidden="true" className="h-3 w-3" />
                        </a>
                      </div>
                      <p className="text-[12px] tabular-nums" style={{ color: "var(--text-secondary)" }}>
                        {model.role} · {candidateResources(model)} · {model.engine}
                      </p>
                      <p className="text-[12px]" style={{ color: "var(--text-muted)" }}>
                        {model.evidence}
                      </p>
                    </li>
                  );
                })}
              </ul>
              <p className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
                Candidates are checked for task completion, speed, peak memory, loops and cancelling before they
                join Built-in Models. Cloak does not download or run them yet.
              </p>
            </Disclosure>
          </>
        )}

        {catalog?.modelsDir && (
          <p className="font-mono-cloak text-[11px] truncate" style={{ color: "var(--text-muted)" }}>
            Models folder: {catalog.modelsDir}
          </p>
        )}
      </section>

      {/* The model that rewords Chat's messages, apart from the models above (`Prompt Rewriter` on the Mac). */}
      <section aria-labelledby="rewriter-heading" className="cloak-card p-5 space-y-4">
        <h2 id="rewriter-heading" className="text-[15px] font-semibold tracking-tight">
          Prompt Rewriter
        </h2>
        {rewording && renderRewording(rewording)}
        {rewordingError && (
          <p role="alert" className="text-[12.5px]" style={{ color: "var(--status-red)" }}>
            {rewordingError}
          </p>
        )}
        <p className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
          Rewords your messages on this PC before they go to zkAPI, Boundless or Venice. Not used for Local AI chats.
        </p>
      </section>

      {/* ================================================================
          2. Live Loopback Local Server Auto-Discovery
         ================================================================ */}
      <section aria-labelledby="loopback-heading" className="cloak-card p-5 space-y-4">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div>
            <h2 id="loopback-heading" className="text-[15px] font-semibold tracking-tight">
              Local Servers
            </h2>
          </div>

          <div className="flex items-center gap-2">
            {state.localServerUrl !== null && (
              <>
                {!canUseBuiltIn && (
                  <span className="text-[12px]" style={{ color: "var(--text-muted)" }}>
                    Download a model first
                  </span>
                )}
                <button
                  type="button"
                  disabled={!canUseBuiltIn || selectingKey === "builtin" || llamaBusy}
                  onClick={() => void handleUseBuiltIn()}
                  className="cloak-btn-secondary"
                >
                  Use Built-in
                </button>
              </>
            )}
            <button
              type="button"
              disabled={scanning}
              onClick={() => void handleRescan()}
              className="cloak-btn-secondary inline-flex items-center gap-1.5"
            >
              <RefreshCw
                aria-hidden="true"
                className={`h-3.5 w-3.5 ${scanning ? "animate-spin" : ""}`}
              />
              {scanning ? "Scanning…" : "Rescan"}
            </button>
          </div>
        </div>

        <p className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
          Looks only on this PC, never your network or the internet.{" "}
          {lastScannedAt ? `Last scanned at ${lastScannedAt}.` : ""}
        </p>

        {serverError && (
          <p role="alert" className="text-[12.5px]" style={{ color: "var(--status-red)" }}>
            {serverError}
          </p>
        )}

        {localServers.length === 0 ? (
          <div
            className="rounded-[8px] p-4 space-y-2.5"
            style={{
              background: "var(--bg-card-subtle)",
              border: "1px solid var(--border-hairline)",
            }}
          >
            <p className="text-[13px] font-medium">
              No local AI server found yet.
            </p>
            <p className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
              Start one of these apps, then click <strong>Rescan</strong> to use its models in Chat and Connected Apps for $0:
            </p>
            <div className="flex flex-wrap gap-2 pt-0.5">
              {STANDARD_LOCAL_SERVERS.map((name) => (
                <span
                  key={name}
                  className="inline-flex items-center gap-1.5 rounded-[6px] px-2.5 py-1 text-[11.5px]"
                  style={{
                    background: "var(--bg-card)",
                    border: "1px solid var(--border-hairline)",
                  }}
                >
                  <span className="font-medium">{name}</span>
                </span>
              ))}
            </div>
          </div>
        ) : (
          <div className="space-y-2.5">
            {localServers.map((srv) => {
              const hostPort = extractHostPort(srv.baseUrl);
              return (
                <div
                  key={`${srv.kind}-${srv.baseUrl}`}
                  className="rounded-[8px] p-3.5 space-y-2.5"
                  style={{
                    background: srv.active ? "var(--bg-card-subtle)" : "var(--bg-card)",
                    border: srv.active
                      ? "1px solid var(--border-strong)"
                      : "1px solid var(--border-hairline)",
                  }}
                >
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <div className="flex flex-wrap items-center gap-2">
                      <Server
                        aria-hidden="true"
                        className="h-4 w-4 shrink-0"
                        style={{ color: "var(--text-secondary)" }}
                      />
                      <span className="text-[13.5px] font-semibold">{srv.kind}</span>
                      <StatusPill
                        tone="green"
                        icon={<CheckCircle2 aria-hidden="true" className="h-3 w-3" />}
                      >
                        {srv.active ? "Active" : "Live"}
                      </StatusPill>
                      <code
                        className="font-mono-cloak tabular-nums rounded-[5px] px-2 py-0.5 text-[11.5px]"
                        style={{
                          background: "var(--bg-card-subtle)",
                          border: "1px solid var(--border-hairline)",
                          color: "var(--text-secondary)",
                        }}
                      >
                        {hostPort}
                      </code>
                    </div>
                    <span className="tabular-nums text-[11.5px]" style={{ color: "var(--text-muted)" }}>
                      {srv.models.length} {srv.models.length === 1 ? "model" : "models"}
                    </span>
                  </div>

                  {srv.models.length === 0 ? (
                    <p className="text-[12px]" style={{ color: "var(--text-muted)" }}>
                      This server has no models loaded yet.
                    </p>
                  ) : (
                    <div className="flex flex-wrap gap-2">
                      {srv.models.map((model) => {
                        const isActiveModel =
                          srv.active && state.defaultModel === model;
                        const isBusy = selectingKey === `${srv.baseUrl}::${model}`;
                        return (
                          <div
                            key={model}
                            className="inline-flex items-center gap-2 rounded-[7px] pl-2.5 pr-1.5 py-1 text-[12px]"
                            style={{
                              background: "var(--bg-card)",
                              border: isActiveModel
                                ? "1px solid var(--status-green-border)"
                                : "1px solid var(--border-hairline)",
                            }}
                          >
                            <code className="font-mono-cloak">{model}</code>
                            <button
                              type="button"
                              disabled={isActiveModel || isBusy}
                              onClick={() =>
                                void handleSelectServerModel(srv.baseUrl, model)
                              }
                              className={
                                isActiveModel
                                  ? "cloak-btn-secondary py-0.5 px-2 text-[11px]"
                                  : "cloak-btn-primary py-0.5 px-2 text-[11px]"
                              }
                            >
                              {isActiveModel
                                ? "In use"
                                : isBusy
                                  ? "Switching…"
                                  : "Use model"}
                            </button>
                          </div>
                        );
                      })}
                    </div>
                  )}
                </div>
              );
            })}
          </div>
        )}
      </section>

      {/* ================================================================
          3. Local Folders & Obsidian Notes (SQLite FTS5 RAG)
         ================================================================ */}
      <section aria-labelledby="rag-heading" className="cloak-card p-5 space-y-4">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div>
            <h2 id="rag-heading" className="text-[15px] font-semibold tracking-tight">
              Local Folders
            </h2>
          </div>

          <div className="flex items-center gap-2">
            <button
              type="button"
              onClick={() => {
                setRagError(null);
                setShowManualFolderModal(true);
              }}
              className="cloak-btn-secondary"
            >
              Enter path…
            </button>
            <button
              type="button"
              disabled={addingFolder}
              onClick={() => void handleAddFolderClick()}
              className="cloak-btn-primary inline-flex items-center gap-1.5"
            >
              <FolderPlus aria-hidden="true" className="h-3.5 w-3.5" />
              {addingFolder ? "Indexing…" : "Add folder…"}
            </button>
          </div>
        </div>

        <p className="text-[12.5px]" style={{ color: "var(--text-secondary)" }}>
          Indexes Markdown and plain-text notes, with their tags and links. Skips <code className="font-mono-cloak">.env</code> files, keys, <code className="font-mono-cloak">.git</code> and <code className="font-mono-cloak">.obsidian</code>. Your files never leave this PC.
        </p>

        {ragError && (
          <p role="alert" className="text-[12.5px]" style={{ color: "var(--status-red)" }}>
            {ragError}
          </p>
        )}

        {ragFolders.length === 0 ? (
          <div
            className="rounded-[8px] p-4 text-[12.5px]"
            style={{
              background: "var(--bg-card-subtle)",
              border: "1px solid var(--border-hairline)",
              color: "var(--text-secondary)",
            }}
          >
            No folders yet. Click <strong>Add folder…</strong> so Local Chat can answer from your notes and cite the exact lines.
          </div>
        ) : (
          <div
            className="divide-y rounded-[8px]"
            style={{
              border: "1px solid var(--border-hairline)",
              background: "var(--bg-card-subtle)",
            }}
          >
            {ragFolders.map((folder, idx) => {
              const isReindexing = reindexingId === folder.id;
              return (
                <div
                  key={folder.id}
                  className="p-3.5 space-y-2"
                  style={
                    idx > 0
                      ? { borderTop: "1px solid var(--border-hairline)" }
                      : undefined
                  }
                >
                  <div className="flex flex-wrap items-start justify-between gap-2">
                    <div className="min-w-0 flex-1 space-y-0.5">
                      <div className="flex flex-wrap items-center gap-2">
                        <BookOpen
                          aria-hidden="true"
                          className="h-4 w-4 shrink-0"
                          style={{ color: "var(--text-secondary)" }}
                        />
                        <span className="text-[13.5px] font-semibold">
                          {folder.name}
                        </span>
                        {folder.watching && (
                          <StatusPill
                            tone="green"
                            icon={<CheckCircle2 aria-hidden="true" className="h-3 w-3" />}
                          >
                            Watching
                          </StatusPill>
                        )}
                      </div>
                      <p
                        className="font-mono-cloak truncate text-[11.5px]"
                        style={{ color: "var(--text-muted)" }}
                        title={folder.path}
                      >
                        {folder.path}
                      </p>
                    </div>

                    <div className="flex shrink-0 items-center gap-1.5">
                      <button
                        type="button"
                        disabled={isReindexing}
                        onClick={() => void handleReindexFolder(folder)}
                        className="cloak-btn-secondary inline-flex items-center gap-1"
                      >
                        <RefreshCw
                          aria-hidden="true"
                          className={`h-3.5 w-3.5 ${isReindexing ? "animate-spin" : ""}`}
                        />
                        {isReindexing ? "Reindexing…" : "Reindex"}
                      </button>
                      <button
                        type="button"
                        aria-label={`Remove ${folder.name}`}
                        onClick={() => void handleRemoveFolder(folder)}
                        className="cloak-btn-secondary inline-flex items-center gap-1"
                      >
                        <Trash2 aria-hidden="true" className="h-3.5 w-3.5" />
                        Remove
                      </button>
                    </div>
                  </div>

                  <div
                    className="flex flex-wrap items-center gap-3.5 text-[11.5px] tabular-nums"
                    style={{ color: "var(--text-secondary)" }}
                  >
                    <span>
                      <strong>{folder.fileCount}</strong> files
                    </span>
                    <span>
                      <strong>{folder.chunkCount}</strong> passages
                    </span>
                    <span className="inline-flex items-center gap-1">
                      <Hash aria-hidden="true" className="h-3 w-3" />
                      <strong>{folder.tagCount}</strong> tags
                    </span>
                    <span className="inline-flex items-center gap-1">
                      <Link2 aria-hidden="true" className="h-3 w-3" />
                      <strong>{folder.wikilinkCount}</strong> links
                    </span>
                    {folder.lastIndexedAt && (
                      <span style={{ color: "var(--text-muted)" }}>
                        Indexed {formatRelativeTime(folder.lastIndexedAt)}
                      </span>
                    )}
                  </div>
                </div>
              );
            })}
          </div>
        )}

        {(ragFolders.length > 0 || (ragSize?.chunkCount ?? 0) > 0) && (
          <div className="flex flex-wrap items-center justify-between gap-2">
            <p className="text-[12px] tabular-nums" style={{ color: "var(--text-secondary)" }}>
              Index:{" "}
              {ragSize ? (
                <>
                  <strong>{ragSize.fileCount}</strong> files · <strong>{ragSize.chunkCount}</strong>{" "}
                  passages · <strong>{formatFileSize(ragSize.bytes)}</strong>
                </>
              ) : (
                "…"
              )}
            </p>
            <button
              type="button"
              disabled={clearingIndex || !ragSize || ragSize.chunkCount === 0}
              onClick={() => void handleClearIndex()}
              className="cloak-btn-secondary inline-flex items-center gap-1"
            >
              <Trash2 aria-hidden="true" className="h-3.5 w-3.5" />
              {clearingIndex ? "Clearing…" : "Clear Index"}
            </button>
          </div>
        )}

        {/* Instant Local Search Preview */}
        <div
          className="space-y-3 pt-3"
          style={{ borderTop: "1px solid var(--border-hairline)" }}
        >
          <form onSubmit={(e) => void handleSearchRag(e)} className="space-y-1.5">
            <label htmlFor="rag-search-input" className="text-[12.5px] font-semibold block">
              Search notes
            </label>
            <div className="flex gap-2">
              <input
                id="rag-search-input"
                type="search"
                value={searchQuery}
                onChange={(e) => setSearchQuery(e.target.value)}
                disabled={ragFolders.length === 0}
                placeholder={
                  ragFolders.length === 0
                    ? "Add a folder to search it…"
                    : "Search words, #tags or [[links]]…"
                }
                className="cloak-input flex-1"
              />
              <button
                type="submit"
                disabled={searching || ragFolders.length === 0 || !searchQuery.trim()}
                className="cloak-btn-secondary inline-flex items-center gap-1.5"
              >
                <Search aria-hidden="true" className="h-3.5 w-3.5" />
                {searching ? "Searching…" : "Search"}
              </button>
            </div>
          </form>

          {searchHits !== null && (
            <div className="space-y-2">
              {searchHits.length === 0 ? (
                <p className="text-[12px]" style={{ color: "var(--text-muted)" }}>
                  No matches for &ldquo;{searchQuery}&rdquo;.
                </p>
              ) : (
                searchHits.map((hit, idx) => (
                  <article
                    key={`${hit.folderId}-${hit.relativePath}-${hit.citation}-${idx}`}
                    className="rounded-[8px] p-3 space-y-1.5"
                    style={{
                      background: "var(--bg-card-subtle)",
                      border: "1px solid var(--border-hairline)",
                    }}
                  >
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <div className="flex flex-wrap items-center gap-2 min-w-0">
                        <code
                          className="font-mono-cloak text-[11.5px] font-semibold truncate"
                          style={{ color: "var(--text-primary)" }}
                        >
                          {hit.relativePath}#{hit.citation}
                        </code>
                        {hit.title && (
                          <span className="text-[11.5px]" style={{ color: "var(--text-secondary)" }}>
                            · {hit.title}
                          </span>
                        )}
                      </div>
                      <span
                        className="tabular-nums text-[11px]"
                        style={{ color: "var(--text-muted)" }}
                      >
                        Score {hit.score.toFixed(2)}
                      </span>
                    </div>

                    <p className="text-[12.5px] leading-relaxed" style={{ color: "var(--text-secondary)" }}>
                      {hit.snippet}
                    </p>

                    {(hit.tags.length > 0 || hit.wikilinks.length > 0) && (
                      <div className="flex flex-wrap gap-1.5 pt-0.5">
                        {hit.tags.map((tag) => (
                          <span
                            key={`tag-${tag}`}
                            className="rounded-full px-2 py-0.5 text-[11px] font-medium"
                            style={{
                              background: "var(--status-green-bg)",
                              color: "var(--status-green)",
                            }}
                          >
                            #{tag}
                          </span>
                        ))}
                        {hit.wikilinks.map((link) => (
                          <span
                            key={`wl-${link}`}
                            className="rounded-full px-2 py-0.5 text-[11px]"
                            style={{
                              background: "var(--bg-hover)",
                              color: "var(--text-secondary)",
                            }}
                          >
                            [[{link}]]
                          </span>
                        ))}
                      </div>
                    )}
                  </article>
                ))
              )}
            </div>
          )}
        </div>
      </section>

      {/* Manual Folder Path Modal (Fallback + Power-User Entry) */}
      <Modal
        open={showManualFolderModal}
        title="Add Folder"
        subtitle="Indexed on this PC. Skips .env files, private keys and .git."
        onClose={() => setShowManualFolderModal(false)}
      >
        <form
          onSubmit={(e) => {
            e.preventDefault();
            void addFolderByPath(manualFolderPath);
          }}
          className="space-y-4"
        >
          <div className="space-y-1.5">
            <label htmlFor="manual-rag-path" className="text-[13px] font-medium block">
              Folder path
            </label>
            <input
              id="manual-rag-path"
              type="text"
              data-autofocus
              value={manualFolderPath}
              onChange={(e) => setManualFolderPath(e.target.value)}
              placeholder="C:\Users\you\Documents\ObsidianVault"
              className="cloak-input font-mono-cloak w-full"
            />
          </div>
          {ragError && (
            <p role="alert" className="text-[12px]" style={{ color: "var(--status-red)" }}>
              {ragError}
            </p>
          )}
          <div className="flex justify-end gap-2">
            <button
              type="button"
              onClick={() => setShowManualFolderModal(false)}
              className="cloak-btn-secondary"
            >
              Cancel
            </button>
            <button type="submit" disabled={addingFolder} className="cloak-btn-primary">
              {addingFolder ? "Indexing…" : "Index Folder"}
            </button>
          </div>
        </form>
      </Modal>

      <Modal
        open={cancelling !== null}
        title="Cancel download?"
        onClose={() => setCancelling(null)}
        maxWidth="max-w-sm"
      >
        <p className="text-[13px]" style={{ color: "var(--text-secondary)" }}>
          What has downloaded so far is deleted from this PC.
        </p>
        <div className="mt-4 flex justify-end gap-2">
          <button type="button" className="cloak-btn-secondary" onClick={() => setCancelling(null)}>
            Keep Downloading
          </button>
          <button type="button" className="cloak-btn-danger" onClick={() => void handleCancelDownload()}>
            Cancel Download
          </button>
        </div>
      </Modal>
    </div>
  );
}
