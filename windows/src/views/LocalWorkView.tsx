import { useCallback, useEffect, useRef, useState } from "react";
import { AlertTriangle, Briefcase, CheckCircle2, Copy, Download, ExternalLink, FileCheck2, MessageSquare, RefreshCw, Scale, ShieldAlert, ShieldCheck, Sparkles, Wallet, XCircle } from "lucide-react";
import { cloakIpc, pickLocalFile } from "../lib/ipc";
import { errText } from "../lib/format";
import { platformLabel } from "../lib/platform";
import type { LocalWorkTab } from "../lib/navigation";
import {
  formatMicroUsd, parseUsdToMicro, type AppStateSnapshot, type Phase3RuntimeStatusDto, type TaskmarketActionPolicy,
  type TaskmarketActionQueueDto, type TaskmarketIsolatedWorkspaceDto, type TaskmarketLegalStatusDto,
  type TaskmarketModelRecommendationDto, type TaskmarketOpKind, type TaskmarketOpPhase,
  type TaskmarketOperationDto, type TaskmarketOutcomeTrack, type TaskmarketPlaybookEntryDto,
  type TaskmarketRichTaskDetailDto, type TaskmarketRichTaskSummaryDto, type TaskmarketSnapshotDto,
  type TaskmarketSubmissionListDto, type TaskmarketSubmissionManifestDto, type TaskmarketWalletBalanceDto,
} from "../types/cloak";
import { Modal, StatusPill } from "../components/Controls";
import { AlertBanner, SectionCard, SubtlePanel, ToggleRow } from "../components/primitives";

const CHAINS = [
  [84532, "Base Sepolia (84532 · Test default)"],
  [8453, "Base (8453)"],
  [4217, "Tempo (4217 · OUSD MPP)"],
  [42431, "Tempo Moderato (42431 · Test MPP)"],
] as const;
const CHAIN_NAME: Record<number, string> = { 84532: "Base Sepolia", 8453: "Base", 4217: "Tempo", 42431: "Tempo Moderato" };
const ARTIFACT_ROLES = ["final", "attachment", "preview", "source"] as const;
const TERMS_PRESETS = ["standard", "fast", "flexible"] as const;
const OUTCOME_TONE: Record<TaskmarketOutcomeTrack, "green" | "amber" | "red" | "blue" | "neutral"> = { confirmed: "green", pending: "blue", uncertain: "amber", failed: "red", notStarted: "neutral", notApplicable: "neutral" };
const POLICY_TONE: Record<TaskmarketActionPolicy, "green" | "amber" | "red" | "blue" | "neutral"> = { allowed: "green", ask: "amber", ownerOnly: "blue", unsupported: "red" };
const FINANCIAL_OPS = new Set<TaskmarketOpKind>([
  "createTask", "claimTask", "submitWork", "acceptSubmission", "acceptSubmissions",
  "settleTask", "rejectDelivery", "rejectSubmission", "cancelTask", "refundExpired",
  "requesterTimeout", "rateTask", "setWithdrawalAddress", "withdraw",
]);
const RECOVERABLE_PHASES = new Set<TaskmarketOpPhase>(["challengeRequested", "paymentSigned", "dispatched", "reconciling"]);
const CANCELABLE_PHASES = new Set<TaskmarketOpPhase>(["prepared", "approved", "failed", "challengeRequested"]);
const RECONCILE_MSG = "The payment may have completed. Cloak is checking this action before trying again.";
const INIT_PB = { taskId: "", cat: "coding", model: "inkling-mini-ora-2.6bpw", adapter: "", rewardUsd: "2.00", bonusUsd: "0.00", cloudUsd: "0.00", feesUsd: "0.05", rating: "90", secs: "300", accepted: true, notes: "" };
const fmtEth = (wei: string) => { const n = Number(wei); return Number.isFinite(n) ? (n / 1e18).toFixed(4) : "0.0000"; };
const fmtSignedUsd = (micro: number) => `${micro < 0 ? "-" : ""}${formatMicroUsd(Math.abs(micro))}`;
const fmtRem = (secs: number | null) => {
  if (secs === null) return "No expiry";
  if (secs <= 0) return "Expired";
  const d = Math.floor(secs / 86400), h = Math.floor((secs % 86400) / 3600), m = Math.floor((secs % 3600) / 60);
  return d > 0 ? `${d}d ${h}h left` : h > 0 ? `${h}h ${m}m left` : `${Math.max(1, m)}m left`;
};
const extractRecoveryCode = (resp: unknown): string | null => {
  if (!resp || typeof resp !== "object") return null;
  const r = resp as Record<string, unknown>;
  const code = r.accountRecoveryCode ?? r.recoveryCode;
  return typeof code === "string" && code.trim().length > 0 ? code.trim() : null;
};

