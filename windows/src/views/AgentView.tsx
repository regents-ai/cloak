import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  CheckCircle2, ChevronDown, ChevronUp, CircleStop, Cpu, FileText, FolderOpen,
  LoaderCircle, Play, TriangleAlert,
} from "lucide-react";
import type {
  AgentApplyOutcomeDto, AgentCapabilitiesDto, AgentPickedFolderDto,
  AgentSessionSnapshotDto, AgentStagedProposalDto, AppStateSnapshot,
  GgufCatalogSnapshotDto, ManagedLlamaStatusDto,
} from "../types/cloak";
import { cloakIpc } from "../lib/ipc";
import { errText, formatBytesProgress, formatGbValue } from "../lib/format";
import { useSeqGuard } from "../lib/hooks";
import { startManagedLlamaChecked, useModelDownloads } from "../lib/localModels";
import { deviceNoun } from "../lib/platform";
import {
  agentPrimaryActionLabel, agentSavedConfirmation, agentStageLabel,
  agentStaleConflictMessage, installedBuiltInAgentModels, isAgentActivePhase,
  isNewerAgentSnapshot, isStaleProposalError, recommendedBuiltInDownload,
  selectBuiltInAgentModel,
} from "../lib/agentUi";
import { AlertBanner, ModelProgressStrip, SubtlePanel } from "../components/primitives";

interface AgentViewProps {
  state: AppStateSnapshot;
  catalog: GgufCatalogSnapshotDto | null;
  managed: ManagedLlamaStatusDto | null;
  isVisible: boolean;
  onRefreshState: () => Promise<void>;
  onManagedUpdated: (next: ManagedLlamaStatusDto | null) => void;
  onOpenLocalModels: () => void;
  onAnnounce: (msg: string) => void;
}

