import { useEffect, useState } from "react";
import {
  BookOpen,
  CheckCircle2,
  Cpu,
  FolderPlus,
  HardDrive,
  Hash,
  Link2,
  RefreshCw,
  Search,
  Server,
  Trash2,
} from "lucide-react";
import {
  formatRelativeTime,
  type AppStateSnapshot,
  type DiscoveredLocalServerDto,
  type RagFolderDto,
  type RagHitDto,
} from "../types/cloak";
import { cloakIpc, pickFolderDialog } from "../lib/ipc";
import { Disclosure, Modal, StatusPill } from "../components/Controls";

interface LocalModelsViewProps {
  state: AppStateSnapshot;
  localServers: DiscoveredLocalServerDto[];
  ragFolders: RagFolderDto[];
  onRefreshServers: () => Promise<DiscoveredLocalServerDto[]>;
  onRefreshRag: () => Promise<RagFolderDto[]>;
  onStateUpdated: (next: AppStateSnapshot) => void;
  onAnnounce: (msg: string) => void;
}

interface CatalogModel {
  id: string;
  role: "Everyday" | "Fast & small" | "Coding & tools" | "More models";
  name: string;
  quant: string;
  backend: string;
  downloadGb: string;
  workingVramGb: string;
  testedContext: string;
  capabilities: string[];
  recommended?: boolean;
  installed?: boolean;
}

const WINDOWS_GGUF_CATALOG: CatalogModel[] = [
  {
    id: "inkling-2-mini-2.6",
    role: "Everyday",
    name: "Inkling 2 Mini (2.6 bpw GGUF)",
    quant: "Ora 2.6 bpw · 26B MoE · 97.9% retention",
    backend: "CUDA / Vulkan / AVX2 CPU · llama.cpp b12858 + libmtmd",
    downloadGb: "8.4 GB",
    workingVramGb: "10.2 GB",
    testedContext: "32k",
    capabilities: ["Photos", "Coding tools"],
    recommended: true,
    installed: true,
  },
  {
    id: "qwen35-4b-gguf",
    role: "Fast & small",
    name: "Qwen 3.5 4B (Fast + Vision GGUF)",
    quant: "Q4_K_M · Apache-2.0 · 8–16 GB PCs",
    backend: "CUDA / Vulkan / CPU · libmtmd vision",
    downloadGb: "3.1 GB",
    workingVramGb: "4.6 GB",
    testedContext: "32k",
    capabilities: ["Photos", "Coding tools"],
    installed: true,
  },
  {
    id: "qwen38-27b-gguf",
    role: "Coding & tools",
    name: "Qwen 3.8 27B (Coding + Vision GGUF)",
    quant: "Q4_K_M · 24 GB+ VRAM / 32 GB+ RAM",
    backend: "CUDA FlashAttn / Vulkan · native tool calling",
    downloadGb: "16.1 GB",
    workingVramGb: "19.8 GB",
    testedContext: "64k",
    capabilities: ["Photos", "Coding tools", "Thinking depth"],
  },
  {
    id: "inkling-2-mini-2.4",
    role: "More models",
    name: "Inkling 2 Mini (2.4 bpw GGUF)",
    quant: "Ora 2.4 bpw · compact 12 GB VRAM fit",
    backend: "CUDA / Vulkan · llama.cpp b12858",
    downloadGb: "7.8 GB",
    workingVramGb: "9.4 GB",
    testedContext: "32k",
    capabilities: ["Photos", "Coding tools"],
  },
  {
    id: "inkling-mini-cyber-iq4",
    role: "More models",
    name: "Inkling 2 Mini Cyber (Security + Vision · IQ4_NL)",
    quant: "IQ4_NL · Apache-2.0 · 24 GB VRAM · 92.8% CyberMetric-500 · 66.0% CTIBench CVE→CWE",
    backend: "CUDA / Vulkan / CPU · llama.cpp b12858 + mmproj-F16",
    downloadGb: "18.3 GB",
    workingVramGb: "20.2 GB",
    testedContext: "32k",
    capabilities: ["Photos", "Thinking depth", "Cybersecurity & CTI"],
  },
  {
    id: "inkling-mini-cyber-q6k",
    role: "More models",
    name: "Inkling 2 Mini Cyber (High Precision · Q6_K)",
    quant: "Q6_K · Apache-2.0 · 32 GB VRAM · zero-hook 20-tensor security splice",
    backend: "CUDA / Vulkan / CPU · llama.cpp b12858 + mmproj-F16",
    downloadGb: "25.3 GB",
    workingVramGb: "27.5 GB",
    testedContext: "32k",
    capabilities: ["Photos", "Thinking depth", "Cybersecurity & CTI"],
  },
];