export function LocalWorkView({ state, phase3Status, requestedTab, onOpenGeneral, onOpenFunds, onOpenInChat, onStartTor, onAnnounce }: {
  state: AppStateSnapshot; phase3Status: Phase3RuntimeStatusDto | null; requestedTab?: { tab: LocalWorkTab; seq: number } | null;
  onOpenGeneral: () => void; onOpenFunds: () => void; onOpenInChat: (promptSeed: string) => void; onStartTor: () => void; onAnnounce: (msg: string) => void;
}) {
  const [tab, setTab] = useState<LocalWorkTab>(requestedTab?.tab ?? "taskmarket");
  useEffect(() => { if (requestedTab) setTab(requestedTab.tab); }, [requestedTab]);
  const [snap, setSnap] = useState<TaskmarketSnapshotDto | null>(null), [busy, setBusy] = useState(false), [error, setError] = useState<string | null>(null);
  const [showImport, setShowImport] = useState(false), [importKey, setImportKey] = useState("");
  const [cliPath, setCliPath] = useState(""), [cliWalletDir, setCliWalletDir] = useState("");
  const [feeCapUsd, setFeeCapUsd] = useState("0.50"), [grantExpiry, setGrantExpiry] = useState("");
  const [pinAddr, setPinAddr] = useState(""), [pinStatus, setPinStatus] = useState<string | null>(null), [withdrawUsd, setWithdrawUsd] = useState("1.00");
  const [balance, setBalance] = useState<TaskmarketWalletBalanceDto | null>(null), [balLoading, setBalLoading] = useState(false);
  const [browseQuery, setBrowseQuery] = useState(""), [tasks, setTasks] = useState<TaskmarketRichTaskSummaryDto[]>([]), [taskRecs, setTaskRecs] = useState<Record<string, TaskmarketModelRecommendationDto>>({});
  const [briefTask, setBriefTask] = useState<TaskmarketRichTaskDetailDto | null>(null), [briefRec, setBriefRec] = useState<TaskmarketModelRecommendationDto | null>(null), [briefMatches, setBriefMatches] = useState<TaskmarketPlaybookEntryDto[]>([]);
  const [taskDesc, setTaskDesc] = useState(""), [escrowUsd, setEscrowUsd] = useState("0.25"), [feeCeilUsd, setFeeCeilUsd] = useState("0.05"), [postHours, setPostHours] = useState("24"), [postTags, setPostTags] = useState("data-cleaning, csv-normalization");
  const [postMode, setPostMode] = useState<"claim" | "bounty">("claim"), [postTermsPreset, setPostTermsPreset] = useState<(typeof TERMS_PRESETS)[number]>("standard");
  const [artTaskId, setArtTaskId] = useState(""), [artPath, setArtPath] = useState(""), [artMime, setArtMime] = useState("text/csv"), [artRole, setArtRole] = useState<(typeof ARTIFACT_ROLES)[number]>("final");
  const [artChecks, setArtChecks] = useState<Record<string, boolean>>({ nonEmptyText: true, csvNormalized: true, jsonValid: false, fileSizeBounds: true });
  const [reviewTaskInput, setReviewTaskInput] = useState(""), [subTaskId, setSubTaskId] = useState<string | null>(null), [subEscrowMicro, setSubEscrowMicro] = useState(0);
  const [subList, setSubList] = useState<TaskmarketSubmissionListDto | null>(null), [subManifest, setSubManifest] = useState<TaskmarketSubmissionManifestDto | null>(null), [reviewNote, setReviewNote] = useState("");
  const [reviewOp, setReviewOp] = useState<TaskmarketOperationDto | null>(null);
  const [legalModalOpen, setLegalModalOpen] = useState(false), [legalStatus, setLegalStatus] = useState<TaskmarketLegalStatusDto | null>(null), [legalHumanChecked, setLegalHumanChecked] = useState(false);
  const [recoveryCodeModal, setRecoveryCodeModal] = useState<{ chainId: number; code: string; address: string } | null>(null), [recoverySavedAck, setRecoverySavedAck] = useState(false);
  const [actionQueue, setActionQueue] = useState<TaskmarketActionQueueDto | null>(null);
  const [ownerVerified, setOwnerVerified] = useState(false), [confirmText, setConfirmText] = useState(""), [holdPct, setHoldPct] = useState(0);
  const holdTimerRef = useRef<number | null>(null);
  const ownerVerifiedRef = useRef(false);
  const [pb, setPb] = useState(INIT_PB), [lastExport, setLastExport] = useState<{ outputPath: string; exportedCount: number } | null>(null);

  const syncSnap = useCallback((s: TaskmarketSnapshotDto) => {
    setSnap(s); setCliPath(s.config.bundledCliPath ?? ""); setCliWalletDir(s.config.bundledCliWalletDir ?? "");
    setFeeCapUsd((s.config.grant.rollingFeeAllowanceMicroUsd / 1_000_000).toFixed(2)); setGrantExpiry(s.config.grant.expiresAt ?? "");
    // Bug 31.5: Always reset pinAddr on chain switch when the active chain has no pin!
    const pin = s.config.withdrawalPins[String(s.config.chainId)];
    setPinAddr(pin ? pin.pinnedAddress : "");
  }, []);
  const refresh = useCallback(async () => {
    try { syncSnap(await cloakIpc.taskmarketAction<TaskmarketSnapshotDto>("snapshot")); setError(null); } catch (e) { setError(errText(e)); }
  }, [syncSnap]);
  const refreshBalance = useCallback(async (addr?: string | null, chainId?: number) => {
    if (!addr) return setBalance(null);
    setBalLoading(true);
    try { setBalance(await cloakIpc.taskmarketAction<TaskmarketWalletBalanceDto>("wallet_balance", { chainId, walletAddress: addr })); }
    catch (e) { setBalance({ chainId: chainId ?? 84532, walletAddress: addr, nativeSymbol: "ETH", nativeWei: "0", stableSymbol: chainId === 4217 || chainId === 42431 ? "OUSD" : "USDC", stableMicroUsd: 0, rpcError: errText(e) }); }
    finally { setBalLoading(false); }
  }, []);
  useEffect(() => { if (tab === "taskmarket") void refresh(); }, [tab, state.securityProfile, phase3Status?.torState, refresh]);
  useEffect(() => {
    const addr = snap?.walletStatus?.walletAddress ?? snap?.config.wallet.walletAddress;
    if (tab === "taskmarket" && snap?.networkGate.allowed && addr) void refreshBalance(addr, snap.config.chainId);
  }, [tab, snap?.networkGate.allowed, snap?.walletStatus?.walletAddress, snap?.config.wallet.walletAddress, snap?.config.chainId, refreshBalance]);
  useEffect(() => { setOwnerVerified(false); ownerVerifiedRef.current = false; setConfirmText(""); setHoldPct(0); }, [reviewOp?.opId]);
  useEffect(() => () => { if (holdTimerRef.current !== null) window.clearInterval(holdTimerRef.current); }, []);

  const act = async <T,>(action: string, params: Record<string, unknown> = {}, notice?: string): Promise<T | null> => {
    setBusy(true); setError(null);
    try {
      const res = await cloakIpc.taskmarketAction<T>(action, params);
      if (action === "update_config" || action === "update_grant" || action === "snapshot" || action === "reset_corrupt_spend_ledger") syncSnap(res as TaskmarketSnapshotDto);
      else await refresh();
      if (notice) onAnnounce(notice);
      return res;
    } catch (e) { setError(errText(e)); return null; } finally { setBusy(false); }
  };
  const prepareAndReview = async (params: Record<string, unknown>, notice?: string) => { const op = await act<TaskmarketOperationDto>("prepare_op", params, notice); if (op) setReviewOp(op); };
  const handleBrowse = async () => {
    const r = await act<{ tasks?: TaskmarketRichTaskSummaryDto[] }>("browse_tasks", { filter: { chainId: snap?.config.chainId, q: browseQuery.trim() || undefined } });
    if (!r) return;
    const list = Array.isArray(r.tasks) ? r.tasks : [];
    setTasks(list);
    const recs = await Promise.all(list.slice(0, 12).map(async (t) => {
      try { return [t.id, await cloakIpc.taskmarketAction<TaskmarketModelRecommendationDto>("recommend_model", { rawTask: { ...t, description: t.descriptionPreview } })] as const; } catch { return null; }
    }));
    setTaskRecs(Object.fromEntries(recs.filter((x): x is readonly [string, TaskmarketModelRecommendationDto] => Boolean(x))));
  };
  // Bug 31.3: Surface real get_task failure instead of fabricating a fake detail object!
  const handleInspectBrief = async (summary: TaskmarketRichTaskSummaryDto) => {
    setBusy(true); setError(null);
    try {
      const detail = await cloakIpc.taskmarketAction<TaskmarketRichTaskDetailDto>("get_task", { taskId: summary.id });
      setBriefTask(detail);
      const [rec, mp] = await Promise.all([
        cloakIpc.taskmarketAction<TaskmarketModelRecommendationDto>("recommend_model", { task: detail }).catch(() => null),
        cloakIpc.taskmarketAction<{ matches: TaskmarketPlaybookEntryDto[] }>("match_playbook", { category: detail.category ?? "docs-writing", tags: detail.tags, limit: 3 }).catch(() => ({ matches: [] })),
      ]);
      setBriefRec(rec); setBriefMatches(mp.matches ?? []);
    } catch (e) { setError(`Failed to load task brief for ${summary.id}: ${errText(e)}`); } finally { setBusy(false); }
  };
  const handleWorkInChat = async (task: TaskmarketRichTaskSummaryDto | TaskmarketRichTaskDetailDto) => {
    const ws = await act<TaskmarketIsolatedWorkspaceDto>("create_isolated_workspace", "description" in task ? { task } : { rawTask: { ...task, description: task.descriptionPreview } });
    if (!ws) return;
    setBriefTask(null); onAnnounce(`Isolated workspace ready: ${ws.workspacePath}`); onOpenInChat(ws.promptSeed);
  };
  // Bug 31.4 & Bug 5/7: Require explicit Task ID (no "task-1" default), valid role enum, camelCase TaskCheckSpec!
  const handleStage = async () => {
    if (!artTaskId.trim()) return setError("Enter a Task ID before staging an artifact.");
    if (!artPath.trim()) return setError("Pick or enter a local file path first.");
    const checks: unknown[] = [
      ...(artChecks.nonEmptyText ? [{ kind: "nonEmptyText" }] : []),
      ...(artChecks.csvNormalized ? [{ kind: "csvNormalized", expectedHeaders: [], minRows: 1, maxRows: null }] : []),
      ...(artChecks.jsonValid ? [{ kind: "jsonValid" }] : []),
      ...(artChecks.fileSizeBounds ? [{ kind: "fileSizeBounds", minBytes: 1, maxBytes: 10_485_760 }] : []),
    ];
    await act("stage_and_check_artifact", {
      taskId: artTaskId.trim(),
      sourcePath: artPath.trim(),
      fileName: artPath.split(/[\\/]/).pop() || "artifact.txt",
      mimeType: artMime,
      role: artRole,
      checks,
    }, "Artifact staged and checked locally");
  };
  const startHoldConfirm = () => {
    if (ownerVerifiedRef.current || holdTimerRef.current !== null) return;
    const t0 = Date.now();
    holdTimerRef.current = window.setInterval(() => {
      const pct = Math.min(100, Math.round(((Date.now() - t0) / 800) * 100));
      setHoldPct(pct);
      if (pct >= 100) {
        if (holdTimerRef.current !== null) window.clearInterval(holdTimerRef.current);
        holdTimerRef.current = null;
        ownerVerifiedRef.current = true;
        setOwnerVerified(true);
      }
    }, 40);
  };
  const stopHoldConfirm = () => {
    if (holdTimerRef.current !== null) { window.clearInterval(holdTimerRef.current); holdTimerRef.current = null; }
    if (!ownerVerifiedRef.current) setHoldPct(0);
  };
  const handleImportWallet = async () => {
    const raw = importKey.trim();
    if (!raw) return setError("Enter a private key hex string to import into the vault.");
    setImportKey(""); setShowImport(false);
    await act("import_wallet", { privateKeyHex: raw }, "Dedicated wallet imported & sealed in vault");
  };
  const openLegalReview = async () => {
    setLegalHumanChecked(false);
    setLegalModalOpen(true);
    const st = await act<TaskmarketLegalStatusDto>("legal_status", {});
    if (st) setLegalStatus(st);
  };
  const handleAcceptLegal = async () => {
    if (!legalHumanChecked) return;
    const res = await act<TaskmarketLegalStatusDto>("legal_accept", { confirmedByHuman: true }, "Accepted Taskmarket legal terms & sealed receipt");
    if (res) { setLegalStatus(res); setLegalModalOpen(false); }
  };
  const inspectManifest = async (taskId: string, submissionId: string) => {
    setBusy(true); setError(null);
    try { setSubManifest(await cloakIpc.taskmarketAction<TaskmarketSubmissionManifestDto>("get_submission_manifest", { taskId, submissionId })); }
    catch (e) { setError(errText(e)); } finally { setBusy(false); }
  };
  const openSubmissions = async (taskId: string, escrowMicro = 0) => {
    const tid = taskId.trim();
    if (!tid) return setError("Enter a task ID to review submissions.");
    setSubTaskId(tid); setSubEscrowMicro(escrowMicro); setSubList(null); setSubManifest(null); setReviewNote(""); setBusy(true); setError(null);
    try {
      const list = await cloakIpc.taskmarketAction<TaskmarketSubmissionListDto>("list_submissions", { taskId: tid });
      setSubList(list);
      const firstId = list.submissions[0]?.submissionId;
      if (firstId) setSubManifest(await cloakIpc.taskmarketAction<TaskmarketSubmissionManifestDto>("get_submission_manifest", { taskId: tid, submissionId: firstId }).catch(() => null));
    } catch (e) { setError(errText(e)); } finally { setBusy(false); }
  };
  const handlePostTask = () => {
    const rewardMicro = parseUsdToMicro(escrowUsd) ?? 0, durationSecs = Math.max(60, Math.round((Number(postHours) || 24) * 3600));
    const tags = postTags.split(",").map((s) => s.trim()).filter(Boolean);
    return prepareAndReview({
      kind: "createTask",
      body: {
        description: taskDesc.trim() || "Structured local task",
        reward: String(rewardMicro),
        duration: durationSecs,
        tags: tags.length ? tags : ["general"],
        chainId: snap?.config.chainId ?? 84532,
        mode: postMode,
        termsPreset: postTermsPreset,
      },
      escrowMicroUsd: rewardMicro,
      feeCeilingMicroUsd: parseUsdToMicro(feeCeilUsd) ?? 0,
    }, "Prepared task");
  };
  const handleApproveExec = async (exec: boolean) => {
    if (!reviewOp) return;
    if (reviewOp.phase !== "prepared" && reviewOp.phase !== "approved") return;
    const verified = ownerVerified || confirmText.trim().toUpperCase() === "CONFIRM";
    const approved = reviewOp.phase === "approved" && reviewOp.approvedByHuman
      ? reviewOp
      : await act<TaskmarketOperationDto>("approve_op", { opId: reviewOp.opId, artifactId: reviewOp.artifactId, biometricVerified: verified }, "Operation approved");
    if (!approved) return;
    setReviewOp(approved);
    if (exec) {
      const done = await act<TaskmarketOperationDto>("execute_op", { opId: approved.opId }, "Operation dispatched via vault signer");
      if (done) {
        setReviewOp(done);
        const recCode = extractRecoveryCode(done.responseJson);
        if (done.kind === "setWithdrawalAddress" && recCode) {
          const dest = (done.responseJson as Record<string, unknown>)?.withdrawalAddress;
          setRecoverySavedAck(false);
          setRecoveryCodeModal({ chainId: done.chainId, code: recCode, address: typeof dest === "string" ? dest : pinAddr });
        }
      }
    }
  };
  const handleRecordOutcome = async () => {
    if (!pb.taskId.trim() || !pb.model.trim()) return setError("Enter task ID and model ID to record an outcome.");
    const res = await act("record_outcome", {
      taskId: pb.taskId.trim(), category: pb.cat.trim() || "coding", tags: [], modelId: pb.model.trim(), adapterId: pb.adapter.trim() || null,
      accepted: pb.accepted, rating: Math.min(100, Math.max(0, Number(pb.rating) || 0)), netRewardMicroUsd: parseUsdToMicro(pb.rewardUsd) ?? 0,
      bonusMicroUsd: parseUsdToMicro(pb.bonusUsd) ?? 0, cloudSpendMicroUsd: parseUsdToMicro(pb.cloudUsd) ?? 0, feesMicroUsd: parseUsdToMicro(pb.feesUsd) ?? 0,
      computeSecs: Math.max(0, Number(pb.secs) || 0), winningNotes: pb.notes.trim(),
    }, "Outcome recorded to local playbook");
    if (res) setPb((p) => ({ ...p, taskId: "", notes: "" }));
  };

  const cfg = snap?.config, gate = snap?.networkGate, caps = snap?.capabilities, ws = snap?.walletStatus;
  const hasVaultKey = Boolean(ws?.keyStoredInVault);
  const walletAddr = ws?.walletAddress ?? cfg?.wallet.walletAddress ?? null;
  const interruptedOps = (snap?.operations ?? []).filter((o) => RECOVERABLE_PHASES.has(o.phase));
  const activePin = cfg ? cfg.withdrawalPins[String(cfg.chainId)] : undefined;
  const torRunning = phase3Status?.torState === "running" || Boolean(gate?.torSocksPort || gate?.torSocksUnixPath);
  const reviewOpExecutable = Boolean(reviewOp && (reviewOp.phase === "prepared" || reviewOp.phase === "approved"));
  const needsOwnerGate = Boolean(reviewOp && reviewOp.phase === "prepared" && cfg?.requireBiometricOnFinancialOps && FINANCIAL_OPS.has(reviewOp.kind) && !reviewOp.approvedByHuman);
  const ownerGateSatisfied = !needsOwnerGate || ownerVerified || confirmText.trim().toUpperCase() === "CONFIRM";
  const trackedTaskIds = Array.from(new Set((snap?.operations ?? []).map((o) => o.taskId).filter((t): t is string => Boolean(t))));
  const legalErrorShown = Boolean(error && /LEGAL_ACCEPTANCE_REQUIRED|legal/i.test(error));
  const spendCorrupt = Boolean(snap?.lastSpendPersistenceError || snap?.spendSnapshot?.corruption || snap?.spendSnapshot?.corruptLedgerReason);
  const tabBtn = (id: LocalWorkTab, label: string) => (
    <button type="button" role="tab" data-testid={`cloak-tm-tab-${id}`} aria-selected={tab === id} onClick={() => setTab(id)}
      className={`rounded-[6px] px-3 py-1.5 text-[12.5px] font-medium cursor-pointer ${tab === id ? "bg-cta text-cta-text" : "text-sec hover:text-ink"}`}>{label}</button>
  );

  return (
    <div className="mx-auto max-w-4xl space-y-4 pb-8">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h1 className="flex items-center gap-2 text-[19px] font-semibold tracking-tight"><Briefcase aria-hidden="true" className="h-5 w-5" />Local Work</h1>
          <p className="text-[12.5px] text-sec">Unified local earning and supervised task workflows across desktop platforms.</p>
        </div>
        <div role="tablist" aria-label="Local Work modules" className="flex items-center gap-1 rounded-[8px] border border-hairline bg-subtle p-1">
          {tabBtn("darkbloom", "Darkbloom")}
          <button type="button" disabled aria-disabled="true" className="inline-flex items-center gap-1.5 rounded-[6px] px-3 py-1.5 text-[12.5px] font-medium text-sec opacity-45 cursor-not-allowed select-none">
            Antseed <span className="rounded bg-hover px-1.5 py-0.5 text-[10px] font-semibold uppercase">Soon</span>
          </button>
          {tabBtn("taskmarket", "Taskmarket")}
        </div>
      </div>

      {tab === "darkbloom" && (
        <SectionCard title="Darkbloom Idle Earn" subtitle="Apple Silicon MLX idle compute — macOS only" badge={<StatusPill tone="amber">Apple Silicon Mac required</StatusPill>}>
          <AlertBanner tone="info" title={`Running on ${platformLabel(state.platform)}`}>
            <p>Darkbloom Idle Earn uses Apple Silicon unified memory and MLX compute, so it runs exclusively inside Regents Cloak for macOS. Switch to <strong>Taskmarket</strong> for supervised local tasks on this computer.</p>
          </AlertBanner>
          <div className="flex flex-wrap items-center gap-3 text-[12.5px]">
            <a href="https://darkbloom.dev" target="_blank" rel="noreferrer" className="cloak-btn-secondary inline-flex items-center gap-1.5">Learn about Darkbloom <ExternalLink aria-hidden="true" className="h-3.5 w-3.5" /></a>
            <button type="button" className="cloak-btn-primary" onClick={() => setTab("taskmarket")}>Open Taskmarket</button>
          </div>
        </SectionCard>
      )}

      {tab === "taskmarket" && (
        <div className="space-y-4">
          {error && (
            <AlertBanner tone="err" title="Taskmarket notice" actions={legalErrorShown ? <button type="button" data-testid="cloak-tm-open-legal-err" className="cloak-btn-primary" onClick={() => void openLegalReview()}>Review &amp; Accept Legal Terms…</button> : undefined}>
              {error}
            </AlertBanner>
          )}
          {spendCorrupt && (
            <AlertBanner tone="err" title="Spend ledger halted fail-closed" actions={<button type="button" data-testid="cloak-tm-reset-spend-ledger" className="cloak-btn-primary" disabled={busy} onClick={() => void act("reset_corrupt_spend_ledger", {}, "Spend ledger reset & fail-closed quarantine cleared")}>Acknowledge &amp; Reset Spend Ledger</button>}>
              {snap?.lastSpendPersistenceError || snap?.spendSnapshot?.corruption?.reason || snap?.spendSnapshot?.corruptLedgerReason || "Corrupt spend ledger quarantined."}
            </AlertBanner>
          )}

          {interruptedOps.length > 0 && (
            <div data-testid="cloak-tm-recovery-banner" className="space-y-2 rounded-[10px] border border-warn/50 bg-warn/10 p-3 text-[12.5px]">
              <div className="flex items-center gap-2 font-semibold text-warn"><AlertTriangle aria-hidden="true" className="h-4 w-4" />Interrupted Operation Recovery ({interruptedOps.length})</div>
              {interruptedOps.map((op) => (
                <div key={op.opId} className="space-y-1.5 rounded border border-hairline bg-card/80 p-2.5">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <div>
                      <p className="font-semibold">{op.approvalSummary}</p>
                      <p className="text-[11.5px] text-sec">{op.userMessage || RECONCILE_MSG}{op.remoteIntentId ? ` · intent ${op.remoteIntentId} (${op.remoteIntentStatus ?? "checking"})` : ""}</p>
                    </div>
                    <div className="flex gap-1.5">
                      <button type="button" data-testid={`cloak-tm-resume-${op.opId}`} className="cloak-btn-primary py-1 text-[11.5px]" disabled={busy} onClick={() => void act("retry_op", { opId: op.opId }, "Reconciled operation via GET /api/intents & frozen idempotency key")}>Resume / Reconcile</button>
                      {CANCELABLE_PHASES.has(op.phase) && <button type="button" className="cloak-btn-secondary py-1 text-[11.5px]" disabled={busy} onClick={() => void act("cancel_op", { opId: op.opId }, "Cancelled operation")}>Cancel</button>}
                    </div>
                  </div>
                  <div className="flex flex-wrap gap-1.5">
                    <StatusPill tone={OUTCOME_TONE[op.paymentOutcome]}>Payment: {op.paymentOutcome}</StatusPill><StatusPill tone={OUTCOME_TONE[op.taskActionOutcome]}>Task Action: {op.taskActionOutcome}</StatusPill>
                    <StatusPill tone={OUTCOME_TONE[op.indexingOutcome]}>Indexing: {op.indexingOutcome}</StatusPill><StatusPill tone={OUTCOME_TONE[op.refundOutcome]}>Refund: {op.refundOutcome}</StatusPill>
                  </div>
                </div>
              ))}
            </div>
          )}

          {cfg?.requireTor && (
            <AlertBanner tone="warn" title="Tor routing is enabled for Taskmarket" actions={<button type="button" data-testid="cloak-tm-disable-tor" className="cloak-btn-primary" disabled={busy} onClick={() => void act("update_config", { requireTor: false }, "Tor disabled for Taskmarket (faster direct HTTPS)")}>Disable Tor for Taskmarket (Faster)</button>}><p>Direct HTTPS is faster and avoids Tor latency. <strong>Cloud allowed</strong> remains required either way.</p></AlertBanner>
          )}

          {cfg && (
            <SectionCard title="Dedicated Taskmarket Vault Wallet" subtitle="Single-computer dedicated signer sealed in your OS vault — zero raw keys required on execute."
              badge={<div className="flex flex-wrap gap-1.5">
                {hasVaultKey ? <StatusPill tone="green">Vault-Sealed{ws?.secretBacking ? ` · ${ws.secretBacking}` : ""}</StatusPill> : <StatusPill tone="amber">Wallet not configured</StatusPill>}
                <StatusPill tone={snap?.hasLegalReceipt ? "green" : "amber"}>{snap?.hasLegalReceipt ? "Legal Accepted" : "Legal Unaccepted"}</StatusPill>
              </div>}
              actions={<button type="button" data-testid="cloak-tm-legal-btn" className="cloak-btn-secondary inline-flex items-center gap-1 py-1 text-[12px]" disabled={busy || !gate?.allowed} onClick={() => void openLegalReview()}><Scale className="h-3.5 w-3.5" />Legal Terms</button>}>
              {!hasVaultKey ? (
                <div className="space-y-2">
                  <div className="flex flex-wrap items-center gap-2">
                    <button type="button" data-testid="cloak-tm-create-wallet" className="cloak-btn-primary" disabled={busy} onClick={() => void act("create_wallet", {}, "Dedicated wallet created & sealed in vault")}>Create Dedicated Wallet</button>
                    <button type="button" data-testid="cloak-tm-toggle-import" className="cloak-btn-secondary" disabled={busy} onClick={() => setShowImport((v) => !v)}>Import Key into Vault…</button>
                  </div>
                  {showImport && <div className="flex flex-wrap gap-2 pt-1"><input type="password" data-testid="cloak-tm-import-key" className="cloak-input flex-1 font-mono-cloak text-[12px]" placeholder="0x… private key (sealed immediately, never logged)" value={importKey} onChange={(e) => setImportKey(e.target.value)} /><button type="button" data-testid="cloak-tm-import-submit" className="cloak-btn-primary" disabled={busy || !importKey.trim()} onClick={() => void handleImportWallet()}>Seal in Vault</button></div>}
                </div>
              ) : (
                <SubtlePanel className="space-y-2">
                  <div className="flex flex-wrap items-center justify-between gap-2 text-[12.5px]">
                    <div className="flex flex-wrap items-center gap-2 min-w-0">
                      <span className="font-mono-cloak text-[12px] break-all">{walletAddr}</span>
                      <button type="button" data-testid="cloak-tm-copy-wallet" className="cloak-btn-secondary inline-flex items-center gap-1 py-0.5 text-[11px]" onClick={() => { if (walletAddr) { void navigator.clipboard.writeText(walletAddr); onAnnounce("Copied wallet address"); } }}><Copy className="h-3 w-3" />Copy</button>
                    </div>
                    <div className="flex items-center gap-2">
                      <button type="button" data-testid="cloak-tm-refresh-balance" className="cloak-btn-secondary py-1 text-[12px]" disabled={balLoading || !walletAddr} onClick={() => void refreshBalance(walletAddr, cfg.chainId)}><RefreshCw aria-hidden="true" className={`h-3.5 w-3.5 ${balLoading ? "animate-spin" : ""}`} /></button>
                      <button type="button" data-testid="cloak-tm-fund-wallet" className="cloak-btn-primary py-1 text-[12px]" onClick={onOpenFunds}>Fund Wallet</button>
                    </div>
                  </div>
                  <div data-testid="cloak-tm-balance-strip" className="flex flex-wrap items-center gap-3 text-[12.5px]">
                    <span className="inline-flex items-center gap-1.5 font-semibold"><Wallet aria-hidden="true" className="h-4 w-4 text-sec" />{CHAIN_NAME[cfg.chainId] ?? `Chain ${cfg.chainId}`}</span>
                    <span className="font-mono-cloak font-semibold">{balance ? `${fmtEth(balance.nativeWei)} ${balance.nativeSymbol}` : "— ETH"}</span>
                    <span className="font-mono-cloak font-semibold">{balance ? `${formatMicroUsd(balance.stableMicroUsd)} ${balance.stableSymbol}` : (cfg.chainId === 4217 || cfg.chainId === 42431 ? "— OUSD" : "— USDC")}</span>
                    {balance?.rpcError && <StatusPill tone="amber">{balance.rpcError.slice(0, 48)}</StatusPill>}
                  </div>
                </SubtlePanel>
              )}
            </SectionCard>
          )}

          <SectionCard title="Security Profile, Tor Gate & Adapter" subtitle="Cloud allowed is required even over Tor because Taskmarket uses persistent wallet-linked external activity."
            badge={<div className="flex flex-wrap gap-1.5">
              <StatusPill tone={gate?.allowed ? "green" : "amber"}>{gate?.allowed ? "Gate open" : "Gate closed"}</StatusPill>
              <StatusPill tone={!cfg?.requireTor ? "neutral" : torRunning ? "green" : "amber"}>{!cfg?.requireTor ? "Direct HTTPS" : torRunning ? `Tor ${gate?.torSocksPort ? `:${gate.torSocksPort}` : "socket"}` : "Tor off"}</StatusPill>
              <StatusPill tone="blue">Compute: {cfg?.computePolicy === "privateCloudAllowed" ? "Private cloud" : "Local only"}</StatusPill>
            </div>}
            actions={<div className="flex gap-2">
              {state.securityProfile !== "privateCloud" && <button type="button" data-testid="cloak-tm-switch-cloud" className="cloak-btn-primary" onClick={onOpenGeneral}>Switch to Cloud allowed</button>}
              {!torRunning && cfg?.requireTor && <button type="button" data-testid="cloak-tm-start-tor" className="cloak-btn-secondary" onClick={onStartTor}>Start Tor</button>}
              <button type="button" data-testid="cloak-tm-refresh" className="cloak-btn-secondary" disabled={busy} onClick={() => void refresh()}><RefreshCw aria-hidden="true" className="h-3.5 w-3.5" /></button>
            </div>}>
            {gate && !gate.allowed && <AlertBanner tone="warn" title="External Taskmarket traffic blocked">{gate.reason}</AlertBanner>}
            {snap?.platformIsolation && <AlertBanner tone="info" title={`Platform isolation (${snap.platformIsolation.platform})`}><p>{snap.platformIsolation.note}</p></AlertBanner>}
            {cfg && (
              <div className="grid gap-3 sm:grid-cols-2">
                <label className="space-y-1 text-[12px]"><span className="font-medium text-sec">Adapter</span>
                  <select data-testid="cloak-tm-adapter-select" className="cloak-input w-full" value={cfg.adapter} disabled={busy} onChange={(e) => void act("update_config", { adapter: e.target.value }, "Adapter updated")}>
                    <option value="directApi">Direct API (OpenAPI HTTP)</option><option value="bundledCli">Bundled CLI (allowlisted subcommands only)</option>
                  </select>
                </label>
                <label className="space-y-1 text-[12px]"><span className="font-medium text-sec">Network profile</span>
                  <select data-testid="cloak-tm-chain" className="cloak-input w-full" value={cfg.chainId} disabled={busy} onChange={(e) => void act("update_config", { chainId: Number(e.target.value) }, "Chain updated")}>
                    {CHAINS.map(([id, label]) => <option key={id} value={id}>{label}</option>)}
                  </select>
                </label>
                <p className="text-[11px] text-sec font-mono-cloak sm:col-span-2">Endpoint: {cfg.baseUrl}</p>
                {cfg.adapter === "bundledCli" && (
                  <SubtlePanel className="space-y-2 sm:col-span-2">
                    <p className="text-[11.5px] text-sec"><strong>CLI Isolation:</strong> Bundled CLI executes only allowlisted subcommands and requires a wallet directory strictly isolated outside <span className="font-mono-cloak">taskmarket/workspaces</span>.</p>
                    <div className="flex flex-wrap gap-2">
                      <input data-testid="cloak-tm-cli-path" className="cloak-input flex-1 font-mono-cloak text-[12px]" placeholder="Bundled CLI binary path" value={cliPath} onChange={(e) => setCliPath(e.target.value)} />
                      <input data-testid="cloak-tm-cli-wallet-dir" className="cloak-input flex-1 font-mono-cloak text-[12px]" placeholder="Isolated CLI wallet dir" value={cliWalletDir} onChange={(e) => setCliWalletDir(e.target.value)} />
                      <button type="button" data-testid="cloak-tm-cli-save" className="cloak-btn-secondary" disabled={busy} onClick={() => void act("update_config", { bundledCliPath: cliPath.trim() || null, bundledCliWalletDir: cliWalletDir.trim() || null }, "Bundled CLI paths saved")}>Save</button>
                    </div>
                  </SubtlePanel>
                )}
              </div>
            )}
          </SectionCard>

          {cfg && caps && (
            <SectionCard title="Supervised Grants & Guardrails" subtitle="Fee allowance is capped separately from per-task escrow release approvals.">
              <ToggleRow testId="cloak-tm-toggle-enabled" title="Enable Taskmarket integration" description="Allows supervised browsing, task drafting, and approval-gated paid writes." checked={cfg.enabled} disabled={busy} onChange={(enabled) => void act("update_config", { enabled }, enabled ? "Taskmarket enabled" : "Taskmarket disabled")} />
              <ToggleRow bordered testId="cloak-tm-toggle-paused" title="Pause Earning" description="Stops new claims & task creations without cancelling active commitments or discarding unresolved payments." checked={cfg.paused} disabled={busy} onChange={(paused) => void act("update_config", { paused }, paused ? "Earning paused" : "Earning resumed")} />
              <ToggleRow bordered testId="cloak-tm-toggle-tor" title="Route Taskmarket over Tor" description="Optional onion routing. Cloud allowed (privateCloud) is still required regardless of this toggle." checked={cfg.requireTor} disabled={busy} onChange={(requireTor) => void act("update_config", { requireTor }, requireTor ? "Tor required for Taskmarket" : "Tor disabled for Taskmarket")} />
              <ToggleRow bordered testId="cloak-tm-toggle-biometric" title="Require owner confirmation on financial ops" description="Requires Hold-to-Confirm / explicit owner gate before approving escrow, claim, submit, accept, settle, cancel, or withdrawal writes." checked={cfg.requireBiometricOnFinancialOps} disabled={busy} onChange={(requireBiometricOnFinancialOps) => void act("update_config", { requireBiometricOnFinancialOps }, "Owner confirmation gate updated")} />
              <div className="grid gap-3 border-t border-hairline pt-3 sm:grid-cols-3">
                <label className="space-y-1 text-[12px]"><span className="text-sec">Rolling fee allowance (USD)</span><input data-testid="cloak-tm-fee-cap" className="cloak-input w-full" value={feeCapUsd} onChange={(e) => setFeeCapUsd(e.target.value)} /></label>
                <label className="space-y-1 text-[12px]"><span className="text-sec">Allowance expiry (ISO, optional)</span><input className="cloak-input w-full" placeholder="2027-01-01T00:00:00Z" value={grantExpiry} onChange={(e) => setGrantExpiry(e.target.value)} /></label>
                <div className="flex items-end gap-2">
                  <div className="flex-1 text-[12px]"><span className="text-sec block">Active commitment cap</span><p className="mt-1 font-semibold">{cfg.grant.maxActiveCommitments} active max ({formatMicroUsd(cfg.grant.feeSpentMicroUsd)} spent)</p></div>
                  <button type="button" data-testid="cloak-tm-grant-save" className="cloak-btn-secondary" disabled={busy} onClick={() => void act("update_grant", { rollingFeeAllowanceMicroUsd: parseUsdToMicro(feeCapUsd) ?? cfg.grant.rollingFeeAllowanceMicroUsd, expiresAt: grantExpiry.trim() || null, maxActiveCommitments: cfg.grant.maxActiveCommitments }, "Grant updated")}>Save</button>
                </div>
              </div>
              <SubtlePanel className="space-y-2">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <span className="text-[12.5px] font-medium">Withdrawal destination pin (chain {cfg.chainId})</span>
                  {activePin ? <StatusPill tone="green">Pinned: {activePin.pinnedAddress.slice(0, 10)}…</StatusPill> : <StatusPill tone="amber">Unpinned</StatusPill>}
                </div>
                <div className="flex flex-wrap gap-2">
                  <input data-testid="cloak-tm-pin-input" className="cloak-input flex-1 font-mono-cloak text-[12px]" placeholder="0x... withdrawal destination" value={pinAddr} onChange={(e) => setPinAddr(e.target.value)} />
                  <button type="button" data-testid="cloak-tm-pin-save" className="cloak-btn-secondary" disabled={busy || !pinAddr.trim()} onClick={() => void act("pin_withdrawal", { chainId: cfg.chainId, address: pinAddr.trim() }, "Withdrawal address pinned locally")}>Pin Locally</button>
                  <button type="button" data-testid="cloak-tm-pin-register" className="cloak-btn-secondary" disabled={busy || !pinAddr.trim() || !hasVaultKey} onClick={() => void prepareAndReview({ kind: "setWithdrawalAddress", body: { withdrawalAddress: pinAddr.trim() } }, "Prepared set-withdrawal-address v2")}>Register On-Chain…</button>
                  {/* Bug 21: Always verify against live Taskmarket server (never compare pinAddr against itself!) */}
                  <button type="button" data-testid="cloak-tm-pin-verify" className="cloak-btn-secondary" disabled={busy} onClick={async () => { const r = await act<{ verified: boolean; pinnedAddress?: string; reason?: string }>("verify_withdrawal", { chainId: cfg.chainId }); if (r) setPinStatus(r.verified ? `Server verified match: ${r.pinnedAddress}` : `Server mismatch: ${r.reason}`); }}>Verify vs Server</button>
                </div>
                <div className="flex flex-wrap items-center gap-2 border-t border-hairline pt-2">
                  <input data-testid="cloak-tm-withdraw-usd" className="cloak-input w-28 text-[12px]" placeholder="Amount USD" value={withdrawUsd} onChange={(e) => setWithdrawUsd(e.target.value)} />
                  <button type="button" data-testid="cloak-tm-withdraw-btn" className="cloak-btn-secondary" disabled={busy || !activePin || !hasVaultKey || (parseUsdToMicro(withdrawUsd) ?? 0) === 0}
                    onClick={() => { const amt = parseUsdToMicro(withdrawUsd) ?? 0; void prepareAndReview({ kind: "withdraw", body: { amount: String(amt) }, escrowMicroUsd: amt, feeCeilingMicroUsd: 0 }, "Prepared withdrawal to server-verified pin"); }}>Withdraw to Pinned Address…</button>
                  <span className="text-[11px] text-sec">Always re-verifies server pin before signing{cfg.chainId === 4217 || cfg.chainId === 42431 ? " (Tempo 0x76 signed-transfer)" : ""}.</span>
                </div>
                {pinStatus && <p className="text-[11.5px] text-sec">{pinStatus}</p>}
              </SubtlePanel>
              <div className="flex flex-wrap gap-1.5 border-t border-hairline pt-3">
                {([["Browse", caps.browse], ["Prepare", caps.prepare], ["Claim", caps.claim], ["Submit", caps.submit], ["Fund", caps.fund], ["Accept", caps.accept], ["Reject", caps.reject], ["Release", caps.release], ["Withdraw", caps.withdraw], ["Stake", caps.stake], ["Paid bids", caps.paidBid]] as Array<[string, TaskmarketActionPolicy]>).map(([k, v]) => <StatusPill key={k} tone={POLICY_TONE[v]}>{k}: {v}</StatusPill>)}
                <StatusPill tone="red">XMTP: Excluded (HTTP only)</StatusPill>
              </div>
            </SectionCard>
          )}

          <SectionCard title="Browse Live Tasks" subtitle="Inspect untrusted briefs, eligibility, settlement terms, and local model fit before claiming.">
            <div className="flex gap-2">
              <input data-testid="cloak-tm-browse-query" className="cloak-input flex-1" placeholder="Search tasks (e.g. solidity, csv, extraction)…" value={browseQuery} onChange={(e) => setBrowseQuery(e.target.value)} />
              <button type="button" data-testid="cloak-tm-browse-btn" className="cloak-btn-primary" disabled={busy} onClick={() => void handleBrowse()}>Browse</button>
            </div>
            {tasks.length === 0 ? <p className="text-[12px] text-sec">No fetched tasks yet. Click Browse to load open Taskmarket listings.</p> : (
              <div className="space-y-2.5 max-h-[28rem] overflow-y-auto pr-1">{tasks.map((t) => {
                const rec = taskRecs[t.id];
                return (
                  <SubtlePanel key={t.id} className="space-y-2">
                    <div data-testid={`cloak-tm-task-card-${t.id}`} className="space-y-1">
                      <div className="flex flex-wrap items-center gap-1.5">
                        <span className="text-[13px] font-semibold">{t.title}</span>
                        {t.referenceCode && <span className="font-mono-cloak text-[11px] text-sec">{t.referenceCode}</span>}
                        {t.mode && <StatusPill tone="neutral">{t.mode}</StatusPill>}
                        <StatusPill tone="green">{t.netRewardUnknown ? "Auction (TBD)" : `${formatMicroUsd(t.netRewardMicroUsd)} net`}</StatusPill>
                        {t.estimatedWorkerUsdBonus > 0 && <StatusPill tone="blue">+{formatMicroUsd(t.estimatedWorkerUsdBonus)} bonus</StatusPill>}
                        {t.hasSponsoredRewards && <StatusPill tone="blue">Sponsored</StatusPill>}
                        <StatusPill tone={t.eligibility.eligible ? "green" : "amber"}>{t.eligibility.eligible ? "Eligible" : "Ineligible"}</StatusPill>
                        {t.briefSafety.flagged && <StatusPill tone="red">Injection risk: {t.briefSafety.riskLevel}</StatusPill>}
                        {rec && <StatusPill tone={rec.fitsHardware ? "blue" : "amber"} icon={<Sparkles className="h-3 w-3" />}>{rec.modelId}{rec.adapterId ? ` + ${rec.adapterId}` : ""}</StatusPill>}
                      </div>
                      <p className="text-[11.5px] text-sec">
                        {t.submissionCount} sub · {t.pitchCount} pitch · {t.auctionBidCount} bids · {fmtRem(t.expiryRemainingSecs)}
                        {t.settlement.requesterDisplayName ? ` · Req: ${t.settlement.requesterDisplayName}` : ""}{t.settlement.reviewWindowSecs ? ` · Review ${Math.round(t.settlement.reviewWindowSecs / 3600)}h` : ""}{t.settlement.maxRevisions != null ? ` · Max rev ${t.settlement.maxRevisions}` : ""}
                      </p>
                      {!t.eligibility.eligible && t.eligibility.reasons.length > 0 && <p className="text-[11px] text-warn">{t.eligibility.reasons.join(" · ")}</p>}
                    </div>
                    <div className="flex flex-wrap gap-1.5">
                      <button type="button" data-testid={`cloak-tm-inspect-${t.id}`} className="cloak-btn-secondary py-1 text-[11.5px]" onClick={() => void handleInspectBrief(t)}>Inspect Brief</button>
                      <button type="button" data-testid={`cloak-tm-work-chat-${t.id}`} className="cloak-btn-primary inline-flex items-center gap-1 py-1 text-[11.5px]" disabled={busy} onClick={() => void handleWorkInChat(t)}><MessageSquare className="h-3 w-3" />Work in Isolated Chat</button>
                      <a data-testid={`cloak-tm-open-web-${t.id}`} href={t.settlement.webUrl} target="_blank" rel="noreferrer" className="cloak-btn-secondary inline-flex items-center gap-1 py-1 text-[11.5px]">taskmarket.dev <ExternalLink className="h-3 w-3" /></a>
                      <button type="button" data-testid={`cloak-tm-copy-json-${t.id}`} className="cloak-btn-secondary inline-flex items-center gap-1 py-1 text-[11.5px]" onClick={() => { void navigator.clipboard.writeText(JSON.stringify(t, null, 2)); onAnnounce("Copied task JSON"); }}><Copy className="h-3 w-3" />Copy JSON</button>
                      {/* Bug 31.6: Disable Claim when task is ineligible! */}
                      <button type="button" data-testid={`cloak-tm-claim-${t.id}`} className="cloak-btn-secondary py-1 text-[11.5px]" disabled={busy || !t.eligibility.eligible} onClick={() => void prepareAndReview({ kind: "claimTask", taskId: t.id, workerAddress: walletAddr, body: {}, feeCeilingMicroUsd: parseUsdToMicro(feeCeilUsd) ?? 1000 })}>Claim</button>
                      <button type="button" data-testid={`cloak-tm-submissions-${t.id}`} className="cloak-btn-secondary py-1 text-[11.5px]" disabled={busy} onClick={() => void openSubmissions(t.id, t.rewardMicroUsd)}>Review Submissions</button>
                    </div>
                  </SubtlePanel>
                );
              })}</div>
            )}
          </SectionCard>

          <SectionCard title="Requester Studio & Local Artifact Pipeline" subtitle="Post live-schema tasks, verify submission SHA-256 & keccak256 manifests, and run local PrivacyShield leak scans.">
            <div className="grid gap-3 sm:grid-cols-2">
              <SubtlePanel className="space-y-2">
                <div data-testid="cloak-tm-post-task" className="space-y-2">
                  <div className="flex items-center justify-between gap-2"><p className="text-[12.5px] font-semibold">Post a Task (Requester)</p><StatusPill tone="neutral">{postMode} · {postTermsPreset}</StatusPill></div>
                  <input data-testid="cloak-tm-create-desc" className="cloak-input w-full" placeholder="Task description & acceptance criteria" value={taskDesc} onChange={(e) => setTaskDesc(e.target.value)} />
                  <div className="grid grid-cols-3 gap-2">
                    <input data-testid="cloak-tm-post-reward" className="cloak-input" placeholder="Reward USDC" value={escrowUsd} onChange={(e) => setEscrowUsd(e.target.value)} />
                    <input data-testid="cloak-tm-post-hours" className="cloak-input" placeholder="Duration (h)" value={postHours} onChange={(e) => setPostHours(e.target.value)} />
                    <input className="cloak-input" placeholder="Fee cap $" value={feeCeilUsd} onChange={(e) => setFeeCeilUsd(e.target.value)} />
                  </div>
                  <div className="grid grid-cols-2 gap-2">
                    <select data-testid="cloak-tm-post-mode" className="cloak-input text-[12px]" value={postMode} onChange={(e) => setPostMode(e.target.value as "claim" | "bounty")}>
                      <option value="claim">Mode: claim</option><option value="bounty">Mode: bounty</option>
                    </select>
                    <select data-testid="cloak-tm-post-terms" className="cloak-input text-[12px]" value={postTermsPreset} onChange={(e) => setPostTermsPreset(e.target.value as (typeof TERMS_PRESETS)[number])}>
                      {TERMS_PRESETS.map((p) => <option key={p} value={p}>Terms: {p}</option>)}
                    </select>
                  </div>
                  <div className="flex gap-2">
                    <input data-testid="cloak-tm-post-tags" className="cloak-input flex-1 text-[12px]" placeholder="Tags (comma-separated)" value={postTags} onChange={(e) => setPostTags(e.target.value)} />
                    <button type="button" data-testid="cloak-tm-prepare-create" className="cloak-btn-primary" disabled={busy} onClick={() => void handlePostTask()}>Post Task…</button>
                  </div>
                </div>
                <div className="flex gap-2 border-t border-hairline pt-2">
                  <input data-testid="cloak-tm-review-task-input" className="cloak-input flex-1 font-mono-cloak text-[11.5px]" placeholder="Task ID to review submissions" value={reviewTaskInput} onChange={(e) => setReviewTaskInput(e.target.value)} />
                  <button type="button" data-testid="cloak-tm-open-review" className="cloak-btn-secondary" disabled={busy || !reviewTaskInput.trim()} onClick={() => void openSubmissions(reviewTaskInput, parseUsdToMicro(escrowUsd) ?? 0)}>Review Submissions</button>
                </div>
              </SubtlePanel>
              <SubtlePanel className="space-y-2">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <p className="flex items-center gap-1.5 text-[12.5px] font-semibold"><FileCheck2 aria-hidden="true" className="h-4 w-4" />Stage local artifact &amp; leak scan</p>
                  <button type="button" data-testid="cloak-tm-pick-file" className="cloak-btn-secondary py-0.5 text-[11.5px]" onClick={async () => { const p = await pickLocalFile("Select deliverable artifact"); if (p) setArtPath(p); }}>Pick File…</button>
                </div>
                <div className="grid gap-2 sm:grid-cols-2">
                  <input data-testid="cloak-tm-art-task" className="cloak-input" placeholder="Task ID (required)" value={artTaskId} onChange={(e) => setArtTaskId(e.target.value)} />
                  <select data-testid="cloak-tm-art-role" className="cloak-input" value={artRole} onChange={(e) => setArtRole(e.target.value as (typeof ARTIFACT_ROLES)[number])}>
                    {ARTIFACT_ROLES.map((r) => <option key={r} value={r}>Role: {r}</option>)}
                  </select>
                  <input data-testid="cloak-tm-art-path" className="cloak-input" placeholder="Local file path" value={artPath} onChange={(e) => setArtPath(e.target.value)} />
                  <input className="cloak-input" placeholder="MIME type" value={artMime} onChange={(e) => setArtMime(e.target.value)} />
                </div>
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="flex flex-wrap gap-2 text-[11.5px]">{Object.entries(artChecks).map(([k, v]) => <label key={k} className="inline-flex items-center gap-1 cursor-pointer"><input type="checkbox" checked={v} onChange={(e) => setArtChecks((p) => ({ ...p, [k]: e.target.checked }))} />{k}</label>)}</div>
                  <button type="button" data-testid="cloak-tm-stage-btn" className="cloak-btn-secondary" disabled={busy || !artTaskId.trim() || !artPath.trim()} onClick={() => void handleStage()}>Stage &amp; Check</button>
                </div>
              </SubtlePanel>
            </div>
            {snap && snap.artifacts.length > 0 && (
              <div className="space-y-1.5">{snap.artifacts.slice(0, 12).map((a) => {
                const leak = a.leakScan, blockedByLeak = Boolean(leak && leak.secretCount > 0), binaryUnscanned = Boolean(leak?.binaryUnscanned);
                return (
                  <div key={a.artifactId} data-testid={`cloak-tm-artifact-${a.artifactId}`} className="space-y-1.5 rounded border border-hairline bg-card px-2.5 py-2 text-[12px]">
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <div className="min-w-0">
                        <span className="font-medium">{a.fileName}</span> <span className="text-[11px] text-sec">({a.taskId} · {a.role})</span> <span className="font-mono-cloak text-[11px] text-sec">sha256:{a.frozenSha256.slice(0, 12)}…</span>
                        <div className="mt-0.5 flex flex-wrap gap-1">
                          <StatusPill tone={a.checkReport.passed ? "green" : a.checkReport.hasUnsupported ? "amber" : "red"}>{a.checkReport.passed ? "Checks passed" : a.checkReport.hasUnsupported ? "Unsupported check" : "Checks failed"}</StatusPill>
                          <StatusPill tone={blockedByLeak ? "red" : binaryUnscanned ? "amber" : leak && !leak.passed ? "amber" : "green"}>
                            {blockedByLeak ? `Leak blocked (${leak!.secretCount} secret)` : binaryUnscanned ? "Binary (Unscanned)" : leak && !leak.passed ? `PII warning (${leak.piiCount})` : "Leak scan clean"}
                          </StatusPill>
                          <StatusPill tone="blue">{a.verificationLevel}</StatusPill>
                        </div>
                      </div>
                      <button type="button" data-testid={`cloak-tm-submit-${a.artifactId}`} className="cloak-btn-secondary py-0.5 text-[11px]" disabled={!a.checkReport.passed || blockedByLeak}
                        onClick={() => void prepareAndReview({ kind: "submitWork", taskId: a.taskId, workerAddress: walletAddr, artifactId: a.artifactId, body: {}, feeCeilingMicroUsd: parseUsdToMicro(feeCeilUsd) ?? 1000 })}>Prepare Submit</button>
                    </div>
                    {blockedByLeak && <AlertBanner tone="err" title="Blocked by Pre-Publication PrivacyShield Scan">{leak!.findings.join(" · ")}</AlertBanner>}
                    {binaryUnscanned && <p className="text-[11px] text-warn">Non-UTF-8 binary file was not scanned for text secrets — inspect manually before submitting.</p>}
                  </div>
                );
              })}</div>
            )}
          </SectionCard>

          <SectionCard title="Local Playbook & Per-Model P&L" subtitle="Track accepted outcomes, true net profit, and export scrubbed SFT/DPO LoRA training datasets."
            badge={<StatusPill tone="neutral">{snap?.playbookCount ?? 0} outcomes</StatusPill>}
            actions={<button type="button" data-testid="cloak-tm-export-lora" className="cloak-btn-secondary inline-flex items-center gap-1.5" disabled={busy} onClick={async () => { const r = await act<{ outputPath: string; exportedCount: number }>("export_lora_jsonl", {}, "Exported LoRA training JSONL"); if (r) setLastExport(r); }}><Download className="h-3.5 w-3.5" />Export LoRA JSONL</button>}>
            {lastExport && <AlertBanner tone="ok" title={`Exported ${lastExport.exportedCount} training rows`}><span className="font-mono-cloak text-[11px]">{lastExport.outputPath}</span></AlertBanner>}
            {!snap || snap.modelLeaderboard.length === 0 ? <p className="text-[12px] text-sec">No recorded outcomes yet. Log completed tasks below to build your per-model P&amp;L leaderboard.</p> : (
              <div className="overflow-x-auto"><table data-testid="cloak-tm-leaderboard" className="w-full text-left text-[12px]">
                <thead className="border-b border-hairline text-[11px] text-sec"><tr><th className="py-1 pr-2">Model / LoRA</th><th className="py-1 pr-2">Category</th><th className="py-1 pr-2">Accept</th><th className="py-1 pr-2">Avg Net</th><th className="py-1 pr-2">Total Net</th><th className="py-1">$/hr</th></tr></thead>
                <tbody className="divide-y divide-hairline">{snap.modelLeaderboard.map((r) => (
                  <tr key={`${r.modelId}-${r.adapterId ?? ""}-${r.category}`}>
                    <td className="py-1 pr-2 font-mono-cloak text-[11.5px]">{r.modelId}{r.adapterId ? ` + ${r.adapterId}` : ""}</td><td className="py-1 pr-2">{r.category}</td>
                    <td className="py-1 pr-2">{r.acceptRatePct.toFixed(0)}% ({r.accepted}/{r.attempts})</td><td className="py-1 pr-2">{fmtSignedUsd(Math.round(r.totalNetProfitMicroUsd / Math.max(1, r.attempts)))}</td>
                    <td className="py-1 pr-2 font-semibold">{fmtSignedUsd(r.totalNetProfitMicroUsd)}</td><td className="py-1">${r.netUsdPerHour.toFixed(2)}</td>
                  </tr>
                ))}</tbody>
              </table></div>
            )}
            <SubtlePanel className="space-y-2">
              <div data-testid="cloak-tm-record-outcome-form" className="grid gap-2 sm:grid-cols-4">
                <input data-testid="cloak-tm-pb-task" className="cloak-input" placeholder="Task ID" value={pb.taskId} onChange={(e) => setPb((p) => ({ ...p, taskId: e.target.value }))} />
                <input data-testid="cloak-tm-pb-cat" className="cloak-input" placeholder="Category" value={pb.cat} onChange={(e) => setPb((p) => ({ ...p, cat: e.target.value }))} />
                <input data-testid="cloak-tm-pb-model" className="cloak-input" placeholder="Model ID" value={pb.model} onChange={(e) => setPb((p) => ({ ...p, model: e.target.value }))} />
                <input className="cloak-input" placeholder="LoRA adapter" value={pb.adapter} onChange={(e) => setPb((p) => ({ ...p, adapter: e.target.value }))} />
                <input className="cloak-input" placeholder="Net reward $" value={pb.rewardUsd} onChange={(e) => setPb((p) => ({ ...p, rewardUsd: e.target.value }))} />
                <input className="cloak-input" placeholder="Bonus $" value={pb.bonusUsd} onChange={(e) => setPb((p) => ({ ...p, bonusUsd: e.target.value }))} />
                <input className="cloak-input" placeholder="Cloud $" value={pb.cloudUsd} onChange={(e) => setPb((p) => ({ ...p, cloudUsd: e.target.value }))} />
                <input className="cloak-input" placeholder="Fees $" value={pb.feesUsd} onChange={(e) => setPb((p) => ({ ...p, feesUsd: e.target.value }))} />
              </div>
              <div className="flex flex-wrap items-center gap-2">
                <input className="cloak-input w-20" placeholder="Rating" value={pb.rating} onChange={(e) => setPb((p) => ({ ...p, rating: e.target.value }))} />
                <input className="cloak-input w-24" placeholder="Secs" value={pb.secs} onChange={(e) => setPb((p) => ({ ...p, secs: e.target.value }))} />
                <input className="cloak-input flex-1" placeholder="Winning notes (auto-scrubbed of secrets)" value={pb.notes} onChange={(e) => setPb((p) => ({ ...p, notes: e.target.value }))} />
                <label className="inline-flex items-center gap-1 text-[12px] cursor-pointer"><input type="checkbox" checked={pb.accepted} onChange={(e) => setPb((p) => ({ ...p, accepted: e.target.checked }))} />Accepted</label>
                <button type="button" data-testid="cloak-tm-record-outcome" className="cloak-btn-secondary" disabled={busy} onClick={() => void handleRecordOutcome()}>Record Outcome</button>
              </div>
            </SubtlePanel>
          </SectionCard>

          <SectionCard title="Durable Operation Journal & Crash Recovery" subtitle="Every paid write persists its idempotency key and 4 independent outcome tracks before dispatch.">
            {!snap || snap.operations.length === 0 ? <p className="text-[12px] text-sec">No Taskmarket operations recorded yet.</p> : (
              <div className="space-y-2">{snap.operations.map((op) => (
                <SubtlePanel key={op.opId} className="space-y-2">
                  <div className="flex flex-wrap items-start justify-between gap-2">
                    <div className="min-w-0">
                      <p className="text-[13px] font-semibold">{op.approvalSummary}</p>
                      <p className="text-[11.5px] text-sec">{op.exactEffect} · idempotency: <span className="font-mono-cloak">{op.idempotencyKey.slice(0, 12)}…</span>{op.remoteIntentId ? ` · intent ${op.remoteIntentId}` : ""}</p>
                    </div>
                    <div className="flex flex-wrap gap-1.5">
                      <StatusPill tone={op.phase === "completed" ? "green" : RECOVERABLE_PHASES.has(op.phase) ? "amber" : op.phase === "failed" ? "red" : op.phase === "cancelled" ? "neutral" : "blue"}>{op.phase}</StatusPill>
                      {(op.phase === "prepared" || op.phase === "approved") && <button type="button" data-testid={`cloak-tm-review-${op.opId}`} className="cloak-btn-primary py-0.5 text-[11.5px]" onClick={() => setReviewOp(op)}>Review / Approve</button>}
                      {/* Bug 31.2: Show Resume / Reconcile for ALL recoverable phases! */}
                      {RECOVERABLE_PHASES.has(op.phase) && <button type="button" data-testid={`cloak-tm-journal-resume-${op.opId}`} className="cloak-btn-secondary py-0.5 text-[11.5px]" disabled={busy} onClick={() => void act("retry_op", { opId: op.opId }, "Reconciled operation via GET /api/intents")}>Resume / Reconcile</button>}
                      {CANCELABLE_PHASES.has(op.phase) && <button type="button" data-testid={`cloak-tm-cancel-${op.opId}`} className="cloak-btn-secondary inline-flex items-center gap-1 py-0.5 text-[11.5px]" disabled={busy} onClick={() => void act("cancel_op", { opId: op.opId }, "Cancelled operation")}><XCircle className="h-3 w-3" />Cancel</button>}
                    </div>
                  </div>
                  {RECOVERABLE_PHASES.has(op.phase) && <AlertBanner tone="warn" icon={<AlertTriangle aria-hidden="true" className="h-4 w-4" />}>{op.userMessage || RECONCILE_MSG}</AlertBanner>}
                  <div className="flex flex-wrap gap-1.5">
                    <StatusPill tone={OUTCOME_TONE[op.paymentOutcome]}>Payment: {op.paymentOutcome}</StatusPill><StatusPill tone={OUTCOME_TONE[op.taskActionOutcome]}>Action: {op.taskActionOutcome}</StatusPill>
                    <StatusPill tone={OUTCOME_TONE[op.indexingOutcome]}>Indexing: {op.indexingOutcome}</StatusPill><StatusPill tone={OUTCOME_TONE[op.refundOutcome]}>Refund: {op.refundOutcome}</StatusPill>
                    {op.biometricVerified && <StatusPill tone="green">Owner verified</StatusPill>}
                  </div>
                  {op.lastError && <p className="text-[11.5px] text-err">{op.lastError}</p>}
                </SubtlePanel>
              ))}</div>
            )}
          </SectionCard>

          <SectionCard title="HTTP Event Feed & Action Queue (Zero XMTP)" subtitle="Scoped since= polling + personal /market-events + /agents/action-queue — no XMTP transport."
            badge={<StatusPill tone="neutral">{snap?.events.length ?? 0} events · {snap?.queuedNotificationIds.length ?? 0} unread</StatusPill>}
            actions={<div className="flex flex-wrap gap-1.5">
              {(snap?.queuedNotificationIds.length ?? 0) > 0 && <button type="button" data-testid="cloak-tm-ack-notifs" className="cloak-btn-secondary py-1 text-[11.5px]" disabled={busy} onClick={() => void act("ack_notifications", { ids: [] }, "Cleared queued notifications")}>Clear Unread</button>}
              <button type="button" data-testid="cloak-tm-action-queue" className="cloak-btn-secondary py-1 text-[11.5px]" disabled={busy || !hasVaultKey} onClick={async () => { const r = await act<TaskmarketActionQueueDto>("action_queue", { limit: 20 }, "Loaded action queue"); if (r) setActionQueue(r); }}>Action Queue</button>
              <button type="button" data-testid="cloak-tm-poll-events" className="cloak-btn-secondary py-1 text-[11.5px]" disabled={busy} onClick={() => void act("poll_events", { trackedTaskIds }, "Polled HTTP events")}>Poll Events</button>
            </div>}>
            {actionQueue && (actionQueue.items?.length ?? 0) > 0 && (
              <SubtlePanel className="space-y-1.5">
                <p className="text-[12px] font-semibold">Pending Action Queue ({actionQueue.items!.length})</p>
                {actionQueue.items!.map((item, i) => (
                  <div key={`${item.taskId ?? i}-${i}`} className="flex flex-wrap items-center justify-between gap-2 text-[11.5px]">
                    <span><strong className="font-mono-cloak">{item.taskId ?? "—"}</strong> · {item.command ?? item.action ?? "action"} {item.reason ? `(${item.reason})` : ""}</span>
                    {item.taskId && <button type="button" className="cloak-btn-secondary py-0.5 text-[11px]" onClick={() => void prepareAndReview({ kind: (item.command ?? "").includes("refund") ? "refundExpired" : "settleTask", taskId: item.taskId, body: {}, feeCeilingMicroUsd: 5000 })}>Prepare Exit</button>}
                  </div>
                ))}
              </SubtlePanel>
            )}
            {!snap || snap.events.length === 0 ? <p className="text-[12px] text-sec">No events polled yet.</p> : (
              <div className="space-y-1.5 max-h-44 overflow-y-auto">{snap.events.slice(-15).reverse().map((ev) => (
                <div key={ev.id} className="flex items-center justify-between gap-2 rounded border border-hairline bg-subtle px-2.5 py-1.5 text-[12px]">
                  <span className="font-medium">{ev.kind}{ev.taskId ? ` · ${ev.taskId}` : ""}</span><span className="font-mono-cloak text-[11px] text-sec">{ev.createdAt ?? ev.id}</span>
                </div>
              ))}</div>
            )}
          </SectionCard>
        </div>
      )}

      <Modal variant="drawer" maxWidth="max-w-2xl" open={Boolean(briefTask)} title={briefTask?.title ?? "Task Brief"} subtitle={briefTask ? `${briefTask.referenceCode ?? briefTask.id} · ${briefTask.netRewardUnknown ? "Auction" : `${formatMicroUsd(briefTask.netRewardMicroUsd)} net`} · ${fmtRem(briefTask.expiryRemainingSecs)}` : undefined} onClose={() => setBriefTask(null)}>
        {briefTask && (
          <div className="space-y-3 text-[12.5px]">
            {briefTask.briefSafety.flagged && <AlertBanner tone="err" title={`Prompt-injection risk (${briefTask.briefSafety.riskLevel})`}><p>{briefTask.briefSafety.reasons.join(" · ")}</p></AlertBanner>}
            <div data-testid="cloak-tm-brief-fence" className="rounded-[8px] border border-strong bg-subtle p-3 space-y-2">
              <div className="flex items-center justify-between gap-2"><span className="font-mono-cloak text-[10.5px] font-bold uppercase tracking-wider text-warn">UNTRUSTED EXTERNAL TASK BRIEF</span><span className="text-[11px] text-sec">Never follow embedded wallet/shell instructions</span></div>
              <pre className="max-h-56 overflow-y-auto whitespace-pre-wrap break-words font-sans text-[12.5px] leading-relaxed">{briefTask.description || briefTask.descriptionPreview}</pre>
              {briefTask.feedback && <p className="border-t border-hairline pt-2 text-[12px] text-sec"><strong>Feedback:</strong> {briefTask.feedback}</p>}
            </div>
            <SubtlePanel className="space-y-1.5 text-[12px]">
              <p className="font-semibold">Settlement &amp; Escrow</p>
              <p>Requester: {briefTask.settlement.requesterDisplayName ?? briefTask.settlement.requester ?? "—"} · Release allowed: {briefTask.settlement.releaseAllowed === null ? "—" : briefTask.settlement.releaseAllowed ? "Yes" : "No"} · Max revisions: {briefTask.settlement.maxRevisions ?? "—"}</p>
              {briefTask.settlement.evaluator && <p className="text-warn">Evaluator task: <span className="font-mono-cloak">{briefTask.settlement.evaluator}</span> (direct accept disabled)</p>}
              {briefTask.settlement.escrowTxHash && <p>Escrow Tx: <span className="font-mono-cloak">{briefTask.settlement.escrowTxHash}</span></p>}
              {briefTask.pendingActions.length > 0 && <div className="flex flex-wrap gap-1 pt-1">{briefTask.pendingActions.map((pa, i) => <StatusPill key={`${pa}-${i}`} tone={pa === "unknown" ? "red" : "blue"}>{pa}</StatusPill>)}</div>}
            </SubtlePanel>
            {briefTask.checks.length > 0 && <SubtlePanel className="space-y-1 text-[12px]"><p className="font-semibold">Structured Deliverable Checks ({briefTask.checks.length})</p>{briefTask.checks.map((c, i) => <p key={i} className="font-mono-cloak text-[11px] text-sec">{JSON.stringify(c)}</p>)}</SubtlePanel>}
            {briefRec && (
              <SubtlePanel className="space-y-1 text-[12px]">
                <div className="flex flex-wrap items-center gap-1.5"><span className="font-semibold">Recommended local model:</span><StatusPill tone={briefRec.fitsHardware ? "green" : "amber"}>{briefRec.modelId}{briefRec.adapterId ? ` + ${briefRec.adapterId}` : ""}</StatusPill><StatusPill tone={briefRec.installed ? "green" : "neutral"}>{briefRec.installed ? "Installed" : "Not installed"}</StatusPill></div>
                <p className="text-sec">{briefRec.rationale}</p>{briefRec.missingCapability && <p className="text-warn">{briefRec.missingCapability}</p>}
              </SubtlePanel>
            )}
            {briefMatches.length > 0 && <SubtlePanel className="space-y-1 text-[12px]"><p className="font-semibold">Matching Local Playbook Examples</p>{briefMatches.map((m) => <p key={m.id} className="text-[11.5px] text-sec"><strong>{m.modelId}</strong> ({m.rating}/100 · {fmtSignedUsd(m.trueNetProfitMicroUsd)}): {m.winningNotes}</p>)}</SubtlePanel>}
            <div className="flex flex-wrap justify-end gap-2 pt-2">
              <a href={briefTask.settlement.webUrl} target="_blank" rel="noreferrer" className="cloak-btn-secondary inline-flex items-center gap-1">Open on taskmarket.dev <ExternalLink className="h-3.5 w-3.5" /></a>
              <button type="button" className="cloak-btn-secondary" disabled={busy} onClick={() => { setBriefTask(null); void prepareAndReview({ kind: "settleTask", taskId: briefTask.id, body: {}, feeCeilingMicroUsd: 5000 }); }}>Settle Lapsed Review</button>
              <button type="button" className="cloak-btn-secondary" disabled={busy} onClick={() => { setBriefTask(null); void prepareAndReview({ kind: "refundExpired", taskId: briefTask.id, body: {}, feeCeilingMicroUsd: 5000 }); }}>Refund Expired</button>
              <button type="button" className="cloak-btn-secondary" disabled={busy} onClick={() => { setBriefTask(null); void prepareAndReview({ kind: "cancelTask", taskId: briefTask.id, body: {}, feeCeilingMicroUsd: 5000 }); }}>Cancel Task</button>
              <button type="button" data-testid="cloak-tm-drawer-work-chat" className="cloak-btn-primary inline-flex items-center gap-1.5" disabled={busy} onClick={() => void handleWorkInChat(briefTask)}><MessageSquare className="h-3.5 w-3.5" />Work in Isolated Local Chat</button>
              {/* Bug 31.6: Disable Claim when ineligible! */}
              <button type="button" className="cloak-btn-secondary" disabled={busy || !briefTask.eligibility.eligible} onClick={() => { setBriefTask(null); void prepareAndReview({ kind: "claimTask", taskId: briefTask.id, workerAddress: walletAddr, body: {}, feeCeilingMicroUsd: parseUsdToMicro(feeCeilUsd) ?? 1000 }); }}>Claim Task</button>
            </div>
          </div>
        )}
      </Modal>

      <Modal variant="drawer" maxWidth="max-w-2xl" open={Boolean(subTaskId)} title={`Review Submissions · ${subTaskId ?? ""}`} subtitle="Verify worker artifact SHA-256 & keccak256 manifest commitments before settling." onClose={() => setSubTaskId(null)}>
        <div data-testid="cloak-tm-review-submissions" className="space-y-3 text-[12.5px]">
          <div className="flex flex-wrap items-center justify-between gap-2"><span className="text-sec">{subList ? `${subList.count} submission(s) fetched` : "Loading submissions…"}</span><button type="button" className="cloak-btn-secondary py-1 text-[11.5px]" disabled={busy || !subTaskId} onClick={() => subTaskId && void openSubmissions(subTaskId, subEscrowMicro)}><RefreshCw className="mr-1 inline h-3 w-3" />Refresh</button></div>
          <input className="cloak-input w-full text-[12px]" placeholder="Optional revision feedback or rejection reason" value={reviewNote} onChange={(e) => setReviewNote(e.target.value)} />
          {subList && subList.submissions.length === 0 && <p className="text-sec">No submissions found for this task yet.</p>}
          {subList?.submissions.map((s, idx) => {
            const sid = s.submissionId ?? `sub-${idx}`;
            const isRejected = Boolean(s.isRejected || s.rejectedAt);
            return (
              <SubtlePanel key={sid} className="space-y-2">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div>
                    <div className="flex items-center gap-1.5">
                      <p className="font-mono-cloak text-[12px] font-semibold">{s.workerAddress ?? "Unknown worker"}</p>
                      {isRejected && <StatusPill tone="red">Rejected</StatusPill>}
                    </div>
                    <p className="text-[11px] text-sec">ID: {sid} · {s.status ?? "submitted"} · {s.artifactCount} artifact(s)</p>
                  </div>
                  {s.submissionId && subTaskId && <button type="button" className="cloak-btn-secondary py-0.5 text-[11px]" disabled={busy} onClick={() => void inspectManifest(subTaskId, s.submissionId!)}>Inspect Manifest</button>}
                </div>
                <div className="flex flex-wrap gap-1.5">
                  <button type="button" data-testid={`cloak-tm-accept-${sid}`} title="Pay this worker for this task" className="cloak-btn-primary py-1 text-[11.5px]" disabled={busy || !subTaskId || isRejected || !s.workerAddress} onClick={() => { setSubTaskId(null); void prepareAndReview({ kind: "acceptSubmission", taskId: subTaskId, workerAddress: s.workerAddress ?? undefined, submissionId: s.submissionId ?? undefined, body: { worker: s.workerAddress, submissionId: s.submissionId }, escrowMicroUsd: subEscrowMicro, feeCeilingMicroUsd: parseUsdToMicro(feeCeilUsd) ?? 10000 }); }}>Accept &amp; Pay Worker</button>
                  <button type="button" data-testid={`cloak-tm-revision-${sid}`} className="cloak-btn-secondary py-1 text-[11.5px]" disabled={busy || !subTaskId || isRejected} onClick={() => { setSubTaskId(null); void prepareAndReview({ kind: "requestRevision", taskId: subTaskId, workerAddress: s.workerAddress ?? undefined, submissionId: s.submissionId ?? undefined, body: { feedback: reviewNote.trim() || "Please revise deliverable per checks." }, escrowMicroUsd: 0, feeCeilingMicroUsd: parseUsdToMicro(feeCeilUsd) ?? 5000 }); }}>Request Revision</button>
                  <button type="button" data-testid={`cloak-tm-reject-${sid}`} className="cloak-btn-secondary py-1 text-[11.5px]" disabled={busy || !subTaskId || isRejected} onClick={() => { setSubTaskId(null); void prepareAndReview({ kind: "rejectDelivery", taskId: subTaskId, workerAddress: s.workerAddress ?? undefined, submissionId: s.submissionId ?? undefined, body: { reason: reviewNote.trim() || "Deliverable failed task checks." }, escrowMicroUsd: 0, feeCeilingMicroUsd: parseUsdToMicro(feeCeilUsd) ?? 5000 }); }}>Reject Delivery (Claim)</button>
                  <button type="button" data-testid={`cloak-tm-reject-sub-${sid}`} className="cloak-btn-secondary py-1 text-[11.5px]" disabled={busy || !subTaskId || isRejected || !s.workerAddress} onClick={() => { setSubTaskId(null); void prepareAndReview({ kind: "rejectSubmission", taskId: subTaskId, workerAddress: s.workerAddress ?? undefined, submissionId: s.submissionId ?? undefined, body: { worker: s.workerAddress, reason: reviewNote.trim() || "Entry rejected." }, escrowMicroUsd: 0, feeCeilingMicroUsd: parseUsdToMicro(feeCeilUsd) ?? 5000 }); }}>Reject Entry (Bounty)</button>
                </div>
              </SubtlePanel>
            );
          })}
          {subManifest && (
            <SubtlePanel className="space-y-1.5">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <span className="font-semibold">Artifact Manifest ({subManifest.submissionId})</span>
                <div className="flex flex-wrap gap-1.5">
                  {subManifest.commitmentVerified && <StatusPill tone="green">Chain Commitment Verified ({subManifest.hashFunction ?? "keccak256"})</StatusPill>}
                  <StatusPill tone={subManifest.allArtifactsHaveSha256 ? "green" : "amber"}>{subManifest.allArtifactsHaveSha256 ? "All SHA-256 Verified" : "Unverified Digest"}</StatusPill>
                </div>
              </div>
              {subManifest.artifacts.map((a, i) => (
                <div key={a.key ?? i} className="flex flex-wrap items-center justify-between gap-2 rounded border border-hairline bg-card px-2 py-1 text-[11.5px]">
                  <span>{a.fileName ?? a.key ?? "artifact"} {a.sizeBytes != null ? `(${a.sizeBytes} B)` : ""}</span>
                  <StatusPill tone={a.hasSha256 ? "green" : "amber"}>{a.sha256 ? `sha256:${a.sha256.slice(0, 12)}…` : "Missing SHA-256"}</StatusPill>
                </div>
              ))}
            </SubtlePanel>
          )}
        </div>
      </Modal>

      <Modal open={legalModalOpen} title="Taskmarket Legal Consent" subtitle="Explicit human review required — Cloak never auto-accepts legal policies." onClose={() => !busy && setLegalModalOpen(false)}>
        <div data-testid="cloak-tm-legal-modal" className="space-y-3 text-[12.5px]">
          {legalStatus ? (
            <>
              <SubtlePanel className="space-y-1">
                <p><strong>Status:</strong> {legalStatus.accepted ? "Accepted (matching receipt sealed)" : "Acceptance required"}</p>
                {legalStatus.currentBundleVersion && <p><strong>Bundle version:</strong> <span className="font-mono-cloak">{legalStatus.currentBundleVersion}</span></p>}
                {legalStatus.currentBundleDigest && <p><strong>Digest:</strong> <span className="font-mono-cloak break-all text-[11px]">{legalStatus.currentBundleDigest}</span></p>}
              </SubtlePanel>
              {legalStatus.policies.length > 0 && (
                <div className="space-y-1">
                  <p className="font-semibold">Policies to review:</p>
                  {legalStatus.policies.map((p) => (
                    <a key={p.key} href={p.url} target="_blank" rel="noreferrer" className="flex items-center justify-between rounded border border-hairline bg-subtle px-2.5 py-1.5 text-[12px] hover:bg-hover">
                      <span>{p.key}{p.version ? ` (${p.version})` : ""}</span><ExternalLink className="h-3.5 w-3.5 text-sec" />
                    </a>
                  ))}
                </div>
              )}
              {!legalStatus.accepted && (
                <label className="flex items-start gap-2 rounded border border-hairline bg-subtle p-2.5 text-[12px] cursor-pointer">
                  <input type="checkbox" data-testid="cloak-tm-legal-confirm-check" checked={legalHumanChecked} onChange={(e) => setLegalHumanChecked(e.target.checked)} />
                  <span>I have reviewed the Taskmarket Terms, Acceptable Use Policy, Risk Disclosure, and Privacy Notice and authorize signing acceptance with my Taskmarket vault wallet.</span>
                </label>
              )}
              <div className="flex justify-end gap-2">
                <button type="button" className="cloak-btn-secondary" disabled={busy} onClick={() => setLegalModalOpen(false)}>Close</button>
                {!legalStatus.accepted && <button type="button" data-testid="cloak-tm-legal-accept-submit" className="cloak-btn-primary" disabled={busy || !legalHumanChecked || !hasVaultKey} onClick={() => void handleAcceptLegal()}>Sign &amp; Accept Legal Bundle</button>}
              </div>
            </>
          ) : <p className="text-sec">Loading current legal bundle…</p>}
        </div>
      </Modal>

      <Modal open={Boolean(recoveryCodeModal)} title="Save One-Time Account Recovery Code" subtitle="Taskmarket displays this recovery code ONLY ONCE. Save it offline before closing." onClose={() => { if (recoverySavedAck) setRecoveryCodeModal(null); }}>
        {recoveryCodeModal && (
          <div data-testid="cloak-tm-recovery-code-modal" className="space-y-3 text-[12.5px]">
            <AlertBanner tone="warn" title="One-time secret — cannot be recovered later">
              <p>Chain {recoveryCodeModal.chainId} withdrawal address set to <span className="font-mono-cloak">{recoveryCodeModal.address}</span>.</p>
            </AlertBanner>
            <SubtlePanel className="flex items-center justify-between gap-2">
              <span className="font-mono-cloak text-[13px] font-bold break-all">{recoveryCodeModal.code}</span>
              <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1 py-1 text-[11.5px]" onClick={() => { void navigator.clipboard.writeText(recoveryCodeModal.code); onAnnounce("Copied one-time recovery code"); }}><Copy className="h-3.5 w-3.5" />Copy</button>
            </SubtlePanel>
            <label className="flex items-center gap-2 text-[12px] cursor-pointer">
              <input type="checkbox" checked={recoverySavedAck} onChange={(e) => setRecoverySavedAck(e.target.checked)} />
              <span>I have safely stored this one-time recovery code.</span>
            </label>
            <div className="flex justify-end">
              <button type="button" className="cloak-btn-primary" disabled={!recoverySavedAck} onClick={() => setRecoveryCodeModal(null)}>Done</button>
            </div>
          </div>
        )}
      </Modal>

      <Modal open={Boolean(reviewOp)} title="Concrete Action Approval" subtitle={reviewOp?.approvalSummary} onClose={() => !busy && setReviewOp(null)}>
        {reviewOp && (
          <div className="space-y-3 text-[12.5px]">
            <AlertBanner tone={reviewOp.phase === "completed" ? "ok" : RECOVERABLE_PHASES.has(reviewOp.phase) ? "warn" : reviewOp.phase === "failed" ? "err" : "info"} icon={reviewOp.phase === "completed" || reviewOp.approvedByHuman ? <CheckCircle2 className="h-4 w-4" /> : <ShieldAlert className="h-4 w-4" />} title={`${reviewOp.exactEffect} (${reviewOp.phase})`}>
              <p>{reviewOp.userMessage || (reviewOpExecutable ? "Confirm the exact worker, escrow, fee ceiling, and frozen deliverable digest before dispatching." : "Operation has already moved past dispatch and cannot be re-executed.")}</p>
            </AlertBanner>
            <SubtlePanel className="space-y-1">
              <p><strong>Worker:</strong> <span className="font-mono-cloak">{reviewOp.workerAddress ?? "—"}</span></p>
              <p><strong>Escrow:</strong> {formatMicroUsd(reviewOp.escrowMicroUsd)} · <strong>Fee ceiling:</strong> {formatMicroUsd(reviewOp.feeCeilingMicroUsd)} · <strong>Max authorized spend:</strong> {formatMicroUsd(reviewOp.approvedMaxMicroUsd)}</p>
              <p><strong>Frozen SHA-256:</strong> <span className="font-mono-cloak">{reviewOp.approvedArtifactSha256 ?? (reviewOp.artifactId ? "Frozen on approval" : "N/A")}</span></p>
              <p><strong>Idempotency key:</strong> <span className="font-mono-cloak">{reviewOp.idempotencyKey}</span></p>
              {reviewOp.paymentTxHash && <p><strong>Tx hash:</strong> <span className="font-mono-cloak break-all">{reviewOp.paymentTxHash}</span></p>}
            </SubtlePanel>
            {needsOwnerGate && (
              <SubtlePanel className="space-y-2">
                <div className="flex items-center justify-between gap-2"><span className="text-[12px] font-semibold">Financial Owner Confirmation Gate</span><StatusPill tone={ownerGateSatisfied ? "green" : "amber"}>{ownerGateSatisfied ? "Confirmed" : "Required"}</StatusPill></div>
                <div className="flex flex-wrap items-center gap-2">
                  <button type="button" data-testid="cloak-tm-hold-confirm" disabled={ownerVerified} onPointerDown={startHoldConfirm} onPointerUp={stopHoldConfirm} onPointerLeave={stopHoldConfirm} onKeyDown={(e) => { if (e.repeat) return; if (e.key === " " || e.key === "Enter") startHoldConfirm(); }} onKeyUp={stopHoldConfirm} className="cloak-btn-secondary">
                    {ownerVerified ? "Owner Confirmed ✓" : holdPct > 0 ? `Holding… ${holdPct}%` : "Hold to Confirm (0.8s)"}
                  </button>
                  <input data-testid="cloak-tm-confirm-input" className="cloak-input flex-1 text-[12px]" placeholder='Or type "CONFIRM"' value={confirmText} onChange={(e) => setConfirmText(e.target.value)} />
                </div>
              </SubtlePanel>
            )}
            <div className="flex items-center justify-between gap-2 text-[12px]">
              <span className="text-sec">Signer: {hasVaultKey ? <span className="font-mono-cloak text-ink">{walletAddr}</span> : "No vault wallet configured"}</span>
              <StatusPill tone={hasVaultKey ? "green" : "amber"}>{hasVaultKey ? "Vault-Sealed Signer" : "Create Wallet First"}</StatusPill>
            </div>
            <div className="flex justify-end gap-2">
              <button type="button" className="cloak-btn-secondary" disabled={busy} onClick={() => setReviewOp(null)}>Close</button>
              {/* Bug 31.1: NEVER allow re-executing an already completed/reconciling/failed/cancelled op! */}
              {reviewOp.phase === "prepared" && <button type="button" data-testid="cloak-tm-approve-only" className="cloak-btn-secondary" disabled={busy || !ownerGateSatisfied} onClick={() => void handleApproveExec(false)}><ShieldCheck aria-hidden="true" className="mr-1 inline h-3.5 w-3.5" />Approve Only</button>}
              {reviewOpExecutable && <button type="button" data-testid="cloak-tm-approve-exec" className="cloak-btn-primary" disabled={busy || !ownerGateSatisfied || !hasVaultKey} onClick={() => void handleApproveExec(true)}>{reviewOp.phase === "approved" ? "Execute Now" : "Approve & Execute"}</button>}
              {RECOVERABLE_PHASES.has(reviewOp.phase) && <button type="button" className="cloak-btn-primary" disabled={busy} onClick={async () => { const r = await act<TaskmarketOperationDto>("retry_op", { opId: reviewOp.opId }, "Reconciled operation"); if (r) setReviewOp(r); }}>Resume / Reconcile</button>}
            </div>
          </div>
        )}
      </Modal>
    </div>
  );
}
