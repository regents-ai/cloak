import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import {
  CheckCircle2,
  FileSearch,
  FlaskConical,
  FolderPlus,
  Lock,
  MessageSquare,
  RefreshCw,
  ShieldAlert,
  Sparkles,
  Upload,
} from "lucide-react";
import { Disclosure } from "../components/Controls";
import { OutsideLink } from "../components/Feedback";
import { IntegrationLogo } from "../components/ProviderLogos";
import { AlertBanner, CopyButton, MetricStrip, SectionCard, SubtlePanel } from "../components/primitives";
import { errText, formatBytes, humanizeToken, shortMiddle } from "../lib/format";
import { useAsyncAction, useCopyText, useTauriEvent } from "../lib/hooks";
import { cloakIpc, pickLocalFile, plural } from "../lib/ipc";
import { isTauriRuntime } from "../lib/rpc";
import { moveTabFocus } from "../lib/navigation";
import {
  BIO_AGENT_WORKFLOWS,
  RIGHTS_NOT_COMPUTED,
  SCIENCE_TEMPLATES,
  buildBibtexEntry,
  createScienceEpochGate,
  evaluateAirlockBlockReason,
  filterScienceItems,
  formatCorpusHit,
  honestEngineSummary,
  isActionableScienceOp,
  isLegalHandoffOp,
  singleLine,
  type BioResearchPreviewDto,
  type BioSubTab,
  type LabFileEntryDto,
  type LabProvenanceRecordDto,
  type LabRoleAssignmentDto,
  type MoleculeLabDto,
  type NotebookSnapshotDto,
  type ScienceLocalEnvDto,
  type ScienceOperationDto,
  type ScienceWorkspaceSnapshotDto,
  type StagedSciencePayloadDto,
} from "../lib/science";
import type { AppStateSnapshot, Phase3RuntimeStatusDto } from "../types/cloak";

const SUB_TABS: ReadonlyArray<readonly [BioSubTab, string]> = [
  ["explore", "Explore"],
  ["research", "Research"],
  ["labs", "Labs"],
  ["funding", "Funding & IP"],
  ["notebooks", "Notebooks"],
];

const EXPORT_FORMATS = ["html", "ipynb", "script", "markdown", "wasmHtml"] as const;

interface Props {
  state: AppStateSnapshot;
  phase3Status: Phase3RuntimeStatusDto | null;
  chatAvailable: boolean;
  onOpenGeneral: () => void;
  onStartTor: () => void;
  onOpenFunds: () => void;
  onOpenInChat: (draft: string) => void;
  onAnnounce: (msg: string) => void;
}

interface StageUploadPayload {
  fileName: string;
  sourcePath?: string;
  inlineContent?: string;
}

interface RefreshOptions {
  preferredLab?: string;
  syncConfig?: boolean;
  includeEnv?: boolean;
}

function ActionBtn({
  primary,
  xs,
  disabled,
  title,
  onClick,
  children,
}: {
  primary?: boolean;
  xs?: boolean;
  disabled?: boolean;
  title?: string;
  onClick: () => void;
  children: ReactNode;
}) {
  const base = primary ? "cloak-btn-primary" : "cloak-btn-secondary";
  const size = xs ? "py-0.5 text-[11px]" : "py-1 text-[11.5px]";
  return (
    <button
      type="button"
      disabled={disabled}
      title={title}
      onClick={onClick}
      className={`${base} ${size} inline-flex items-center gap-1`}
    >
      {children}
    </button>
  );
}