const STANDARD_LOOPBACK_PORTS = [
  { name: "Ollama", endpoint: "127.0.0.1:11434" },
  { name: "LM Studio", endpoint: "127.0.0.1:1234" },
  { name: "llama-server", endpoint: "127.0.0.1:8080" },
  { name: "Splash", endpoint: "127.0.0.1:8000" },
  { name: "Jan", endpoint: "127.0.0.1:1337" },
];

function extractHostPort(baseUrl: string): string {
  try {
    const parsed = new URL(baseUrl);
    return parsed.host;
  } catch {
    return baseUrl;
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

  // RAG folder state
  const [addingFolder, setAddingFolder] = useState(false);
  const [showManualFolderModal, setShowManualFolderModal] = useState(false);
  const [manualFolderPath, setManualFolderPath] = useState("");
  const [ragError, setRagError] = useState<string | null>(null);
  const [reindexingId, setReindexingId] = useState<string | null>(null);

  // Instant Local Search Preview state
  const [searchQuery, setSearchQuery] = useState("");
  const [searching, setSearching] = useState(false);
  const [searchHits, setSearchHits] = useState<RagHitDto[] | null>(null);

  useEffect(() => {
    void (async () => {
      try {
        await Promise.all([onRefreshServers(), onRefreshRag()]);
        setLastScannedAt(new Date().toLocaleTimeString());
      } catch (err) {
        setServerError(String(err));
      }
    })();
  }, [onRefreshServers, onRefreshRag]);

  const primaryModels = WINDOWS_GGUF_CATALOG.filter((m) => m.role !== "More models");
  const extraModels = WINDOWS_GGUF_CATALOG.filter((m) => m.role === "More models");
  const activeExternalServer = localServers.find((s) => s.active) ?? null;

  const handleRescan = async () => {
    setScanning(true);
    setServerError(null);
    try {
      const found = await onRefreshServers();
      setLastScannedAt(new Date().toLocaleTimeString());
      onAnnounce(
        found.length > 0
          ? `Discovered ${found.length} loopback AI server(s)`
          : "No local AI servers detected on 127.0.0.1"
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

  const handleUseBuiltInModel = async (modelName: string) => {
    setSelectingKey(`builtin::${modelName}`);
    setServerError(null);
    try {
      const next = await cloakIpc.setLocalServer(null, modelName);
      onStateUpdated(next);
      await onRefreshServers();
      onAnnounce(`Selected built-in GGUF model ${modelName}`);
    } catch (err) {
      setServerError(String(err));
    } finally {
      setSelectingKey(null);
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
        `Indexed ${added.name} (${added.fileCount} files, ${added.chunkCount} chunks)`
      );
    } catch (err) {
      setRagError(String(err));
    } finally {
      setAddingFolder(false);
    }
  };

  const handleAddFolderClick = async () => {
    setRagError(null);
    const picked = await pickFolderDialog();
    if (picked) {
      await addFolderByPath(picked);
    } else {
      setShowManualFolderModal(true);
    }
  };

  const handleReindexFolder = async (folder: RagFolderDto) => {
    setReindexingId(folder.id);
    setRagError(null);
    try {
      const updated = await cloakIpc.reindexRagFolder(folder.id);
      await onRefreshRag();
      onAnnounce(`Reindexed ${updated.name} (${updated.chunkCount} chunks)`);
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

  return (
    <div className="mx-auto max-w-[860px] space-y-5 pb-8">
      <header className="space-y-1">
        <h1 className="text-[22px] font-semibold tracking-tight">Local Models</h1>
        <p className="text-[13px]" style={{ color: "var(--text-secondary)" }}>
          Loopback AI server discovery, offline Obsidian/folder RAG, and hardware-tiered GGUF models (<code className="font-mono-cloak">llama.cpp b12858</code> + <code className="font-mono-cloak">libmtmd</code>).
        </p>
      </header>

      {/* ================================================================
          1. Live Loopback Local Server Auto-Discovery
         ================================================================ */}
      <section aria-labelledby="loopback-heading" className="cloak-card p-5 space-y-4">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div>
            <p
              className="text-[11px] font-semibold uppercase tracking-[0.06em]"
              style={{ color: "var(--text-muted)" }}
            >
              127.0.0.1 Only · Zero Duplicate Downloads
            </p>
            <h2 id="loopback-heading" className="mt-0.5 text-[15px] font-semibold tracking-tight">
              Local Server Auto-Discovery
            </h2>
          </div>

          <div className="flex items-center gap-2">
            {activeExternalServer && (
              <button
                type="button"
                onClick={() =>
                  void handleUseBuiltInModel("Inkling 2 Mini (2.6 bpw GGUF)")
                }
                className="cloak-btn-secondary"
              >
                Switch to built-in GGUF
              </button>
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
              {scanning ? "Scanning…" : "Rescan 127.0.0.1"}
            </button>
          </div>
        </div>

        <p className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
          Probes loopback ports only (zero LAN or internet traffic).{" "}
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
              No local OpenAI-compatible AI server detected on 127.0.0.1 yet.
            </p>
            <p className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
              Start any local server below and click <strong>Rescan 127.0.0.1</strong> to route Chat and Connected Apps through your existing weights at $0:
            </p>
            <div className="flex flex-wrap gap-2 pt-0.5">
              {STANDARD_LOOPBACK_PORTS.map((port) => (
                <span
                  key={port.name}
                  className="inline-flex items-center gap-1.5 rounded-[6px] px-2.5 py-1 text-[11.5px]"
                  style={{
                    background: "var(--bg-card)",
                    border: "1px solid var(--border-hairline)",
                  }}
                >
                  <span className="font-medium">{port.name}</span>
                  <code className="font-mono-cloak tabular-nums" style={{ color: "var(--text-muted)" }}>
                    {port.endpoint}
                  </code>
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
                      Server responded on {hostPort} with no models loaded yet.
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
          2. Local Folders & Obsidian Notes (SQLite FTS5 RAG)
         ================================================================ */}
      <section aria-labelledby="rag-heading" className="cloak-card p-5 space-y-4">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div>
            <p
              className="text-[11px] font-semibold uppercase tracking-[0.06em]"
              style={{ color: "var(--text-muted)" }}
            >
              100% Offline SQLite FTS5 · ReadDirectoryChangesW Live Watch
            </p>
            <h2 id="rag-heading" className="mt-0.5 text-[15px] font-semibold tracking-tight">
              Local Folders &amp; Obsidian Notes (RAG)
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
          Indexes Markdown, Obsidian frontmatter <code className="font-mono-cloak">#tags</code>, <code className="font-mono-cloak">[[wikilinks]]</code>, and plain text locally while skipping <code className="font-mono-cloak">.env</code>, keys, <code className="font-mono-cloak">.git</code>, and <code className="font-mono-cloak">.obsidian</code>. Your local files never leave this PC.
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
            No local folders or Obsidian vaults attached yet. Click <strong>Add folder…</strong> to index notes for grounded Local Chat answers with exact line citations.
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
                      <strong>{folder.chunkCount}</strong> chunks
                    </span>
                    <span className="inline-flex items-center gap-1">
                      <Hash aria-hidden="true" className="h-3 w-3" />
                      <strong>{folder.tagCount}</strong> tags
                    </span>
                    <span className="inline-flex items-center gap-1">
                      <Link2 aria-hidden="true" className="h-3 w-3" />
                      <strong>{folder.wikilinkCount}</strong> wikilinks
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

        {/* Instant Local Search Preview */}
        <div
          className="space-y-3 pt-3"
          style={{ borderTop: "1px solid var(--border-hairline)" }}
        >
          <form onSubmit={(e) => void handleSearchRag(e)} className="space-y-1.5">
            <label htmlFor="rag-search-input" className="text-[12.5px] font-semibold block">
              Instant local search preview (BM25 · 0 bytes leave this PC)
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
                    ? "Attach a folder above to test local search…"
                    : "Search notes, #tags, or [[wikilinks]]…"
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
                  No local chunks matched &ldquo;{searchQuery}&rdquo;.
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
                        BM25 {hit.score.toFixed(2)}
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

      {/* ================================================================
          3. Built-in GGUF Catalog (Choose by Task)
         ================================================================ */}
      <section aria-labelledby="gguf-catalog-heading" className="cloak-card p-5 space-y-4">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div>
            <p
              className="text-[11px] font-semibold uppercase tracking-[0.06em]"
              style={{ color: "var(--text-muted)" }}
            >
              Built-in GGUF Runtime · CUDA / Vulkan / AVX2 CPU
            </p>
            <h2 id="gguf-catalog-heading" className="mt-0.5 text-[15px] font-semibold tracking-tight">
              Choose by Task
            </h2>
          </div>
          <div className="flex items-center gap-2">
            <Cpu aria-hidden="true" className="h-3.5 w-3.5" style={{ color: "var(--text-muted)" }} />
            <span className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
              Active: <strong>{state.defaultModel}</strong>
            </span>
          </div>
        </div>

        <div className="space-y-2.5">
          {primaryModels.map((model) => {
            const isSelected = !activeExternalServer && state.defaultModel === model.name;
            return (
              <div
                key={model.id}
                className="rounded-[8px] p-3.5 space-y-2"
                style={{
                  background: isSelected ? "var(--bg-card-subtle)" : "var(--bg-card)",
                  border: isSelected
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
                        {model.role}
                      </span>
                      <span className="text-[13.5px] font-semibold">{model.name}</span>
                      {model.recommended && <StatusPill tone="green">Recommended</StatusPill>}
                      {isSelected && <StatusPill tone="neutral">Active</StatusPill>}
                    </div>
                    <p className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
                      {model.quant} · {model.backend}
                    </p>
                  </div>

                  <button
                    type="button"
                    disabled={isSelected}
                    onClick={() => void handleUseBuiltInModel(model.name)}
                    className={isSelected ? "cloak-btn-secondary" : "cloak-btn-primary"}
                  >
                    {isSelected ? "Selected" : model.installed ? "Use model" : "Stage GGUF"}
                  </button>
                </div>

                <div className="flex flex-wrap items-center justify-between gap-2 pt-1 text-[11.5px]">
                  <div
                    className="flex flex-wrap items-center gap-4 tabular-nums"
                    style={{ color: "var(--text-secondary)" }}
                  >
                    <span className="inline-flex items-center gap-1">
                      <HardDrive aria-hidden="true" className="h-3.5 w-3.5" />
                      Download: <strong>{model.downloadGb}</strong>
                    </span>
                    <span>
                      Working RAM/VRAM: <strong>{model.workingVramGb}</strong>
                    </span>
                    <span>
                      Tested context: <strong>{model.testedContext}</strong>
                    </span>
                  </div>

                  <div className="flex flex-wrap gap-1.5">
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
          })}
        </div>

        <Disclosure
          title="More models & specialist variants"
          subtitle={`${extraModels.length} additional GGUF ${extraModels.length === 1 ? "package" : "packages"}`}
          open={showMoreModels}
          onToggle={() => setShowMoreModels((v) => !v)}
        >
          {extraModels.map((model) => {
            const isSelected = !activeExternalServer && state.defaultModel === model.name;
            return (
              <div
                key={model.id}
                className="flex flex-wrap items-center justify-between gap-3 rounded-[7px] p-3"
                style={{
                  background: isSelected ? "var(--bg-card-subtle)" : "var(--bg-card)",
                  border: isSelected
                    ? "1px solid var(--border-strong)"
                    : "1px solid var(--border-hairline)",
                }}
              >
                <div className="min-w-0 flex-1 space-y-1">
                  <div className="flex flex-wrap items-center gap-2">
                    <p className="text-[13px] font-semibold">{model.name}</p>
                    {isSelected && <StatusPill tone="neutral">Active</StatusPill>}
                  </div>
                  <p className="tabular-nums text-[12px]" style={{ color: "var(--text-secondary)" }}>
                    {model.quant} · Download {model.downloadGb} · Working {model.workingVramGb}
                  </p>
                </div>
                <button
                  type="button"
                  disabled={isSelected}
                  onClick={() => void handleUseBuiltInModel(model.name)}
                  className={isSelected ? "cloak-btn-secondary" : "cloak-btn-primary"}
                >
                  {isSelected ? "Selected" : "Use model"}
                </button>
              </div>
            );
          })}
        </Disclosure>
      </section>

      {/* Manual Folder Path Modal (Fallback + Power-User Entry) */}
      <Modal
        open={showManualFolderModal}
        title="Add local folder or Obsidian vault"
        subtitle="Indexed 100% locally in SQLite FTS5 — .env, private keys, and .git are excluded."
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
              Folder path on this PC
            </label>
            <input
              id="manual-rag-path"
              type="text"
              autoFocus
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
    </div>
  );
}