export function AgentView({
  state,
  catalog,
  managed,
  isVisible,
  onRefreshState,
  onManagedUpdated,
  onOpenLocalModels,
  onAnnounce,
}: AgentViewProps) {
  const [capabilities, setCapabilities] = useState<AgentCapabilitiesDto | null>(null);
  const [snapshot, setSnapshot] = useState<AgentSessionSnapshotDto | null>(null);
  const [pickedModelId, setPickedModelId] = useState<string | null>(null);
  const [pendingFolder, setPendingFolder] = useState<AgentPickedFolderDto | null>(null);
  const [draftPrompt, setDraftPrompt] = useState("");
  const [showExactEdit, setShowExactEdit] = useState(false);
  const [expandedSource, setExpandedSource] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [startingModel, setStartingModel] = useState(false);
  const [localError, setLocalError] = useState<string | null>(null);
  const [savedNotice, setSavedNotice] = useState<{ fileName: string; isSample: boolean } | null>(null);
  const opSeq = useSeqGuard();
  const mountedRef = useRef(true);
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);
  const { downloads: dlProgress } = useModelDownloads(catalog, () => {
    void onRefreshState();
  });

  const models = catalog?.models ?? [];
  const installedBuiltIns = useMemo(() => installedBuiltInAgentModels(models), [models]);
  const selectedBuiltIn = useMemo(
    () => selectBuiltInAgentModel(models, pickedModelId ?? state.defaultModel),
    [models, pickedModelId, state.defaultModel],
  );
  const recommendedDownload = useMemo(() => recommendedBuiltInDownload(models), [models]);
  const hasExternalServer = state.localServerUrl !== null;
  const activePhase = isAgentActivePhase(snapshot?.phase);
  const canStartProject = selectedBuiltIn !== null && !hasExternalServer && !busy;
  const noun = deviceNoun(state.platform);

  const applySnapshot = useCallback((next: AgentSessionSnapshotDto) => {
    let accepted = false;
    setSnapshot((prev) => {
      if (!isNewerAgentSnapshot(prev, next)) return prev;
      accepted = true;
      return next;
    });
    if (accepted && next.phase === "applied" && next.lastApply?.status === "applied") {
      const parts = next.lastApply.relativePath.split(/[\\/]/);
      const fileName = parts[parts.length - 1] || next.lastApply.relativePath;
      setSavedNotice({ fileName, isSample: next.isSampleProject });
    }
  }, []);

  const refreshInitial = useCallback(async () => {
    const seq = opSeq.next();
    try {
      const [caps, snap] = await Promise.all([
        cloakIpc.projectAgentAction("capabilities") as Promise<AgentCapabilitiesDto>,
        cloakIpc.projectAgentAction("observe") as Promise<AgentSessionSnapshotDto>,
      ]);
      if (!opSeq.isCurrent(seq) || !mountedRef.current) return;
      setCapabilities(caps);
      applySnapshot(snap);
    } catch (err) {
      if (opSeq.isCurrent(seq) && mountedRef.current) setLocalError(errText(err));
    }
  }, [applySnapshot, opSeq]);

  useEffect(() => {
    if (isVisible) void refreshInitial();
  }, [isVisible, refreshInitial]);

  useEffect(() => {
    if (!isVisible || (!activePhase && !busy)) return;
    let cancelled = false;
    const id = window.setInterval(() => {
      void (cloakIpc.projectAgentAction("observe") as Promise<AgentSessionSnapshotDto>)
        .then((next) => {
          if (!cancelled && mountedRef.current) applySnapshot(next);
        })
        .catch(() => {});
    }, 350);
    return () => {
      cancelled = true;
      window.clearInterval(id);
    };
  }, [isVisible, activePhase, busy, applySnapshot]);

  const handleChooseSample = async () => {
    if (!selectedBuiltIn || hasExternalServer) return;
    const seq = opSeq.next();
    setBusy(true);
    setLocalError(null);
    try {
      const snap = (await cloakIpc.projectAgentAction("choose_sample", {
        pinnedModel: selectedBuiltIn.name,
        modelLabel: selectedBuiltIn.name,
      })) as AgentSessionSnapshotDto;
      if (!opSeq.isCurrent(seq) || !mountedRef.current) return;
      setPendingFolder(null);
      setShowExactEdit(false);
      setExpandedSource(null);
      setSavedNotice(null);
      applySnapshot(snap);
      if (snap.suggestedPrompt) setDraftPrompt(snap.suggestedPrompt);
    } catch (err) {
      if (opSeq.isCurrent(seq) && mountedRef.current) setLocalError(errText(err));
    } finally {
      if (opSeq.isCurrent(seq) && mountedRef.current) setBusy(false);
    }
  };

  const handlePickFolder = async () => {
    const seq = opSeq.next();
    setLocalError(null);
    try {
      const picked = (await cloakIpc.projectAgentAction(
        "pick_folder",
      )) as AgentPickedFolderDto | null;
      if (!opSeq.isCurrent(seq) || !mountedRef.current) return;
      if (picked && picked.path) setPendingFolder(picked);
    } catch (err) {
      if (opSeq.isCurrent(seq) && mountedRef.current) setLocalError(errText(err));
    }
  };

  const handleConfirmFolder = async () => {
    if (!pendingFolder || !selectedBuiltIn || hasExternalServer) return;
    const seq = opSeq.next();
    setBusy(true);
    setLocalError(null);
    try {
      const snap = (await cloakIpc.projectAgentAction("choose_project", {
        dir: pendingFolder.path,
        pinnedModel: selectedBuiltIn.name,
        modelLabel: selectedBuiltIn.name,
      })) as AgentSessionSnapshotDto;
      if (!opSeq.isCurrent(seq) || !mountedRef.current) return;
      setPendingFolder(null);
      setShowExactEdit(false);
      setExpandedSource(null);
      setSavedNotice(null);
      applySnapshot(snap);
    } catch (err) {
      if (opSeq.isCurrent(seq) && mountedRef.current) setLocalError(errText(err));
    } finally {
      if (opSeq.isCurrent(seq) && mountedRef.current) setBusy(false);
    }
  };

  const ensurePinnedModelRunning = async (seq: number): Promise<boolean> => {
    const pinnedName = snapshot?.pinnedModel ?? selectedBuiltIn?.name;
    const target =
      installedBuiltIns.find((m) => m.name === pinnedName || m.id === pinnedName) ??
      selectedBuiltIn;
    if (!target) {
      if (opSeq.isCurrent(seq) && mountedRef.current) {
        setLocalError("Install a built-in local model in Local Models first.");
      }
      return false;
    }
    if (managed?.running && (managed.modelId === target.id || managed.modelName === target.name)) {
      return true;
    }
    setStartingModel(true);
    const { status, error } = await startManagedLlamaChecked(target.id);
    if (!opSeq.isCurrent(seq) || !mountedRef.current) return false;
    setStartingModel(false);
    onManagedUpdated(status);
    if (error || !status?.running) {
      setLocalError(
        error
          ? errText(error)
          : `Could not start ${target.name} on this ${noun}.`,
      );
      return false;
    }
    return true;
  };

  const handleStartTurn = async (overridePrompt?: string) => {
    const prompt = (overridePrompt ?? draftPrompt).trim();
    if (!prompt || busy) return;
    if (hasExternalServer) {
      setLocalError("Cloak Agent uses a built-in local model. Switch off the external server first.");
      return;
    }
    const seq = opSeq.next();
    setBusy(true);
    setLocalError(null);
    setShowExactEdit(false);
    setExpandedSource(null);
    try {
      const ready = await ensurePinnedModelRunning(seq);
      if (!opSeq.isCurrent(seq) || !mountedRef.current || !ready) return;
      const snap = (await cloakIpc.projectAgentAction("start_turn", {
        prompt,
      })) as AgentSessionSnapshotDto;
      if (!opSeq.isCurrent(seq) || !mountedRef.current) return;
      if (overridePrompt === undefined) setDraftPrompt("");
      applySnapshot(snap);
    } catch (err) {
      if (opSeq.isCurrent(seq) && mountedRef.current) {
        setLocalError(errText(err));
        const observed = (await cloakIpc
          .projectAgentAction("observe")
          .catch(() => null)) as AgentSessionSnapshotDto | null;
        if (observed && opSeq.isCurrent(seq) && mountedRef.current) applySnapshot(observed);
      }
    } finally {
      if (opSeq.isCurrent(seq) && mountedRef.current) {
        setStartingModel(false);
        setBusy(false);
      }
    }
  };

  const handleStop = async () => {
    const seq = opSeq.next();
    try {
      const snap = (await cloakIpc.projectAgentAction("stop")) as AgentSessionSnapshotDto;
      if (opSeq.isCurrent(seq) && mountedRef.current) {
        applySnapshot(snap);
        onAnnounce("Stopping Cloak Agent");
      }
    } catch (err) {
      if (opSeq.isCurrent(seq) && mountedRef.current) setLocalError(errText(err));
    }
  };

  const handleApply = async (proposal: AgentStagedProposalDto) => {
    const seq = opSeq.next();
    setBusy(true);
    setLocalError(null);
    try {
      const outcome = (await cloakIpc.projectAgentAction("apply", {
        operationId: proposal.operationId,
      })) as AgentApplyOutcomeDto;
      const snap = (await cloakIpc.projectAgentAction("observe")) as AgentSessionSnapshotDto;
      if (!opSeq.isCurrent(seq) || !mountedRef.current) return;
      if (outcome.status === "applied") {
        setSavedNotice({ fileName: proposal.fileName, isSample: snap.isSampleProject });
        setShowExactEdit(false);
        setExpandedSource(null);
        onAnnounce(agentSavedConfirmation(proposal.fileName, snap.isSampleProject));
      } else if (outcome.reason) {
        setLocalError(outcome.reason);
      }
      applySnapshot(snap);
    } catch (err) {
      if (opSeq.isCurrent(seq) && mountedRef.current) {
        setLocalError(errText(err));
        const observed = (await cloakIpc
          .projectAgentAction("observe")
          .catch(() => null)) as AgentSessionSnapshotDto | null;
        if (observed && opSeq.isCurrent(seq) && mountedRef.current) applySnapshot(observed);
      }
    } finally {
      if (opSeq.isCurrent(seq) && mountedRef.current) setBusy(false);
    }
  };

  const handleDiscard = async (proposal: AgentStagedProposalDto): Promise<boolean> => {
    const seq = opSeq.next();
    setBusy(true);
    setLocalError(null);
    let discarded = false;
    try {
      const snap = (await cloakIpc.projectAgentAction("discard", {
        operationId: proposal.operationId,
      })) as AgentSessionSnapshotDto;
      if (!opSeq.isCurrent(seq) || !mountedRef.current) return false;
      setShowExactEdit(false);
      setExpandedSource(null);
      applySnapshot(snap);
      discarded = true;
    } catch (err) {
      if (opSeq.isCurrent(seq) && mountedRef.current) setLocalError(errText(err));
    } finally {
      if (opSeq.isCurrent(seq) && mountedRef.current) setBusy(false);
    }
    return discarded;
  };

  const handleRecheck = async (proposal: AgentStagedProposalDto) => {
    const discarded = await handleDiscard(proposal);
    if (!discarded || !mountedRef.current) return;
    await handleStartTurn(
      `Read ${proposal.relativePath} again and propose an updated edit if still needed.`,
    );
  };

  const handleUseBuiltInEngine = async () => {
    const seq = opSeq.next();
    setLocalError(null);
    try {
      await cloakIpc.setLocalServer(null);
      if (!opSeq.isCurrent(seq) || !mountedRef.current) return;
      await onRefreshState();
    } catch (err) {
      if (opSeq.isCurrent(seq) && mountedRef.current) setLocalError(errText(err));
    }
  };

  const handleDownloadRecommended = async (modelId: string) => {
    const seq = opSeq.next();
    setLocalError(null);
    try {
      await cloakIpc.downloadGgufModel(modelId);
    } catch (err) {
      if (opSeq.isCurrent(seq) && mountedRef.current) setLocalError(errText(err));
    }
  };

  const handleClear = async () => {
    const seq = opSeq.next();
    setBusy(true);
    setLocalError(null);
    try {
      const snap = (await cloakIpc.projectAgentAction("clear")) as AgentSessionSnapshotDto;
      if (!opSeq.isCurrent(seq) || !mountedRef.current) return;
      setPendingFolder(null);
      setDraftPrompt("");
      setShowExactEdit(false);
      setExpandedSource(null);
      setSavedNotice(null);
      applySnapshot(snap);
    } catch (err) {
      if (opSeq.isCurrent(seq) && mountedRef.current) setLocalError(errText(err));
    } finally {
      if (opSeq.isCurrent(seq) && mountedRef.current) setBusy(false);
    }
  };

  const renderSourceStrip = (paths: string[]) => {
    if (!snapshot || paths.length === 0) return null;
    const openExcerpt = snapshot.sourceExcerpts.find(
      (ex) => ex.relativePath === expandedSource && paths.includes(ex.relativePath),
    );
    return (
      <div className="space-y-2 pt-1">
        <div className="flex flex-wrap items-center gap-2 text-[11.5px]">
          <span className="text-muted">Sources read:</span>
          {paths.map((rel) => {
            const excerpt = snapshot.sourceExcerpts.find((e) => e.relativePath === rel);
            const fileName = rel.split(/[\\/]/).pop() ?? rel;
            const open = expandedSource === rel;
            return (
              <button
                key={rel}
                type="button"
                disabled={!excerpt}
                aria-expanded={open}
                onClick={() => setExpandedSource(open ? null : rel)}
                className={[
                  "inline-flex items-center gap-1 font-medium text-info hover:underline",
                  "cursor-pointer disabled:cursor-default disabled:text-sec disabled:no-underline",
                ].join(" ")}
              >
                <FileText aria-hidden="true" className="h-3 w-3" />
                <span>Read {fileName}</span>
                {excerpt && (open ? <ChevronUp className="h-3 w-3" /> : <ChevronDown className="h-3 w-3" />)}
              </button>
            );
          })}
        </div>
        {openExcerpt && (
          <SubtlePanel className="space-y-1 py-2 text-[11.5px]">
            <p className="font-mono-cloak text-muted">
              {openExcerpt.relativePath} · {openExcerpt.lineCount} lines
            </p>
            <pre className="select-text overflow-x-auto whitespace-pre-wrap font-mono-cloak text-ink">
              {openExcerpt.content}
            </pre>
          </SubtlePanel>
        )}
      </div>
    );
  };

  const renderModelBar = () => {
    if (hasExternalServer) {
      return (
        <AlertBanner
          tone="warn"
          title="Built-in local model required"
          actions={
            <div className="flex flex-wrap gap-2">
              <button
                type="button"
                onClick={() => void handleUseBuiltInEngine()}
                className="cloak-btn-primary text-[12px]"
              >
                Use built-in engine
              </button>
              <button
                type="button"
                onClick={onOpenLocalModels}
                className="cloak-btn-secondary text-[12px]"
              >
                Local Models
              </button>
            </div>
          }
        >
          <p className="text-sec">
            Cloak Agent runs only with a built-in local model on this {noun}. External servers and cloud providers are off here.
          </p>
        </AlertBanner>
      );
    }

    if (selectedBuiltIn) {
      return (
        <div
          className={[
            "flex flex-wrap items-center justify-between gap-2 rounded-[9px]",
            "border border-hairline bg-subtle px-3 py-2 text-[12px]",
          ].join(" ")}
        >
          <div className="flex min-w-0 items-center gap-2 text-sec">
            <Cpu aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-muted" />
            <span className="truncate font-medium">
              On this device · {selectedBuiltIn.name}
            </span>
          </div>
          <div className="flex items-center gap-2">
            {installedBuiltIns.length > 1 && (
              <>
                <label htmlFor="agent-model-select" className="sr-only">
                  Change model
                </label>
                <select
                  id="agent-model-select"
                  value={selectedBuiltIn.id}
                  onChange={(e) => setPickedModelId(e.target.value)}
                  className="cloak-input max-w-[200px] py-0.5 text-[11.5px]"
                >
                  {installedBuiltIns.map((m) => (
                    <option key={m.id} value={m.id}>
                      {m.name}
                    </option>
                  ))}
                </select>
              </>
            )}
            <button
              type="button"
              onClick={onOpenLocalModels}
              className="text-[11.5px] font-medium text-info hover:underline cursor-pointer"
            >
              Change model
            </button>
          </div>
        </div>
      );
    }

    if (recommendedDownload) {
      const live = dlProgress[recommendedDownload.id];
      const done = live?.downloadedBytes ?? recommendedDownload.downloadedBytes;
      const total = live?.totalBytes || recommendedDownload.totalBytes;
      const hasPartial = Boolean(recommendedDownload.hasPartials) || done > 0;
      return (
        <div className="rounded-[10px] border border-hairline bg-subtle p-4 space-y-2.5">
          <div className="space-y-1">
            <h2 className="text-[13.5px] font-semibold text-ink">
              Install a local model to start
            </h2>
            <p className="text-[12px] text-sec">
              Recommended for this {noun}: <strong>{recommendedDownload.name}</strong> (
              {formatGbValue(recommendedDownload.downloadGb)} from Hugging Face). Nothing downloads until you confirm.
            </p>
            {!live && hasPartial && (
              <p className="text-[11.5px] tabular-nums text-muted">
                {formatBytesProgress(done, total)} · Paused
              </p>
            )}
          </div>
          {live ? (
            <ModelProgressStrip
              phase={live.phase}
              downloadedBytes={done}
              totalBytes={total}
              onPause={() => void cloakIpc.pauseGgufDownload(recommendedDownload.id)}
              onCancel={() => void cloakIpc.cancelGgufDownload(recommendedDownload.id)}
            />
          ) : (
            <div className="flex flex-wrap items-center gap-2">
              <button
                type="button"
                onClick={() => void handleDownloadRecommended(recommendedDownload.id)}
                className="cloak-btn-primary text-[12px]"
              >
                {hasPartial ? "Continue download" : `Download ${recommendedDownload.name}`}
              </button>
              <button
                type="button"
                onClick={onOpenLocalModels}
                className="cloak-btn-secondary text-[12px]"
              >
                Open Local Models
              </button>
            </div>
          )}
        </div>
      );
    }

    return (
      <AlertBanner
        tone="warn"
        title="No local model installed"
        actions={
          <button type="button" onClick={onOpenLocalModels} className="cloak-btn-primary text-[12px]">
            Open Local Models
          </button>
        }
      >
        <p className="text-sec">
          Install a built-in local model in Local Models to run Cloak Agent offline on this {noun}.
        </p>
      </AlertBanner>
    );
  };

  const renderEmpty = () => (
    <div className="mx-auto flex w-full max-w-[740px] flex-col gap-4 py-4">
      <div className="space-y-1">
        <h1 className="text-[18px] font-semibold tracking-tight text-ink">
          What would you like to change?
        </h1>
        <p className="text-[13px] text-sec">
          Choose a project or try this example with a copy of a small website.
        </p>
      </div>

      {renderModelBar()}

      {capabilities && !capabilities.workerFound && (
        <AlertBanner tone="warn" title="Local agent helper not found">
          <p className="text-sec">
            Install or rebuild the Cloak Agent helper before starting a local project session.
          </p>
        </AlertBanner>
      )}

      {pendingFolder ? (
        <div className="cloak-card space-y-3 p-4">
          <div className="flex items-center gap-2">
            <FolderOpen aria-hidden="true" className="h-4 w-4 text-info" />
            <h2 className="text-[14px] font-semibold text-ink">Confirm folder read access</h2>
          </div>
          <div className="space-y-0.5">
            <p className="text-[13px] font-semibold text-ink">{pendingFolder.name}</p>
            <p className="select-text break-all font-mono-cloak text-[11.5px] text-sec">
              {pendingFolder.path}
            </p>
          </div>
          <p className="text-[12px] text-sec">
            On this device · Project read access · Commands off · Never switches to cloud. You approve every edit before saving.
          </p>
          <div className="flex flex-wrap gap-2">
            <button
              type="button"
              onClick={() => setPendingFolder(null)}
              className="cloak-btn-secondary"
            >
              Cancel
            </button>
            <button
              type="button"
              data-testid="agent.project.confirm"
              disabled={!canStartProject}
              onClick={() => void handleConfirmFolder()}
              className="cloak-btn-primary"
            >
              Use this folder
            </button>
          </div>
        </div>
      ) : (
        <div className="space-y-2.5">
          <button
            type="button"
            data-testid="agent.project.sample"
            disabled={!canStartProject}
            onClick={() => void handleChooseSample()}
            className={[
              "flex w-full items-center justify-between gap-3 rounded-[10px]",
              "border border-hairline bg-card px-4 py-3.5 text-left cursor-pointer",
              "transition-colors hover:bg-hover disabled:cursor-not-allowed disabled:opacity-50",
            ].join(" ")}
          >
            <div className="min-w-0 space-y-0.5">
              <p className="text-[13.5px] font-semibold text-ink">Download page</p>
              <p className="text-[12px] text-sec">
                Try with two temporary files
              </p>
            </div>
            <span className="shrink-0 text-[12.5px] font-medium text-info">Try sample</span>
          </button>

          <div className="flex flex-wrap items-center gap-2">
            <button
              type="button"
              data-testid="agent.project.choose"
              disabled={!canStartProject}
              onClick={() => void handlePickFolder()}
              className="cloak-btn-secondary inline-flex items-center gap-1.5"
            >
              <FolderOpen aria-hidden="true" className="h-3.5 w-3.5" />
              Choose my folder
            </button>
          </div>
        </div>
      )}

      {localError && (
        <p role="alert" className="select-text text-[12.5px] text-err">
          {localError}
        </p>
      )}

      <p className="text-[12px] text-muted">
        This conversation isn&apos;t saved and ends when you quit. Applied edits stay in your project.
      </p>
    </div>
  );

  const renderReview = (snap: AgentSessionSnapshotDto, proposal: AgentStagedProposalDto) => {
    const stale = isStaleProposalError(snap);
    return (
      <section aria-label="Suggested edit review" className="cloak-card space-y-3.5 p-4">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="min-w-0 space-y-0.5">
            <h2 className="text-[14px] font-semibold text-ink">
              Suggested edit · {proposal.fileName}
            </h2>
            <p className="font-mono-cloak text-[11.5px] text-sec">
              {proposal.relativePath} · +{proposal.addedLines} / -{proposal.removedLines}
            </p>
          </div>
          <button
            type="button"
            data-testid="agent.review.diff.toggle"
            aria-expanded={showExactEdit}
            onClick={() => setShowExactEdit((v) => !v)}
            className="text-[12px] font-medium text-info hover:underline cursor-pointer"
          >
            {showExactEdit ? "Hide exact edit" : "Show exact edit"}
          </button>
        </div>

        {snap.sourceExcerpts.length > 0 &&
          renderSourceStrip(snap.sourceExcerpts.map((e) => e.relativePath))}

        {proposal.changeRows.length > 0 && (
          <div className="space-y-2">
            {proposal.changeRows.map((row) => (
              <div
                key={`${row.lineNumber}:${row.currentLine}:${row.proposedLine}`}
                className="rounded-[8px] border border-hairline bg-subtle p-3 space-y-1.5"
              >
                <p className="font-mono-cloak text-[11px] text-muted">Line {row.lineNumber}</p>
                <div className="grid gap-2.5 sm:grid-cols-2">
                  <div className="min-w-0 space-y-0.5">
                    <p className="text-[11px] font-semibold text-muted">Current</p>
                    <p className="select-text break-words font-mono-cloak text-[12px] text-ink">
                      {row.currentLine || "(blank)"}
                    </p>
                  </div>
                  <div className="min-w-0 space-y-0.5">
                    <p className="text-[11px] font-semibold text-ok">Proposed</p>
                    <p className="select-text break-words font-mono-cloak text-[12px] text-ink">
                      {row.proposedLine || "(removed)"}
                    </p>
                  </div>
                </div>
              </div>
            ))}
          </div>
        )}

        {(showExactEdit || proposal.changeRows.length === 0) && (
          <pre
            className={[
              "select-text overflow-x-auto rounded-[8px] border border-hairline",
              "bg-subtle p-3 font-mono-cloak text-[11.5px] leading-relaxed text-ink",
            ].join(" ")}
          >
            {proposal.previewDiff}
          </pre>
        )}

        {stale && (
          <AlertBanner
            tone="warn"
            role="status"
            icon={<TriangleAlert aria-hidden="true" className="h-4 w-4" />}
            title={agentStaleConflictMessage(proposal.fileName)}
            actions={
              <button
                type="button"
                data-testid="agent.review.recheck"
                disabled={busy}
                onClick={() => void handleRecheck(proposal)}
                className="cloak-btn-secondary text-[12px]"
              >
                Check again
              </button>
            }
          />
        )}

        <p className="text-[12px] text-sec">
          Nothing has changed yet. Saving updates one local file.
        </p>

        <div className="flex flex-wrap items-center justify-between gap-2">
          <button
            type="button"
            data-testid="agent.review.discard"
            disabled={busy}
            onClick={() => void handleDiscard(proposal)}
            className="cloak-btn-secondary"
          >
            Discard
          </button>
          <button
            type="button"
            data-testid="agent.review.apply"
            disabled={busy || stale}
            onClick={() => void handleApply(proposal)}
            className="cloak-btn-primary"
          >
            Save to {proposal.fileName}
          </button>
        </div>
      </section>
    );
  };

  const renderSession = (snap: AgentSessionSnapshotDto) => {
    const modelLabel = snap.pinnedModelLabel || snap.pinnedModel || "Built-in local model";
    const primaryLabel = agentPrimaryActionLabel(snap);
    const showError = (localError ?? snap.lastError) && !isStaleProposalError(snap);
    return (
      <div className="mx-auto flex w-full max-w-[740px] flex-col gap-4 py-2">
        <div className="flex flex-wrap items-center justify-between gap-2 border-b border-hairline pb-3">
          <div className="min-w-0 space-y-0.5">
            <h1 className="text-[15px] font-semibold text-ink">
              {snap.projectName ?? "Project"}{" "}
              <span className="font-normal text-sec">· On this device</span>
            </h1>
            <p className="text-[12px] text-sec">
              Project read access · Commands off · {modelLabel}
            </p>
          </div>
          <button
            type="button"
            data-testid="agent.session.clear"
            disabled={busy && snap.phase === "finishing_save"}
            onClick={() => void handleClear()}
            className="cloak-btn-secondary text-[12px]"
          >
            Clear
          </button>
        </div>

        {snap.phase === "stop_unconfirmed" && (
          <AlertBanner tone="err" role="alert" title="Stop unconfirmed">
            <p className="text-sec">
              Cloak could not confirm that background work stopped. Clear this session before starting another run.
            </p>
          </AlertBanner>
        )}

        {savedNotice && !snap.stagedProposal && (
          <AlertBanner
            tone="ok"
            role="status"
            icon={<CheckCircle2 aria-hidden="true" className="h-4 w-4" />}
            title={agentSavedConfirmation(savedNotice.fileName, savedNotice.isSample)}
          >
            <p className="text-sec">
              You can ask a follow-up question or clear this session.
            </p>
          </AlertBanner>
        )}

        {snap.messages.length > 0 && (
          <div className="space-y-2.5">
            {snap.messages.map((msg) => (
              <article
                key={msg.id}
                aria-label={msg.role === "user" ? "Your request" : "Cloak Agent reply"}
                className={`rounded-[9px] border p-3.5 space-y-2 ${
                  msg.role === "user"
                    ? "border-strong bg-subtle"
                    : "border-hairline bg-card"
                }`}
              >
                <p className="text-[11.5px] font-semibold text-sec">
                  {msg.role === "user" ? "You" : "Cloak Agent"}
                </p>
                <p className="select-text whitespace-pre-wrap text-[13px] leading-relaxed text-ink">
                  {msg.text}
                </p>
                {renderSourceStrip(msg.sourcesRead)}
              </article>
            ))}
          </div>
        )}

        {(activePhase || busy) && (
          <SubtlePanel className="flex flex-wrap items-center justify-between gap-2 py-2.5 text-[12.5px]">
            <div className="flex items-center gap-2">
              <LoaderCircle aria-hidden="true" className="h-4 w-4 animate-spin text-sec" />
              <span role="status" className="font-medium text-ink">
                {agentStageLabel(snap, startingModel)}
              </span>
            </div>
            {snap.phase !== "finishing_save" && (
              <button
                type="button"
                data-testid="agent.run.stop"
                onClick={() => void handleStop()}
                className="cloak-btn-secondary inline-flex items-center gap-1.5 text-[12px]"
              >
                <CircleStop aria-hidden="true" className="h-3.5 w-3.5" />
                Stop
              </button>
            )}
          </SubtlePanel>
        )}

        {snap.stagedProposal && renderReview(snap, snap.stagedProposal)}

        {showError && (
          <p role="alert" className="select-text text-[12.5px] text-err">
            {localError ?? snap.lastError}
          </p>
        )}

        {!snap.stagedProposal && snap.phase !== "stop_unconfirmed" && (
          <form
            onSubmit={(e) => {
              e.preventDefault();
              void handleStartTurn();
            }}
            className="cloak-card space-y-2.5 p-3.5"
          >
            {snap.isSampleProject && snap.sampleFiles.length > 0 && (
              <div className="flex flex-wrap gap-1.5">
                {snap.sampleFiles.map((file) => (
                  <span
                    key={file}
                    className={[
                      "inline-flex items-center gap-1 rounded-[6px] border border-hairline",
                      "bg-subtle px-2 py-0.5 font-mono-cloak text-[11.5px] text-sec",
                    ].join(" ")}
                  >
                    <FileText aria-hidden="true" className="h-3 w-3 text-muted" />
                    {file}
                  </span>
                ))}
              </div>
            )}
            <label htmlFor="cloak-agent-prompt" className="sr-only">
              Agent prompt
            </label>
            <textarea
              id="cloak-agent-prompt"
              rows={3}
              value={draftPrompt}
              disabled={activePhase || busy}
              onChange={(e) => setDraftPrompt(e.target.value)}
              onKeyDown={(e) => {
                if ((e.ctrlKey || e.metaKey) && e.key === "Enter") {
                  e.preventDefault();
                  void handleStartTurn();
                }
              }}
              placeholder="Ask Cloak to inspect files or suggest one edit… (Ctrl+Enter to run)"
              className="cloak-input w-full resize-none"
            />
            <div className="flex items-center justify-end gap-2">
              {activePhase ? (
                <button
                  type="button"
                  data-testid="agent.run.stop"
                  onClick={() => void handleStop()}
                  className="cloak-btn-secondary inline-flex items-center gap-1.5"
                >
                  <CircleStop aria-hidden="true" className="h-3.5 w-3.5" />
                  Stop
                </button>
              ) : (
                <button
                  type="submit"
                  data-testid="agent.run.start"
                  disabled={!draftPrompt.trim() || busy || hasExternalServer}
                  className="cloak-btn-primary inline-flex items-center gap-1.5"
                >
                  <Play aria-hidden="true" className="h-3.5 w-3.5" />
                  {primaryLabel}
                </button>
              )}
            </div>
          </form>
        )}

        <p className="text-[12px] text-muted">
          {snap.isSampleProject
            ? "Cloak can read both sample files. You approve edits before saving."
            : "Cloak can read eligible text files in this folder. You approve edits before saving."}{" "}
          Conversation isn&apos;t saved.
        </p>
      </div>
    );
  };

  return (
    <div className="min-h-0 flex-1 overflow-y-auto overscroll-contain px-1 pb-4">
      {snapshot?.projectRoot ? renderSession(snapshot) : renderEmpty()}
    </div>
  );
}