export function BioView({
  state,
  phase3Status,
  chatAvailable,
  onOpenGeneral,
  onStartTor,
  onOpenFunds,
  onOpenInChat,
  onAnnounce,
}: Props) {
  const [subTab, setSubTab] = useState<BioSubTab>("explore");
  const [snap, setSnap] = useState<ScienceWorkspaceSnapshotDto | null>(null);
  const [envInfo, setEnvInfo] = useState<ScienceLocalEnvDto | null>(null);
  const [nbSnap, setNbSnap] = useState<NotebookSnapshotDto | null>(null);
  const [selectedLabId, setSelectedLabId] = useState("mol-local-draft-lab");
  const [labFiles, setLabFiles] = useState<LabFileEntryDto[]>([]);
  const [labRoles, setLabRoles] = useState<LabRoleAssignmentDto[]>([]);
  const [labProv, setLabProv] = useState<LabProvenanceRecordDto[]>([]);
  const [staged, setStaged] = useState<StagedSciencePayloadDto | null>(null);
  const [preview, setPreview] = useState<BioResearchPreviewDto | null>(null);
  const [selectedNbId, setSelectedNbId] = useState<string | null>(null);
  const [inFlightCount, setInFlightCount] = useState(0);
  const busy = inFlightCount > 0;
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  const [openlabsQuery, setOpenlabsQuery] = useState("");
  const [researchQuery, setResearchQuery] = useState("");
  const [labFilesQuery, setLabFilesQuery] = useState("");
  const [fundingQuery, setFundingQuery] = useState("");
  const [question, setQuestion] = useState("");
  const [queryKind, setQueryKind] = useState("papers");
  const [noteBody, setNoteBody] = useState("");
  const [noteCites, setNoteCites] = useState("");
  const [showNoteForm, setShowNoteForm] = useState(false);
  const [showDraftForm, setShowDraftForm] = useState(false);
  const [draftTitle, setDraftTitle] = useState("");
  const [draftBody, setDraftBody] = useState("");
  const [draftCites, setDraftCites] = useState("");
  const [privateTerms, setPrivateTerms] = useState("");
  const [inlineName, setInlineName] = useState("assay-note.md");
  const [inlineText, setInlineText] = useState("");
  const [showInline, setShowInline] = useState(false);
  const [stageVisibility, setStageVisibility] = useState("localConfidential");
  const [showNewLab, setShowNewLab] = useState(false);
  const [newLabName, setNewLabName] = useState("");
  const [newLabSummary, setNewLabSummary] = useState("");
  const [roleMember, setRoleMember] = useState("");
  const [roleTarget, setRoleTarget] = useState("contributor");
  const [showGov, setShowGov] = useState(false);
  const [showContracts, setShowContracts] = useState(false);
  const [editingIdent, setEditingIdent] = useState<string | null>(null);
  const [identSecret, setIdentSecret] = useState("");
  const [expandedFileId, setExpandedFileId] = useState<string | null>(null);

  const mountedRef = useRef(true);
  const [gate] = useState(createScienceEpochGate);
  const opSeqRef = useRef(0);
  const selectedLabRef = useRef(selectedLabId);
  selectedLabRef.current = selectedLabId;
  const activeLabRef = useRef(selectedLabId);
  const eventSubscribedRef = useRef(false);
  const { copy } = useCopyText(onAnnounce);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      eventSubscribedRef.current = false;
      gate.invalidateAll();
    };
  }, [gate]);

  const parseList = (raw: string) => raw.split(/[,\n]/).map((s) => s.trim()).filter(Boolean);

  const clearStaged = useCallback(() => {
    gate.invalidate("stage");
    setStaged(null);
  }, [gate]);

  const clearResearch = useCallback(() => {
    gate.invalidate("research");
    setPreview(null);
  }, [gate]);

  const loadLabBundle = useCallback(
    async (labId: string) => {
      const tok = gate.begin("lab");
      try {
        const res = await cloakIpc.scienceAction<{
          files: LabFileEntryDto[];
          roles: LabRoleAssignmentDto[];
          provenance: LabProvenanceRecordDto[];
        }>("molecule.list_files", { labId });
        if (!mountedRef.current || !gate.commit("lab", tok)) return;
        setLabFiles(res.files ?? []);
        setLabRoles(res.roles ?? []);
        setLabProv(res.provenance ?? []);
      } catch (e) {
        if (mountedRef.current && gate.isCurrent("lab", tok)) setError(errText(e));
      }
    },
    [gate],
  );

  const selectLab = useCallback(
    (nextId: string) => {
      selectedLabRef.current = nextId;
      activeLabRef.current = nextId;
      setSelectedLabId(nextId);
      clearStaged();
      void loadLabBundle(nextId);
    },
    [clearStaged, loadLabBundle],
  );

  const refreshAll = useCallback(
    async ({ preferredLab, syncConfig = false, includeEnv = false }: RefreshOptions = {}) => {
      const snapTok = gate.begin("snapshot");
      const nbTok = gate.begin("notebooks");
      const snapOp = syncConfig ? "science.update_config" : "science.snapshot";
      try {
        const [nextSnap, nextEnv, nextNb] = await Promise.all([
          cloakIpc.scienceAction<ScienceWorkspaceSnapshotDto>(snapOp, {}),
          includeEnv
            ? cloakIpc.scienceAction<ScienceLocalEnvDto>("science.local_env", {}).catch(() => null)
            : Promise.resolve(null),
          cloakIpc.notebooksAction<NotebookSnapshotDto>("notebooks.snapshot", {}).catch(() => null),
        ]);
        if (!mountedRef.current) return;
        if (gate.commit("snapshot", snapTok)) {
          setSnap(nextSnap);
          if (nextEnv) setEnvInfo(nextEnv);
          if (!nextSnap.networkGate.allowed) clearResearch();
          const currentLab = selectedLabRef.current;
          const target = preferredLab ?? currentLab;
          const resolved = nextSnap.labs.find((l) => l.labId === target)?.labId
            ?? nextSnap.labs[0]?.labId
            ?? target;
          if (resolved !== currentLab) {
            selectedLabRef.current = resolved;
            activeLabRef.current = resolved;
            setSelectedLabId(resolved);
            clearStaged();
          }
          await loadLabBundle(resolved);
        }
        if (nextNb && gate.commit("notebooks", nbTok)) {
          setNbSnap(nextNb);
          setSelectedNbId((cur) =>
            cur && nextNb.notebooks.some((n) => n.documentId === cur)
              ? cur
              : (nextNb.notebooks[0]?.documentId ?? null),
          );
        }
      } catch (e) {
        if (mountedRef.current && gate.isCurrent("snapshot", snapTok)) setError(errText(e));
      }
    },
    [gate, clearResearch, clearStaged, loadLabBundle],
  );

  const restrictedPosture =
    state.offlineSessionEnforced || state.securityProfile === "localOnly";

  useEffect(() => {
    if (restrictedPosture) {
      clearResearch();
      clearStaged();
      setEditingIdent(null);
      setIdentSecret("");
    }
    void refreshAll({ syncConfig: true, includeEnv: true });
  }, [
    state.securityProfile,
    state.offlineSessionEnforced,
    state.firewallSnapshot.tokenTor,
    phase3Status?.torState,
    state.activeProjectId,
    restrictedPosture,
    clearResearch,
    clearStaged,
    refreshAll,
  ]);

  useTauriEvent(
    cloakIpc.onScienceUpdated,
    () => {
      void refreshAll();
    },
    () => {
      eventSubscribedRef.current = isTauriRuntime();
    },
  );

  const runOp = useCallback(
    async <T,>(
      fn: () => Promise<T>,
      okMsg?: string | ((res: T) => string | null),
      stillCurrent?: () => boolean,
    ): Promise<T | null> => {
      const seq = ++opSeqRef.current;
      const canNotify = () =>
        mountedRef.current && seq === opSeqRef.current && (stillCurrent ? stillCurrent() : true);
      setInFlightCount((n) => n + 1);
      setError(null);
      try {
        const res = await fn();
        if (!mountedRef.current || (stillCurrent && !stillCurrent())) return null;
        const msg = typeof okMsg === "function" ? okMsg(res) : okMsg;
        if (msg && seq === opSeqRef.current) {
          setNotice(msg);
          onAnnounce(msg);
        }
        return res;
      } catch (e) {
        if (canNotify()) setError(errText(e));
        return null;
      } finally {
        if (mountedRef.current) setInFlightCount((n) => Math.max(0, n - 1));
      }
    },
    [onAnnounce],
  );

  const runSci = useCallback(
    async <T = unknown,>(
      op: string,
      params: Record<string, unknown>,
      msg?: string | ((res: T) => string | null),
      preferredLab?: string,
    ): Promise<T | null> => {
      const res = await runOp(() => cloakIpc.scienceAction<T>(op, params), msg);
      if (res && (!eventSubscribedRef.current || preferredLab)) {
        await refreshAll({ preferredLab });
      }
      return res;
    },
    [runOp, refreshAll],
  );

  const runNb = useCallback(
    async <T = unknown,>(
      op: string,
      params: Record<string, unknown>,
      msg?: string | ((res: T) => string | null),
      jumpToNotebooks = false,
    ): Promise<T | null> => {
      const res = await runOp(() => cloakIpc.notebooksAction<T>(op, params), msg);
      if (res) {
        if (jumpToNotebooks) setSubTab("notebooks");
        if (!eventSubscribedRef.current) await refreshAll();
      }
      return res;
    },
    [runOp, refreshAll],
  );

  const labs = snap?.labs ?? [];
  const activeLab: MoleculeLabDto | undefined =
    labs.find((l) => l.labId === selectedLabId) ?? labs[0];
  activeLabRef.current = activeLab?.labId ?? selectedLabId;
  const isLocalWritable = activeLab?.category === "localDraft";
  const firstLocalLab = labs.find((l) => l.category === "localDraft");
  const actionableOps = useMemo(
    () => (snap?.operations ?? []).filter(isActionableScienceOp),
    [snap?.operations],
  );
  const filteredOpenLabs = useMemo(
    () => filterScienceItems(snap?.openlabs ?? [], openlabsQuery, (p) => [p.title, p.hypothesisSummary, p.projectId]),
    [snap?.openlabs, openlabsQuery],
  );
  const filteredResearch = useMemo(
    () => filterScienceItems(snap?.cachedResearch ?? [], researchQuery, (r) => [r.question, r.synthesisMarkdown, r.authorIdentity]),
    [snap?.cachedResearch, researchQuery],
  );
  const filteredFiles = useMemo(
    () => filterScienceItems(labFiles, labFilesQuery, (f) => [f.path, f.encryptionLabel, f.agentContributionBadge]),
    [labFiles, labFilesQuery],
  );
  const filteredLaunches = useMemo(
    () => filterScienceItems(snap?.launches ?? [], fundingQuery, (l) => [l.name, l.thesisSummary, l.fundingStatus]),
    [snap?.launches, fundingQuery],
  );
  const engineSummary = honestEngineSummary(state.platform);
  const contracts = snap?.contracts ?? [];
  const liveCount = contracts.filter((c) => c.evidenceState === "liveVerified").length;
  const marimoReady = envInfo?.checks.some((c) => c.name === "marimo" && c.ready);
  const blocker = envInfo?.installBlockedReason ?? (!envInfo?.canInstallMarimo ? "Install uv or Python 3 first." : undefined);
  const marimoUrl = `https://pypi.org/project/marimo/${envInfo?.pinnedMarimoVersion}/`;
  const { busy: installingMarimo, run: installMarimo } = useAsyncAction(async () => {
    const next = await runOp(cloakIpc.installMarimoRuntime, "Installed isolated marimo runtime.");
    if (next) setEnvInfo(next);
  });
  const activeNb = (nbSnap?.notebooks ?? []).find((n) => n.documentId === selectedNbId)
    ?? nbSnap?.notebooks[0]
    ?? null;
  const airlockBlock = staged
    ? evaluateAirlockBlockReason({
        stagedPassed: staged.readyForReview,
        isLocalWritableLab: isLocalWritable,
        visibility: stageVisibility,
        envelopeVerified: Boolean(snap?.envelopeVerified),
      })
    : null;
  const postureLabel = state.offlineSessionEnforced
    ? "Offline session"
    : state.securityProfile === "localOnly"
      ? "Local only"
      : state.securityProfile === "anonCloud"
        ? "Tor"
        : "Allow all";

  const stageUpload = async (payload: StageUploadPayload): Promise<boolean> => {
    const tok = gate.begin("stage");
    const targetLab = activeLabRef.current;
    const isCurrentStage = () =>
      gate.isCurrent("stage", tok) && activeLabRef.current === targetLab;
    const res = await runOp(
      () =>
        cloakIpc.scienceAction<StagedSciencePayloadDto>("molecule.stage_upload", {
          labId: targetLab,
          fileName: payload.fileName,
          mimeType: payload.fileName.endsWith(".md") ? "text/markdown" : "text/plain",
          sourcePath: payload.sourcePath,
          inlineContent: payload.inlineContent,
          privateTerms: parseList(privateTerms),
        }),
      (r) =>
        r.readyForReview
          ? `${r.fileName} passed IP X-Ray and is ready for review.`
          : `Held back ${r.fileName}: review flagged items before sharing.`,
      isCurrentStage,
    );
    if (res && activeLabRef.current === targetLab && gate.commit("stage", tok)) {
      setStaged(res);
      return true;
    }
    return false;
  };

  const renderOpRow = (op: ScienceOperationDto) => {
    const isLegal = isLegalHandoffOp(op);
    const isOpenLabsApproved = op.phase === "approved" && op.kind === "stageOpenLabsPost";
    const statusText = isLegal && op.phase === "prepared" ? "Browser Handoff" : humanizeToken(op.phase);
    const warnTone = op.phase === "prepared" || op.phase === "reconciling";
    return (
      <div key={op.opId} className="flex flex-wrap items-center justify-between gap-2 py-2 text-[12px]">
        <div className="min-w-0 flex-1 [overflow-wrap:anywhere]">
          <p dir="auto" className="font-medium">{singleLine(op.summary, op.opId)}</p>
          <p dir="auto" className="text-[11px] text-sec">
            {op.proposedBy ? `Proposed by ${singleLine(op.proposedBy, "Agent")} · ` : ""}
            {singleLine(op.exactEffect, `SHA ${shortMiddle(op.payloadSha256, 8, 6)}`)}
          </p>
        </div>
        <div className="flex flex-wrap items-center gap-1.5">
          <span className={`text-[11px] font-medium ${warnTone ? "text-warn" : "text-sec"}`}>{statusText}</span>
          {op.phase === "prepared" && isLegal ? (
            <>
              <OutsideLink href="https://app.molecule.xyz" label="Open Molecule" />
              <ActionBtn xs disabled={busy} onClick={() => void runSci("science.cancel_op", { opId: op.opId }, "Dismissed legal handoff.")}>
                Dismiss
              </ActionBtn>
            </>
          ) : (
            <>
              {op.phase === "prepared" && (
                <ActionBtn
                  primary
                  xs
                  disabled={busy}
                  onClick={() =>
                    void runSci(
                      "science.approve_op",
                      { opId: op.opId, expectedPayloadSha256: op.payloadSha256 },
                      `Approved ${op.summary}.`,
                    )
                  }
                >
                  Approve
                </ActionBtn>
              )}
              {isOpenLabsApproved && (
                <>
                  <OutsideLink href="https://openlabs.bio" label="Open OpenLabs" />
                  <ActionBtn
                    primary
                    xs
                    disabled={busy}
                    onClick={() =>
                      void runSci(
                        "science.reconcile_op",
                        { opId: op.opId, remoteCompleted: true },
                        "Marked OpenLabs draft posted.",
                      )
                    }
                  >
                    Mark Posted
                  </ActionBtn>
                </>
              )}
              {(op.phase === "reconciling" || op.phase === "challengeRequested") && (
                <ActionBtn
                  xs
                  disabled={busy}
                  onClick={() => void runSci("science.reconcile_op", { opId: op.opId, remoteCompleted: false }, "Marked operation failed.")}
                >
                  Mark Failed
                </ActionBtn>
              )}
              {(op.phase === "prepared" || op.phase === "approved" || op.phase === "reconciling") && (
                <ActionBtn
                  xs
                  disabled={busy}
                  onClick={() =>
                    void runSci("science.cancel_op", { opId: op.opId }, "Cancelled operation cleanly.")
                  }
                >
                  Cancel
                </ActionBtn>
              )}
            </>
          )}
        </div>
      </div>
    );
  };

  return (
    <div data-testid="cloak-bio-view" className="space-y-4 select-text">
      <SectionCard
        title="Bio & Molecule"
        subtitle="Local-first scientific evidence, Molecule IP X-Ray airlock, and reactive marimo notebooks."
        icon={
          <span className="inline-flex items-center gap-1">
            <IntegrationLogo id="bio" className="h-4 w-4 shrink-0" />
            <IntegrationLogo id="molecule" className="h-4 w-4 shrink-0" />
          </span>
        }
        actions={
          <>
            <span className="text-[12px] text-sec">{postureLabel}</span>
            <ActionBtn disabled={busy} onClick={() => void refreshAll({ includeEnv: true })}>
              <RefreshCw aria-hidden="true" className={`h-3.5 w-3.5 ${busy ? "animate-spin" : ""}`} />
              Refresh
            </ActionBtn>
          </>
        }
      >
        <div
          role="tablist"
          aria-label="Bio workspace sections"
          onKeyDown={moveTabFocus}
          className="flex flex-wrap gap-1 rounded-[8px] border border-hairline bg-subtle p-1"
        >
          {SUB_TABS.map(([id, label]) => (
            <button
              key={id}
              type="button"
              role="tab"
              aria-selected={subTab === id}
              tabIndex={subTab === id ? 0 : -1}
              onClick={() => setSubTab(id)}
              className={`rounded-[6px] px-3 py-1 text-[12px] font-medium cursor-pointer ${
                subTab === id ? "bg-cta text-cta-text" : "text-sec hover:bg-hover hover:text-ink"
              }`}
            >
              {label}
            </button>
          ))}
        </div>
      </SectionCard>

      {error && <AlertBanner tone="err" title="Bio & Molecule error"><p dir="auto">{error}</p></AlertBanner>}
      {notice && (
        <AlertBanner tone="ok" icon={<CheckCircle2 className="h-4 w-4" />} title="Updated">
          <p dir="auto">{notice}</p>
        </AlertBanner>
      )}

      {actionableOps.length > 0 && (
        <SectionCard
          title={`Pending Approval (${actionableOps.length})`}
          subtitle="Owner verification is required before any staged lab write or handoff proceeds."
          icon={<ShieldAlert className="h-4 w-4 text-warn shrink-0" />}
        >
          <div className="divide-y divide-hairline max-h-60 overflow-y-auto pr-1">
            {actionableOps.map(renderOpRow)}
          </div>
        </SectionCard>
      )}

      {subTab === "explore" && (
        <div className="space-y-4">
          <SectionCard
            title={engineSummary.headline}
            subtitle={engineSummary.detail}
            icon={<FlaskConical className="h-4 w-4 shrink-0 text-sec" />}
            actions={
              envInfo && <>
                {(!marimoReady || installingMarimo) && (
                  <ActionBtn
                    primary
                    disabled={busy || installingMarimo || !envInfo.canInstallMarimo || Boolean(envInfo.installBlockedReason)}
                    title={blocker ?? (busy ? "Wait for the current action to finish." : "Install in an isolated Python environment.")}
                    onClick={() => void installMarimo()}
                  >
                    {installingMarimo ? "Installing…" : `Install marimo ${envInfo.pinnedMarimoVersion}`}
                  </ActionBtn>
                )}
                {installingMarimo && (
                  <ActionBtn onClick={() => void cloakIpc.cancelMarimoRuntimeInstall().catch((e) => setError(errText(e)))}>
                    Cancel Install
                  </ActionBtn>
                )}
                <CopyButton value={envInfo.installCommand} label="Copy marimo Setup" size="sm" onAnnounce={onAnnounce} />
              </>
            }
          >
            {envInfo && (!marimoReady || installingMarimo) && (
              <div className="text-xs text-sec break-all" role="status">
                {blocker} <OutsideLink variant="inline" href={marimoUrl} label={marimoUrl} />
              </div>
            )}
            <MetricStrip
              items={(envInfo?.checks ?? []).map((c) => ({
                label: c.name,
                value: c.ready ? "Ready" : "Setup",
                sub: c.detail,
                tone: c.ready ? "ok" : "neutral",
              }))}
            />
            <div className="flex flex-wrap gap-1.5 pt-1">
              {SCIENCE_TEMPLATES.map((tpl) => (
                <ActionBtn
                  key={tpl.id}
                  disabled={busy}
                  title={tpl.subtitle}
                  onClick={() => void runNb("notebooks.create_from_template", { templateId: tpl.id }, `Created ${tpl.title}.`, true)}
                >
                  Open {tpl.title}
                </ActionBtn>
              ))}
            </div>
          </SectionCard>

          <SectionCard
            title="Cloak Agent & Incognito Workflows"
            subtitle="Drive Bio, Molecule, and marimo via Cloak MCP tools with owner-approved airlocks."
            icon={<Sparkles className="h-4 w-4 shrink-0 text-sec" />}
          >
            <div className="grid grid-cols-1 gap-2 sm:grid-cols-3">
              {BIO_AGENT_WORKFLOWS.map((wf) => (
                <SubtlePanel key={wf.id} className="flex min-w-0 flex-col justify-between gap-2">
                  <div className="space-y-1">
                    <p className="text-[12.5px] font-semibold">{wf.title}</p>
                    <p className="text-[11.5px] text-sec">{wf.summary}</p>
                  </div>
                  <div className="flex flex-wrap gap-1.5">
                    {chatAvailable && (
                      <ActionBtn primary xs onClick={() => onOpenInChat(wf.prompt)}>
                        <MessageSquare className="h-3 w-3" />
                        Chat
                      </ActionBtn>
                    )}
                    <CopyButton value={wf.prompt} label="Copy Prompt" size="sm" onAnnounce={onAnnounce} />
                  </div>
                </SubtlePanel>
              ))}
            </div>
          </SectionCard>

          <SectionCard
            title="OpenLabs Index"
            subtitle={`${plural(filteredOpenLabs.length, "study", "studies")} · Published hypotheses and datasets`}
            actions={
              <ActionBtn onClick={() => setShowDraftForm((v) => !v)}>
                {showDraftForm ? "Cancel Draft" : "New Draft"}
              </ActionBtn>
            }
          >
            {showDraftForm && (
              <SubtlePanel className="space-y-2">
                <input
                  className="cloak-input w-full text-[12px]"
                  placeholder="Study or hypothesis title…"
                  value={draftTitle}
                  onChange={(e) => setDraftTitle(e.target.value)}
                />
                <textarea
                  rows={3}
                  className="cloak-input w-full text-[12px]"
                  placeholder="Draft body (checked locally for secrets and private terms)…"
                  value={draftBody}
                  onChange={(e) => setDraftBody(e.target.value)}
                />
                <div className="flex flex-wrap items-center gap-2">
                  <input
                    className="cloak-input min-w-0 flex-1 text-[12px]"
                    placeholder="Citations (comma-separated DOIs or URLs)"
                    value={draftCites}
                    onChange={(e) => setDraftCites(e.target.value)}
                  />
                  <ActionBtn
                    primary
                    disabled={busy || !draftTitle.trim() || !draftBody.trim()}
                    onClick={() =>
                      void runSci(
                        "bio.stage_openlabs_post",
                        {
                          title: draftTitle.trim(),
                          body: draftBody.trim(),
                          citations: parseList(draftCites),
                          privateTerms: parseList(privateTerms),
                        },
                        "Checked OpenLabs draft on this computer.",
                      )
                    }
                  >
                    Check Draft
                  </ActionBtn>
                </div>
                {(snap?.openlabsDrafts ?? []).length > 0 && (
                  <div className="max-h-40 space-y-1.5 overflow-y-auto border-t border-hairline pt-2 pr-1">
                    {(snap?.openlabsDrafts ?? []).map((d) => (
                      <div key={d.draftId} className="flex flex-wrap items-center justify-between gap-2 text-[11.5px]">
                        <span className="min-w-0 truncate font-medium">
                          {singleLine(d.title, "Draft")} · {d.readyForReview ? "Ready" : "Held back"}
                        </span>
                        <ActionBtn
                          xs
                          disabled={busy || !d.readyForReview}
                          onClick={() =>
                            void runSci(
                              "bio.propose_openlabs_post",
                              { draftId: d.draftId },
                              "Queued OpenLabs draft for approval.",
                            )
                          }
                        >
                          Save for Review
                        </ActionBtn>
                      </div>
                    ))}
                  </div>
                )}
              </SubtlePanel>
            )}
            <input
              type="search"
              className="cloak-input w-full text-[12px]"
              placeholder="Filter OpenLabs studies…"
              value={openlabsQuery}
              onChange={(e) => setOpenlabsQuery(e.target.value)}
            />
            <div className="grid grid-cols-1 gap-2 max-h-80 overflow-y-auto pr-1 sm:grid-cols-2">
              {filteredOpenLabs.map((p) => (
                <SubtlePanel key={p.projectId} className="min-w-0 space-y-1.5 [overflow-wrap:anywhere]">
                  <p dir="auto" className="text-[12.5px] font-semibold">{singleLine(p.title, p.projectId)}</p>
                  <p dir="auto" className="text-[11.5px] text-sec">{p.hypothesisSummary}</p>
                  <div className="flex flex-wrap items-center justify-between gap-2 pt-1 text-[11px] text-sec">
                    <span className="tabular-nums">{plural(p.citationCount, "citation", "citations")}</span>
                    <div className="flex flex-wrap items-center gap-1.5">
                      <ActionBtn
                        xs
                        disabled={busy}
                        onClick={() =>
                          void runNb(
                            "notebooks.create_bio_analysis",
                            {
                              title: singleLine(p.title, "Bio Analysis"),
                              contextSummary: p.hypothesisSummary,
                              citations: [`OpenLabs: ${p.projectId} (${p.browserUrl})`],
                            },
                            "Created analysis notebook.",
                            true,
                          )
                        }
                      >
                        Notebook
                      </ActionBtn>
                      <OutsideLink href={p.browserUrl} label="OpenLabs" />
                    </div>
                  </div>
                </SubtlePanel>
              ))}
            </div>
          </SectionCard>
        </div>
      )}

      {subTab === "research" && (
        <SectionCard
          title="Literature & Evidence Workbench"
          subtitle="Search published papers, patents, and clinical trials (benign literature analysis only)."
          icon={<FileSearch className="h-4 w-4 shrink-0 text-sec" />}
        >
          <div className="flex flex-wrap items-center gap-2">
            <select
              aria-label="Query kind"
              className="cloak-input py-1 text-[12px]"
              value={queryKind}
              onChange={(e) => {
                setQueryKind(e.target.value);
                clearResearch();
              }}
            >
              <option value="papers">Papers</option>
              <option value="patents">Patents</option>
              <option value="clinicalTrials">Clinical Trials</option>
              <option value="publicDatabase">Public Database</option>
              <option value="evidenceSynthesis">Evidence Synthesis</option>
            </select>
            <input
              className="cloak-input min-w-0 flex-1 text-[12px]"
              placeholder="Ask about papers, patents, or clinical trials…"
              value={question}
              onChange={(e) => {
                setQuestion(e.target.value);
                clearResearch();
              }}
            />
            <ActionBtn
              primary
              disabled={busy || !question.trim() || !snap?.networkGate.allowed}
              onClick={() => {
                const tok = gate.begin("research");
                void runOp(
                  () =>
                    cloakIpc.scienceAction<BioResearchPreviewDto>("bio.preview_research", {
                      question: question.trim(),
                      queryKind,
                      privateTerms: parseList(privateTerms),
                    }),
                  undefined,
                  () => gate.isCurrent("research", tok),
                ).then((res) => {
                  if (res && gate.commit("research", tok)) setPreview(res);
                });
              }}
            >
              Preview Query
            </ActionBtn>
            <ActionBtn onClick={() => setShowNoteForm((v) => !v)}>
              {showNoteForm ? "Cancel" : "Add Local Note"}
            </ActionBtn>
          </div>
          {!snap?.networkGate.allowed && (
            <AlertBanner
              tone="warn"
              icon={<Lock className="h-4 w-4" />}
              title="Remote query preview paused"
              actions={
                <>
                  {!state.offlineSessionEnforced
                    && state.securityProfile !== "localOnly"
                    && phase3Status?.torState !== "running" && (
                    <ActionBtn xs onClick={onStartTor}>Start Tor</ActionBtn>
                  )}
                  <ActionBtn xs onClick={onOpenGeneral}>Security Settings…</ActionBtn>
                </>
              }
            >
              <p dir="auto">
                {snap?.networkGate.reason || "Local notes and marimo templates still work offline with no account or wallet."}
              </p>
            </AlertBanner>
          )}
          {showNoteForm && (
            <SubtlePanel className="space-y-2">
              <textarea
                rows={3}
                className="cloak-input w-full text-[12px]"
                placeholder="Local synthesis findings (saved privately on this computer)…"
                value={noteBody}
                onChange={(e) => setNoteBody(e.target.value)}
              />
              <div className="flex flex-wrap gap-2">
                <input
                  className="cloak-input min-w-0 flex-1 text-[12px]"
                  placeholder="Citations (comma-separated DOIs or URLs)"
                  value={noteCites}
                  onChange={(e) => setNoteCites(e.target.value)}
                />
                <ActionBtn
                  primary
                  disabled={busy || (!question.trim() && !noteBody.trim())}
                  onClick={() =>
                    void runSci(
                      "bio.save_research_note",
                      {
                        question: question.trim() || noteBody.trim().slice(0, 120),
                        queryKind,
                        synthesisMarkdown: noteBody.trim(),
                        citations: parseList(noteCites),
                      },
                      "Saved note to local research notebook.",
                    ).then((r) => {
                      if (r) {
                        setNoteBody("");
                        setNoteCites("");
                        setShowNoteForm(false);
                      }
                    })
                  }
                >
                  Save Note
                </ActionBtn>
              </div>
            </SubtlePanel>
          )}
          {preview && (
            <SubtlePanel className="space-y-1.5">
              <p className="text-[12px] font-semibold">Review What Will Be Shared</p>
              <pre className="max-h-36 overflow-auto whitespace-pre-wrap break-words rounded bg-card p-2 font-mono-cloak text-[11px]">
                {preview.disclosurePreview.exactPreview}
              </pre>
              <p className="text-[11px] text-sec">{preview.note}</p>
            </SubtlePanel>
          )}
          <input
            type="search"
            className="cloak-input w-full text-[12px]"
            placeholder="Filter saved research notes…"
            value={researchQuery}
            onChange={(e) => setResearchQuery(e.target.value)}
          />
          <div className="space-y-2 max-h-96 overflow-y-auto pr-1">
            {filteredResearch.map((item) => (
              <SubtlePanel key={item.researchId} className="space-y-1.5 [overflow-wrap:anywhere]">
                <div className="flex flex-wrap items-start justify-between gap-2">
                  <p dir="auto" className="text-[12.5px] font-semibold">{singleLine(item.question, item.researchId)}</p>
                  <span className="text-[11px] text-sec tabular-nums">{plural(item.citations.length, "source", "sources")}</span>
                </div>
                <p dir="auto" className="text-[12px]">{item.synthesisMarkdown}</p>
                <p className="text-[11px] text-sec">
                  {item.authorIdentity} · {item.peerReviewStatus} · Correctness: {item.correctnessAssessment}
                </p>
                <div className="flex flex-wrap gap-1.5">
                  <ActionBtn
                    primary
                    xs
                    disabled={busy}
                    onClick={() =>
                      void runNb(
                        "notebooks.create_bio_analysis",
                        {
                          title: `Research: ${item.researchId}`,
                          contextSummary: `${item.question}\n\n${item.synthesisMarkdown}`,
                          citations: item.citations,
                        },
                        "Opened research note in marimo notebook.",
                        true,
                      )
                    }
                  >
                    Open Notebook
                  </ActionBtn>
                  <ActionBtn
                    xs
                    onClick={() =>
                      void copy(
                        buildBibtexEntry(item.researchId, item.question, item.authorIdentity, item.citations),
                        "BibTeX citation",
                      )
                    }
                  >
                    Copy BibTeX
                  </ActionBtn>
                  {chatAvailable && (
                    <ActionBtn
                      xs
                      onClick={() =>
                        onOpenInChat(
                          `Literature Note (${item.peerReviewStatus})\nQuestion: ${item.question}\n\n${item.synthesisMarkdown}`,
                        )
                      }
                    >
                      Discuss in Chat
                    </ActionBtn>
                  )}
                  {!item.researchId.startsWith("bio-res-sample-") && (
                    <ActionBtn
                      xs
                      disabled={busy}
                      onClick={() => void runSci("bio.delete_research_note", { researchId: item.researchId }, "Removed local note.")}
                    >
                      Delete
                    </ActionBtn>
                  )}
                </div>
              </SubtlePanel>
            ))}
          </div>
        </SectionCard>
      )}

      {subTab === "labs" && (
        <div className="space-y-4">
          <div className="grid grid-cols-1 gap-4 lg:grid-cols-2">
            <SectionCard
              title="Scan Before Sharing (IP X-Ray)"
              subtitle="Scrubs metadata and checks secrets, personal info, private terms, and local corpus overlap on this device."
              icon={<Upload className="h-4 w-4 shrink-0 text-sec" />}
            >
              <div className="flex flex-wrap gap-2">
                <ActionBtn
                  primary
                  disabled={busy}
                  onClick={async () => {
                    const picked = await pickLocalFile("Choose file to scan for Molecule Lab");
                    if (!picked) return;
                    const name = picked.split(/[\\/]/).pop() || "artifact.txt";
                    await stageUpload({ fileName: name, sourcePath: picked });
                  }}
                >
                  Choose File…
                </ActionBtn>
                <ActionBtn onClick={() => setShowInline((v) => !v)}>
                  {showInline ? "Cancel Paste" : "Paste Text"}
                </ActionBtn>
              </div>
              <input
                className="cloak-input w-full text-[12px]"
                placeholder="Private terms / codenames (comma-separated, e.g. CMPD-409)"
                value={privateTerms}
                onChange={(e) => {
                  setPrivateTerms(e.target.value);
                  clearStaged();
                  clearResearch();
                }}
              />
              {showInline && (
                <SubtlePanel className="space-y-2">
                  <div className="flex flex-wrap gap-2">
                    <input
                      className="cloak-input min-w-0 flex-1 text-[12px]"
                      value={inlineName}
                      onChange={(e) => {
                        setInlineName(e.target.value);
                        clearStaged();
                      }}
                    />
                    <ActionBtn
                      primary
                      disabled={busy || !inlineText.trim()}
                      onClick={() => void stageUpload({ fileName: inlineName.trim() || "assay-note.md", inlineContent: inlineText })}
                    >
                      Check Text
                    </ActionBtn>
                  </div>
                  <textarea
                    rows={4}
                    className="cloak-input w-full font-mono-cloak text-[11.5px]"
                    placeholder="Paste draft report or bibliography to scan locally…"
                    value={inlineText}
                    onChange={(e) => {
                      setInlineText(e.target.value);
                      clearStaged();
                    }}
                  />
                </SubtlePanel>
              )}
              {staged && (
                <SubtlePanel className="space-y-2">
                  <div className="flex flex-wrap items-center justify-between gap-2 text-[12px]">
                    <span className="font-semibold truncate">{singleLine(staged.fileName, "file")}</span>
                    <span className={`font-medium ${staged.readyForReview ? "text-ok" : "text-err"}`}>
                      {staged.readyForReview ? "Clear" : "Blocked"} · {formatBytes(staged.sizeBytes)}
                    </span>
                  </div>
                  <MetricStrip
                    items={[
                      {
                        label: "Secrets",
                        value: staged.disclosure?.leakScan?.secretCount ?? 0,
                        tone: (staged.disclosure?.leakScan?.secretCount ?? 0) > 0 ? "err" : "ok",
                      },
                      {
                        label: "PII",
                        value: staged.disclosure?.leakScan?.piiCount ?? 0,
                        tone: (staged.disclosure?.leakScan?.piiCount ?? 0) > 0 ? "err" : "ok",
                      },
                      {
                        label: "Private Hits",
                        value: staged.disclosure?.leakScan?.privateTermHits.length ?? 0,
                        tone: (staged.disclosure?.leakScan?.privateTermHits.length ?? 0) > 0 ? "err" : "ok",
                      },
                      {
                        label: "Meta Stripped",
                        value: staged.disclosure?.metadataScrubbed?.removedFields.length ?? 0,
                      },
                    ]}
                  />
                  {(() => {
                    const scan = staged.disclosure?.leakScan;
                    const hits = [
                      ...(scan?.findings ?? []),
                      ...(scan?.privateTermHits ?? []).map((t) => `Private term matched: ${t}`),
                      ...(scan?.corpusOverlapHits ?? []).map((h) => `Local corpus overlap: ${formatCorpusHit(h)}`),
                    ];
                    return hits.length > 0 ? (
                      <AlertBanner tone="err" title="Blocked findings">
                        <ul className="list-disc pl-4 text-[11.5px]">
                          {hits.map((h, i) => <li key={i}>{h}</li>)}
                        </ul>
                      </AlertBanner>
                    ) : null;
                  })()}
                  {airlockBlock?.kind && (
                    <AlertBanner
                      tone="warn"
                      title="Cannot prepare upload yet"
                      actions={
                        airlockBlock.kind === "readOnlyLab" && firstLocalLab ? (
                          <ActionBtn
                            xs
                            onClick={() => selectLab(firstLocalLab.labId)}
                          >
                            Switch to Local Room
                          </ActionBtn>
                        ) : airlockBlock.kind === "envelope" ? (
                          <ActionBtn xs onClick={() => setStageVisibility("localConfidential")}>
                            Use Local Confidential
                          </ActionBtn>
                        ) : undefined
                      }
                    >
                      <p>{airlockBlock.message}</p>
                    </AlertBanner>
                  )}
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <select
                      aria-label="Upload visibility"
                      className="cloak-input py-1 text-[12px]"
                      value={stageVisibility}
                      onChange={(e) => setStageVisibility(e.target.value)}
                    >
                      <option value="localConfidential">Local Confidential</option>
                      <option value="privateEncryptedLocally">Private (Encrypted · Molecule Key Service)</option>
                      <option value="public">Public</option>
                    </select>
                    <ActionBtn
                      primary
                      disabled={busy || Boolean(airlockBlock?.kind)}
                      onClick={() =>
                        void runSci(
                          "molecule.propose_upload",
                          {
                            labId: activeLab?.labId ?? selectedLabId,
                            stageId: staged.stageId,
                            visibility: stageVisibility,
                          },
                          "Prepared upload — approve in Pending Approval above.",
                        ).then((r) => {
                          if (r) clearStaged();
                        })
                      }
                    >
                      Prepare for Lab
                    </ActionBtn>
                  </div>
                </SubtlePanel>
              )}
            </SectionCard>

            <SectionCard
              title="Molecule Lab Room"
              icon={<IntegrationLogo id="molecule" className="h-4 w-4 shrink-0" />}
              actions={
                <ActionBtn onClick={() => setShowNewLab((v) => !v)}>
                  <FolderPlus className="h-3.5 w-3.5" />
                  {showNewLab ? "Cancel" : "New Local Room"}
                </ActionBtn>
              }
            >
              <select
                aria-label="Select Molecule Lab"
                className="cloak-input w-full py-1 text-[12px]"
                value={activeLab?.labId ?? selectedLabId}
                onChange={(e) => selectLab(e.target.value)}
              >
                {labs.map((l) => (
                  <option key={l.labId} value={l.labId}>{singleLine(l.name, l.labId)}</option>
                ))}
              </select>
              {showNewLab && (
                <SubtlePanel className="space-y-2">
                  <input
                    className="cloak-input w-full text-[12px]"
                    placeholder="Local room name…"
                    value={newLabName}
                    onChange={(e) => setNewLabName(e.target.value)}
                  />
                  <div className="flex flex-wrap gap-2">
                    <input
                      className="cloak-input min-w-0 flex-1 text-[12px]"
                      placeholder="Short summary (optional)"
                      value={newLabSummary}
                      onChange={(e) => setNewLabSummary(e.target.value)}
                    />
                    <ActionBtn
                      primary
                      disabled={busy || !newLabName.trim()}
                      onClick={() =>
                        void runOp(
                          () =>
                            cloakIpc.scienceAction<MoleculeLabDto>("molecule.create_local_lab", {
                              name: newLabName.trim(),
                              summary: newLabSummary.trim(),
                            }),
                          (c) => `Created local confidential room ${c.name}.`,
                        ).then((c) => {
                          if (c) {
                            setNewLabName("");
                            setNewLabSummary("");
                            setShowNewLab(false);
                            selectLab(c.labId);
                            void refreshAll({ preferredLab: c.labId });
                          }
                        })
                      }
                    >
                      Create Room
                    </ActionBtn>
                  </div>
                </SubtlePanel>
              )}
              <AlertBanner tone="warn" title="Honest non-ZK disclosure">
                <p>
                  Private files are encrypted locally with access for Contributors, Owner, and
                  Molecule&apos;s key service (not zero-knowledge). Unknown files remain Local Confidential.
                </p>
              </AlertBanner>
              {isLocalWritable && (
                <div className="flex flex-wrap items-center gap-2">
                  <input
                    className="cloak-input min-w-0 flex-1 text-[12px]"
                    placeholder="Add member handle or wallet…"
                    value={roleMember}
                    onChange={(e) => setRoleMember(e.target.value)}
                  />
                  <select
                    aria-label="Member role"
                    className="cloak-input py-1 text-[12px]"
                    value={roleTarget}
                    onChange={(e) => setRoleTarget(e.target.value)}
                  >
                    <option value="contributor">Contributor</option>
                    <option value="viewer">Viewer</option>
                    <option value="agentContributor">Agent Contributor</option>
                  </select>
                  <ActionBtn
                    disabled={busy || !roleMember.trim()}
                    onClick={() =>
                      void runSci(
                        "molecule.propose_role_change",
                        { labId: activeLab?.labId ?? selectedLabId, memberId: roleMember.trim(), role: roleTarget },
                        "Prepared role request — approve above.",
                      ).then((r) => {
                        if (r) setRoleMember("");
                      })
                    }
                  >
                    Propose Role
                  </ActionBtn>
                </div>
              )}
              {labRoles.length > 0 && (
                <p className="text-[11.5px] text-sec">
                  Members: {labRoles.map((r) => `${r.memberId} (${humanizeToken(r.role)})`).join(" · ")}
                </p>
              )}
              <input
                type="search"
                className="cloak-input w-full text-[12px]"
                placeholder="Filter lab files…"
                value={labFilesQuery}
                onChange={(e) => setLabFilesQuery(e.target.value)}
              />
              <div className="space-y-2 max-h-72 overflow-y-auto pr-1">
                {filteredFiles.length === 0 ? (
                  <p className="text-[12px] text-sec">No files in this Molecule Lab yet.</p>
                ) : (
                  filteredFiles.map((f) => {
                    const prov = labProv.find((p) => p.fileId === f.fileId);
                    const isOpen = expandedFileId === f.fileId;
                    return (
                      <SubtlePanel key={f.fileId} className="space-y-1 text-[12px] [overflow-wrap:anywhere]">
                        <div className="flex flex-wrap items-center justify-between gap-2">
                          <span dir="ltr" className="font-medium font-mono-cloak">{singleLine(f.path, f.fileId)}</span>
                          <span className="text-[11px] text-sec">v{f.version} · {f.agentContributionBadge || "Human Author"}</span>
                        </div>
                        <p className={`text-[11px] ${f.encryptedLocally ? "text-sec" : "text-warn"}`}>{f.encryptionLabel}</p>
                        <div className="flex flex-wrap items-center justify-between gap-2 text-[11px] text-sec">
                          <span>{formatBytes(f.sizeBytes)} · SHA {shortMiddle(f.contentSha256, 8, 6)}</span>
                          {prov && prov.revisions.length > 0 && (
                            <button
                              type="button"
                              onClick={() => setExpandedFileId(isOpen ? null : f.fileId)}
                              className="text-info hover:underline cursor-pointer"
                            >
                              {isOpen ? "Hide history" : `History (${prov.revisions.length})`}
                            </button>
                          )}
                        </div>
                        {isOpen && prov && (
                          <div className="space-y-0.5 border-t border-hairline pt-1.5 font-mono-cloak text-[11px] text-sec">
                            {prov.revisions.map((rev) => (
                              <p key={`${rev.version}:${rev.contentSha256}`}>
                                v{rev.version} · {rev.authorIdentity} · {shortMiddle(rev.contentSha256, 8, 6)}
                              </p>
                            ))}
                          </div>
                        )}
                      </SubtlePanel>
                    );
                  })
                )}
              </div>
            </SectionCard>
          </div>
          <AlertBanner tone="warn" title={snap?.rightsInterpretation ?? RIGHTS_NOT_COMPUTED}>
            <p>Holding a LabNFT or IP Token does not establish legal patent ownership.</p>
          </AlertBanner>
        </div>
      )}

      {subTab === "funding" && (
        <div className="space-y-4">
          <SectionCard
            title="Bio Launchpad Watchlist"
            subtitle="Track Bio Protocol projects offline with no account or wallet. Onchain participation opens once verified."
            actions={<ActionBtn onClick={onOpenFunds}>Open Private Funds</ActionBtn>}
          >
            <input
              type="search"
              className="cloak-input w-full text-[12px]"
              placeholder="Filter Bio Launchpad listings…"
              value={fundingQuery}
              onChange={(e) => setFundingQuery(e.target.value)}
            />
            <div className="divide-y divide-hairline max-h-72 overflow-y-auto pr-1">
              {filteredLaunches.map((item) => (
                <div key={item.launchId} className="flex flex-wrap items-center justify-between gap-2 py-2 text-[12px]">
                  <div className="min-w-0 flex-1 [overflow-wrap:anywhere]">
                    <p className="font-semibold">{singleLine(item.name, item.launchId)}</p>
                    <p className="text-[11.5px] text-sec">{item.thesisSummary} · {item.fundingStatus}</p>
                  </div>
                  <div className="flex items-center gap-2">
                    <OutsideLink href={item.browserUrl} label="Bio" />
                    <ActionBtn
                      xs
                      disabled={busy}
                      onClick={() => void runSci("bio.toggle_launch_watchlist", { launchId: item.launchId })}
                    >
                      {item.watched ? "Watching" : "Watch"}
                    </ActionBtn>
                  </div>
                </div>
              ))}
            </div>
          </SectionCard>

          <SectionCard
            title="Molecule IP & Tokenization"
            subtitle="Onchain lab records are inspected strictly separately from legal patent rights."
          >
            <div className="space-y-2">
              {(snap?.tokenization ?? []).map((t) => (
                <SubtlePanel key={t.targetId} className="space-y-1.5 text-[12px]">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <p className="font-semibold">{t.title}</p>
                    <span className="text-[11px] text-sec">
                      {t.onchainState.contractName} · {t.onchainState.chainName}
                    </span>
                  </div>
                  <p className="text-[11.5px] text-sec">{t.onchainState.observedSummary}</p>
                  <p className="font-semibold text-warn">{t.legalRights.rightsInterpretation}</p>
                  <p className="text-[11.5px] text-sec">{t.legalRights.ownershipWarning}</p>
                  <OutsideLink href={t.legalRights.browserHandoffUrl} label="Review legal terms on Molecule" />
                </SubtlePanel>
              ))}
            </div>
            <Disclosure
              title="Compiled Contract Registry"
              subtitle={`${liveCount} of ${contracts.length} verified live · rest documented or observed in source`}
              open={showContracts}
              onToggle={() => setShowContracts((v) => !v)}
            >
              <div className="divide-y divide-hairline max-h-56 overflow-y-auto text-[11.5px]">
                {contracts.map((c) => (
                  <div key={`${c.chainId}:${c.address}`} className="flex flex-wrap items-center justify-between gap-2 py-1.5">
                    <span className="font-medium">{c.name}</span>
                    <span dir="ltr" className="font-mono-cloak text-sec">{shortMiddle(c.address, 8, 6)} · Chain {c.chainId}</span>
                  </div>
                ))}
              </div>
            </Disclosure>
          </SectionCard>
        </div>
      )}

      {subTab === "notebooks" && (
        <SectionCard
          title="marimo Scientific Notebooks"
          subtitle={nbSnap?.sandboxHonestyNotice ?? "Reactive local Python notebooks with internet off by default."}
        >
          <div className="flex flex-wrap gap-1.5">
            {SCIENCE_TEMPLATES.map((tpl) => (
              <ActionBtn
                key={tpl.id}
                xs
                disabled={busy}
                onClick={() => void runNb("notebooks.create_from_template", { templateId: tpl.id }, `Created ${tpl.title}.`)}
              >
                + {tpl.title}
              </ActionBtn>
            ))}
          </div>
          {(nbSnap?.notebooks ?? []).length === 0 ? (
            <p className="text-[12px] text-sec">
              Create a Bio template above to inspect cells, review agent diffs, and stage to Molecule Labs.
            </p>
          ) : (
            <div className="space-y-3">
              <div className="flex flex-wrap items-center gap-2">
                <select
                  aria-label="Select notebook"
                  className="cloak-input min-w-0 flex-1 py-1 text-[12px]"
                  value={activeNb?.documentId ?? ""}
                  onChange={(e) => setSelectedNbId(e.target.value)}
                >
                  {(nbSnap?.notebooks ?? []).map((n) => (
                    <option key={n.documentId} value={n.documentId}>
                      {singleLine(n.title, n.documentId)} ({plural(n.cells.length, "cell", "cells")})
                    </option>
                  ))}
                </select>
                {activeNb?.sourcePath && (
                  <ActionBtn
                    primary
                    disabled={busy}
                    onClick={() =>
                      void stageUpload({
                        fileName: activeNb.sourcePath!.split(/[\\/]/).pop() || `${activeNb.documentId}.py`,
                        sourcePath: activeNb.sourcePath!,
                      }).then((ok) => {
                        if (ok) setSubTab("labs");
                      })
                    }
                  >
                    Check in Molecule Airlock
                  </ActionBtn>
                )}
              </div>
              {activeNb && (() => {
                const pending = activeNb.proposedEdits.filter((p) => !p.committed);
                return (
                  <div className="space-y-2.5">
                    {pending.length > 0 && (
                      <SubtlePanel className="space-y-2">
                        <div className="flex flex-wrap items-center justify-between gap-2">
                          <span className="text-[12px] font-semibold">Suggested Agent Edits ({pending.length})</span>
                          <div className="flex gap-1.5">
                            <ActionBtn
                              primary
                              xs
                              disabled={busy}
                              onClick={() =>
                                void runNb(
                                  "notebooks.commit_all_edits",
                                  { documentId: activeNb.documentId },
                                  "Applied all edits.",
                                )
                              }
                            >
                              Approve All
                            </ActionBtn>
                            <ActionBtn
                              xs
                              disabled={busy}
                              onClick={() =>
                                void runNb(
                                  "notebooks.dismiss_all_edits",
                                  { documentId: activeNb.documentId },
                                  "Dismissed all edits.",
                                )
                              }
                            >
                              Dismiss All
                            </ActionBtn>
                          </div>
                        </div>
                        <div className="space-y-2 max-h-60 overflow-y-auto pr-1">
                          {pending.map((prop) => (
                            <div key={prop.proposalId} className="space-y-1 rounded border border-hairline bg-card p-2 text-[11.5px]">
                              <div className="flex flex-wrap items-center justify-between gap-2">
                                <span className="font-medium">{prop.cellId} · by {prop.proposedBy}</span>
                                <div className="flex gap-1.5">
                                  <ActionBtn
                                    primary
                                    xs
                                    disabled={busy}
                                    onClick={() =>
                                      void runNb(
                                        "notebooks.commit_edit",
                                        { documentId: activeNb.documentId, proposalId: prop.proposalId },
                                        "Applied suggested edit.",
                                      )
                                    }
                                  >
                                    Approve
                                  </ActionBtn>
                                  <ActionBtn
                                    xs
                                    disabled={busy}
                                    onClick={() =>
                                      void runNb(
                                        "notebooks.dismiss_edit",
                                        { documentId: activeNb.documentId, proposalId: prop.proposalId },
                                        "Dismissed edit.",
                                      )
                                    }
                                  >
                                    Dismiss
                                  </ActionBtn>
                                </div>
                              </div>
                              <p className="text-sec">{prop.rationale}</p>
                              <pre className="max-h-28 overflow-auto rounded bg-subtle p-1.5 font-mono-cloak text-[11px]">
                                {prop.proposedCode}
                              </pre>
                            </div>
                          ))}
                        </div>
                      </SubtlePanel>
                    )}
                    <div className="flex flex-wrap gap-1.5">
                      {EXPORT_FORMATS.map((fmt) => (
                        <ActionBtn
                          key={fmt}
                          xs
                          disabled={busy}
                          onClick={() =>
                            void runOp(
                              () =>
                                cloakIpc.notebooksAction<{ outputPath: string }>("notebooks.export", {
                                  documentId: activeNb.documentId,
                                  format: fmt,
                                }),
                              (o) => `Exported ${fmt} to ${o.outputPath}.`,
                            )
                          }
                        >
                          Export {fmt}
                        </ActionBtn>
                      ))}
                    </div>
                    <div className="space-y-1.5 max-h-64 overflow-y-auto pr-1">
                      {activeNb.cells.map((cell) => (
                        <SubtlePanel key={cell.cellId} className="space-y-1">
                          <p className="font-mono-cloak text-[11px] font-semibold text-sec">
                            {cell.name} ({cell.cellType})
                          </p>
                          <pre className="max-h-36 overflow-auto whitespace-pre-wrap break-words font-mono-cloak text-[11px]">
                            {cell.code}
                          </pre>
                        </SubtlePanel>
                      ))}
                    </div>
                  </div>
                );
              })()}
            </div>
          )}
        </SectionCard>
      )}

      <SectionCard>
        <Disclosure
          title={`Setup, Isolated Keys (${snap?.identities.length ?? 0}) & Activity (${snap?.operations.length ?? 0})`}
          open={showGov}
          onToggle={() => setShowGov((v) => !v)}
        >
          <div className="space-y-3 pt-2">
            <div className="divide-y divide-hairline text-[12px]">
              {(snap?.identities ?? []).map((ident) => (
                <div key={ident.kind} className="flex flex-wrap items-center justify-between gap-2 py-2">
                  <div className="min-w-0 flex-1">
                    <p className="font-medium">{ident.label}</p>
                    <p className="text-[11px] text-sec">
                      {ident.configured ? ident.configuredHint || "Saved locally (owner-only 0600)" : "Optional — not needed offline"}
                    </p>
                  </div>
                  <div className="flex flex-wrap items-center gap-1.5">
                    {ident.kind === "cloakWallet" ? (
                      <ActionBtn xs onClick={onOpenFunds}>Open Funds</ActionBtn>
                    ) : ident.configurableInGui ? (
                      <>
                        <ActionBtn
                          xs
                          onClick={() => {
                            setEditingIdent(editingIdent === ident.kind ? null : ident.kind);
                            setIdentSecret("");
                          }}
                        >
                          {ident.configured ? "Edit…" : "Set…"}
                        </ActionBtn>
                        {ident.configured && (
                          <ActionBtn
                            xs
                            disabled={busy}
                            onClick={() => void runSci("science.clear_identity", { kind: ident.kind }, `Cleared ${ident.label}.`)}
                          >
                            Clear
                          </ActionBtn>
                        )}
                      </>
                    ) : (
                      <span className="text-[11px] text-sec">{ident.configured ? "Ready" : "Optional"}</span>
                    )}
                  </div>
                  {editingIdent === ident.kind && (
                    <div className="flex w-full flex-wrap gap-2 pt-1">
                      <input
                        type="password"
                        className="cloak-input min-w-0 flex-1 text-[12px]"
                        placeholder="Paste isolated key or token (never returned to MCP)…"
                        value={identSecret}
                        onChange={(e) => setIdentSecret(e.target.value)}
                      />
                      <ActionBtn
                        primary
                        xs
                        disabled={busy || !identSecret.trim()}
                        onClick={() =>
                          void runSci(
                            "science.configure_identity",
                            { kind: ident.kind, secret: identSecret.trim() },
                            `Saved isolated credential for ${ident.label}.`,
                          ).then((r) => {
                            if (r) {
                              setIdentSecret("");
                              setEditingIdent(null);
                            }
                          })
                        }
                      >
                        Save Locally
                      </ActionBtn>
                    </div>
                  )}
                </div>
              ))}
            </div>
            {(snap?.operations ?? []).length > 0 && (
              <div className="divide-y divide-hairline max-h-60 overflow-y-auto border-t border-hairline pt-2">
                {(snap?.operations ?? []).map(renderOpRow)}
              </div>
            )}
          </div>
        </Disclosure>
      </SectionCard>
    </div>
  );
}
