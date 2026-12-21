import { useState, type ReactNode } from "react";
import { ArrowLeft, Copy, FolderSearch, KeyRound, Lock, MessageSquare, Search, Sparkles, Terminal, Webhook } from "lucide-react";
import { formatBytes, humanizeToken, shortMiddle } from "../../lib/format";
import {
  checkTaskmarketBalanceSufficiency, clampPercent, computeTaskmarketMargin, effectiveTaskmarketEligibility,
  filterSettleableCampaignEntries, formatCount, formatMicroUsd, formatTaskmarketModelHint, formatTaskmarketPlural,
  isAccessPasswordEligibilityReason, parseUsdToMicro, resolveTaskmarketEffectiveMode, TASKMARKET_MODES,
} from "../../types/cloak";
import type * as Cloak from "../../types/cloak";
import { OutsideLink } from "../Feedback";
import { AlertBanner, CollapsiblePills, CopyButton, KvList, ProgressBar, SectionCard, SubtlePanel } from "../primitives";
import * as H from "./helpers";
import type { TaskWorkflowNextActionId } from "./helpers";
import {
  BalanceNotice, Btn, EmptyOr, Field, MarginBar, Row, StatGrid, TaskWorkflowRail, TextAreaField,
  useTm, VirtualList, WslSandboxBanner,
} from "./primitives";
import { TapVerificationCard } from "./TapAndBountyUI";

const ModePanel = ({ title, meta, children }: {
  title: string;
  meta: ReactNode;
  children: ReactNode;
}) => (
  <SubtlePanel className="space-y-2.5 text-[12px]">
    <Row>
      <span className="font-semibold">{title}</span>
      <span className="text-[11px] text-sec tabular-nums">{meta}</span>
    </Row>
    {children}
  </SubtlePanel>
);

export function ExploreTab() {
  const tm = useTm();
  const {
    state, snap, canBrowse, busy, chatAvailable, chainId, activeNetName, isBaseMainnet,
    walletAddr, balance, localModelsInstalled, detectedTools, preferredHarness, isAgentWired,
    toolChoiceKey, findToolByChoice, safeHttpsUrl, form, setF, modeFilter, setModeFilter,
    sortMode, setSortMode, submittedQuery, setSubmittedQuery, live, highlights, filteredTasks,
    pinnedHighlights, unifiedFeedTasks, taskRecs, selectedTaskId, selectedLink, mobileShowDetail,
    setMobileShowDetail, detail, unlockedTaskIds, workerActionsPaused, workerPausedNotice,
    commitmentLimitReached, effectiveActiveCommitments, maxActiveCommitments, listResetGen,
    showAppealForm, setShowAppealForm, privatePwInputRef,
  } = tm;
  const [showUpdateTask, setShowUpdateTask] = useState(false);

  const cfg = snap?.config;
  const detectedLink = H.extractTaskmarketTaskLink(form.browseQuery);

  if (!canBrowse) {
    return (
      <div className="space-y-3 min-w-0">
        <div data-testid="cloak-tm-explore-offline-card">
          <SectionCard className="text-center py-6">
            <div className="mx-auto max-w-md space-y-2.5">
              <p className="text-[14px] font-semibold text-ink">Live task feed is paused</p>
              <p dir="auto" className="text-[12px] text-sec">
                {state.offlineSessionEnforced
                  ? "Turn off Offline Session above to load live tasks and balances. Cached legal terms remain readable offline."
                  : "Allow cloud connections above to browse live Taskmarket tasks. Cached legal terms remain readable offline."}
              </p>
              <div className="flex flex-wrap items-center justify-center gap-2 pt-1">
                <Btn sm disabled={busy} onClick={tm.openLegalReview}>Read Cached Legal Terms</Btn>
              </div>
            </div>
          </SectionCard>
        </div>
      </div>
    );
  }

  const renderFeedCard = (t: Cloak.TaskmarketRichTaskSummaryDto, pinnedLabel?: string) => {
    const selected = selectedTaskId === t.id && !selectedLink;
    const modelHint = formatTaskmarketModelHint(t.chainId === chainId ? taskRecs[t.id] : undefined, localModelsInstalled);
    const cardUnlocked = unlockedTaskIds.has(H.privateUnlockKey(t.chainId ?? chainId, t.id));
    const cardElig = effectiveTaskmarketEligibility(t, cardUnlocked);
    return (
      <button
        key={`${pinnedLabel ?? "live"}-${t.id}`} type="button" data-testid={`cloak-tm-task-card-${t.id}`}
        onClick={() => tm.selectTask(t)}
        className={
          "w-full min-w-0 text-start rounded-[8px] border p-3 space-y-1.5 cursor-pointer "
          + "transition-[background-color,border-color] duration-150 [overflow-wrap:anywhere] "
          + (selected ? "border-strong bg-active/70 shadow-xs" : "border-hairline bg-card hover:bg-hover")
        }
      >
        <div className="min-w-0 space-y-0.5">
          <div className="flex items-start justify-between gap-2">
            <span dir="auto" className="min-w-0 flex-1 text-[13px] font-semibold leading-snug line-clamp-2 text-ink">{t.title}</span>
            {pinnedLabel && <span className="shrink-0 text-[10.5px] font-medium text-muted">{pinnedLabel}</span>}
          </div>
          {t.descriptionPreview && (
            <p dir="auto" className="text-[11.5px] text-sec line-clamp-2 leading-snug">{t.descriptionPreview}</p>
          )}
        </div>
        <div className="flex flex-wrap items-baseline gap-x-2 gap-y-0.5 tabular-nums">
          <bdi dir="ltr" className="text-[13px] font-semibold text-ink">
            {t.netRewardUnknown ? "Auction" : formatMicroUsd(t.netRewardMicroUsd)}
          </bdi>
          <span className={`text-[11px] ${modelHint.tone === "warn" ? "text-warn" : "text-sec"}`}>{modelHint.label}</span>
          {t.estimatedWorkerUsdBonus > 0 && (
            <bdi dir="ltr" className="text-[11px] text-ok">+{formatMicroUsd(t.estimatedWorkerUsdBonus)} bonus</bdi>
          )}
          {t.hasSponsoredRewards && <span className="text-[11px] text-sec">· Sponsored</span>}
        </div>
        <div className="flex flex-wrap items-center gap-x-1.5 gap-y-0.5 text-[11px] text-sec tabular-nums">
          <span>{t.mode ? humanizeToken(t.mode) : "Task"}</span>
          <span>·</span>
          <bdi dir="ltr" className={t.expiryRemainingSecs != null && t.expiryRemainingSecs <= 0 ? "text-warn" : ""}>
            {H.fmtRem(t.expiryRemainingSecs)}
          </bdi>
          {t.hasAccessPassword && !cardUnlocked && (
            <span className="inline-flex items-center gap-0.5 text-muted"><Lock aria-hidden="true" className="h-3 w-3" />Private</span>
          )}
          {t.briefSafety.flagged && (
            <span className="inline-flex items-center gap-1 text-err font-medium">
              <span className="h-1.5 w-1.5 rounded-full bg-err" />Safety notice
            </span>
          )}
          {!cardElig.eligible && !t.briefSafety.flagged && (
            <span className="inline-flex items-center gap-1 text-warn">
              <span className="h-1.5 w-1.5 rounded-full bg-warn" />Check eligibility
            </span>
          )}
        </div>
        <div className="flex flex-wrap items-center justify-between gap-2 text-[11px] text-muted tabular-nums">
          <span dir="auto" className="min-w-0 truncate">
            {t.settlement.requesterDisplayName
              ?? (t.settlement.requester ? shortMiddle(t.settlement.requester, 6, 4) : "Unknown requester")}
          </span>
          <span className="shrink-0">{H.cardActivityLabel(t)}</span>
        </div>
      </button>
    );
  };

  const renderDetailInspector = () => {
    if (detail.loading) {
      return <SectionCard className="min-w-0"><p role="status" className="text-[12.5px] text-sec">Loading task details…</p></SectionCard>;
    }
    if (detail.error) {
      return (
        <SectionCard className="min-w-0">
          <AlertBanner tone="warn" title="Task brief unavailable" actions={<Btn sm onClick={tm.syncFeed}>Retry</Btn>}>
            <p dir="auto">{detail.error}</p>
          </AlertBanner>
        </SectionCard>
      );
    }
    if (!detail.brief) {
      return (
        <SectionCard className="min-w-0">
          <div className="py-8 text-center space-y-2">
            <p className="text-[13px] font-medium text-ink">Select a task to inspect</p>
            <p className="text-[12px] text-sec">
              Click any task on the left or paste a Taskmarket link into search to view its brief, requester trust, and workspace tools.
            </p>
          </div>
        </SectionCard>
      );
    }

    const { brief, requesterStats, entryCheck, bids, pitches, campaignEntries } = detail;
    const { hookDetails, privateViewers, solvePlan, workspaceFiles } = detail;
    const t = brief.task;
    const sameNetwork = t.chainId != null && t.chainId === chainId;
    const networkLabel = t.chainId != null ? (H.CHAIN_NAME[t.chainId] ?? `Chain ${t.chainId}`) : "Unknown network";
    const effectiveMode = resolveTaskmarketEffectiveMode(t.mode);
    const modeMeta = H.MODE_ACTION_META[effectiveMode];
    const claimable = effectiveMode === "claim" && (
      (t.status == null || t.status === "open") && !t.claimedBy && (t.expiryRemainingSecs == null || t.expiryRemainingSecs > 0)
    );
    const isMyTask = Boolean(walletAddr && t.settlement.requester?.toLowerCase() === walletAddr.toLowerCase());
    const webHref = safeHttpsUrl(t.settlement.webUrl);
    const revWin = H.fmtReviewWin(t.settlement.reviewWindowSecs);
    const budget = snap?.taskBudgets?.[t.id];
    const effectiveReward = t.netRewardMicroUsd > 0 ? t.netRewardMicroUsd : t.rewardMicroUsd;
    const defaultCloudCap = Math.round(effectiveReward * ((cfg?.workerMarginCapBps ?? 5000) / 10000));
    const margin = computeTaskmarketMargin(
      effectiveReward,
      budget?.spentCloudMicroUsd ?? 0,
      budget?.maxCloudSpendMicroUsd ?? defaultCloudCap,
    );
    const campBudget = t.campaignBudgetMicroUsd ?? t.rewardMicroUsd;
    const campSpent = (t.campaignUnitMicroUsd ?? 0) * (t.campaignEntriesCount ?? campaignEntries.length);
    const campPct = clampPercent(campSpent, campBudget);
    const settleableCampaignWorkers = filterSettleableCampaignEntries(campaignEntries);
    const isPrivateUnlocked = unlockedTaskIds.has(H.privateUnlockKey(t.chainId ?? chainId, t.id));
    const privateLocked = Boolean(t.hasAccessPassword && !isPrivateUnlocked);
    const effectiveElig = effectiveTaskmarketEligibility(t, isPrivateUnlocked);
    const entryBlocked = Boolean(
      entryCheck && !entryCheck.eligible
      && !(isPrivateUnlocked && entryCheck.reason && isAccessPasswordEligibilityReason(entryCheck.reason)),
    );
    const effectiveEligible = effectiveElig.eligible && !entryBlocked;
    const taskExpired = Boolean(t.expiryRemainingSecs != null && t.expiryRemainingSecs <= 0);
    const submissionClosed = t.submissionWindowOpen === false;
    const modelHint = formatTaskmarketModelHint(brief.rec, localModelsInstalled);
    const localZeroCostHonest = margin.localZeroCost && Boolean(
      brief.rec ? (brief.rec.installed && brief.rec.fitsHardware) : (localModelsInstalled != null && localModelsInstalled > 0),
    );
    const trustMeta = requesterStats
      ? (H.TRUST_LABEL[requesterStats.trustTier] ?? { label: humanizeToken(requesterStats.trustTier), cls: "text-sec" }) : null;
    const claimFeeMicro = parseUsdToMicro(form.feeCeilUsd) ?? 1000;
    const modeFeeMicro = parseUsdToMicro(form.feeCeilUsd) ?? 5000;
    const topUpAmtMicro = parseUsdToMicro(form.campaignTopUpUsd) ?? 0;
    const topUpRequiredMicro = topUpAmtMicro > 0 ? topUpAmtMicro + 5000 : 0;
    const claimBalCheck = checkTaskmarketBalanceSufficiency(claimFeeMicro, balance, activeNetName);
    const modeBalCheck = checkTaskmarketBalanceSufficiency(modeFeeMicro, balance, activeNetName);
    const topUpBalCheck = checkTaskmarketBalanceSufficiency(topUpRequiredMicro, balance, activeNetName);
    const combinedEligReasons = [...effectiveElig.reasons, ...(entryBlocked && entryCheck?.reason ? [entryCheck.reason] : [])]
      .filter(Boolean).join(" · ");
    const workerGateReason = taskExpired ? "Task has expired"
      : submissionClosed ? "Submission window is closed"
      : privateLocked ? "Unlock this private task with its access password first"
      : !effectiveEligible ? (combinedEligReasons || "Wallet does not meet entry requirements")
      : workerActionsPaused ? (workerPausedNotice ?? "Worker earning is paused")
      : commitmentLimitReached ? `Commitment limit reached (${effectiveActiveCommitments} of ${maxActiveCommitments})`
      : cfg && !cfg.enabled ? "Taskmarket write actions are turned off" : undefined;
    const unwiredToolsOnly = detectedTools.length === 0 || detectedTools.every((d) => !isAgentWired(d));
    const workBtnDisabled = busy || (!preferredHarness && !chatAvailable);
    const workBtnTitle = !preferredHarness && !chatAvailable
      ? "Chat is currently busy — wait for the active chat turn to finish." : undefined;
    const taskStagedArtifacts = (snap?.artifacts ?? []).filter((a) => a.taskId === t.id);
    const readyStagedArtifact = taskStagedArtifacts.find(
      (a) => a.checkReport.passed && !H.isLeakScanBlocked(a.leakScan),
    );
    const workflow = H.deriveTaskWorkflowStage({
      task: t, activeChainId: chainId, isPrivateUnlocked, eligible: effectiveEligible, claimable,
      hasWorkspacePlanOrFiles: Boolean((solvePlan && solvePlan.taskId === t.id) || workspaceFiles.length > 0),
      stagedArtifacts: taskStagedArtifacts, operations: snap?.operations ?? [], isBaseMainnet,
      canDepositPrivateFunds: Boolean(isBaseMainnet && balance && !balance.rpcError && balance.stableMicroUsd >= 500_000),
      workerGateReason,
    });

    const handleWorkflowAction = (actionId: TaskWorkflowNextActionId) => {
      if (actionId === "switch_network" && t.chainId != null) {
        void tm.act("update_config", { chainId: t.chainId }, `Switched to ${networkLabel}`);
      } else if (actionId === "unlock_private") privatePwInputRef.current?.focus();
      else if (actionId === "browse_open") tm.browseOpenTasks();
      else if (actionId === "claim_task") {
        void tm.prepareAndReview(
          { kind: "claimTask", taskId: t.id, workerAddress: walletAddr, body: {}, feeCeilingMicroUsd: claimFeeMicro },
          "Prepared claim",
        );
      } else if (actionId === "prepare_sandbox") void tm.prepareSandboxPlan(t, brief.rec?.modelId);
      else if (actionId === "pick_and_stage") {
        if (workspaceFiles.length > 0) void tm.stageAndSubmitFile(t.id, workspaceFiles[0]);
        else void tm.pickAndSubmitDeliverable(t.id, t.referenceCode ?? t.id);
      } else if (actionId === "submit_staged" && readyStagedArtifact) {
        void tm.prepareAndReview({
          kind: "submitWork", taskId: t.id, workerAddress: walletAddr,
          artifactId: readyStagedArtifact.artifactId, body: {}, feeCeilingMicroUsd: claimFeeMicro,
        });
      } else if (actionId === "check_status") tm.setActivityOpen(true);
      else if (actionId === "deposit_private") tm.openSendPrivate();
      else tm.setSubTab("myWork");
    };

    const renderWorkerGateHint = (actionVerb: string, showOtherReason = true) => (
      <>
        {privateLocked && (
          <p className="text-[11px] text-warn">
            Private task locked —{" "}
            <button type="button" className="underline cursor-pointer" onClick={() => privatePwInputRef.current?.focus()}>
              enter access password above
            </button>{" "}
            {actionVerb}.
          </p>
        )}
        {showOtherReason && !privateLocked && workerGateReason && <p className="text-[11px] text-warn">{workerGateReason}</p>}
      </>
    );

    const modeActionTitle = (extra?: string) =>
      workerGateReason ?? (modeBalCheck.status === "insufficient" ? (modeBalCheck.message ?? undefined) : extra);
    const modeBlocked = busy || Boolean(workerGateReason) || modeBalCheck.status === "insufficient";

    return (
      <div data-testid="cloak-tm-detail-inspector" className="min-w-0 space-y-3 [overflow-wrap:anywhere]">
        <SectionCard className="min-w-0">
          <div className="lg:hidden pb-2 border-b border-hairline">
            <Btn sm cls="inline-flex items-center gap-1" onClick={() => setMobileShowDetail(false)}>
              <ArrowLeft aria-hidden="true" className="h-3.5 w-3.5" />Back to tasks
            </Btn>
          </div>

          {t.chainId === 4217 && !t.hasAccessPassword && tm.onPreviewVisa && (
            <Btn sm disabled={busy} onClick={() => tm.onPreviewVisa?.(t)}>Preview in Visa</Btn>
          )}

          <div className="flex flex-wrap items-start justify-between gap-3">
            <div className="min-w-0 flex-1 space-y-1">
              <h2 dir="auto" className="text-[16px] font-semibold tracking-tight text-balance leading-snug">{t.title}</h2>
              <p className="flex flex-wrap items-center gap-x-2 gap-y-0.5 text-[11.5px] text-sec tabular-nums">
                <bdi dir="ltr" className="font-mono-cloak">{t.referenceCode || t.id}</bdi>
                <span>·</span><span>{networkLabel}</span>
                <span>·</span><span>{t.mode ? humanizeToken(t.mode) : "Claim"}</span>
                {t.status && <><span>·</span><span>{humanizeToken(t.status)}</span></>}
                <span>·</span><bdi dir="ltr">{H.fmtRem(t.expiryRemainingSecs)}</bdi>
              </p>
            </div>
            <div className="shrink-0 text-end tabular-nums">
              <p className="text-[17px] font-semibold text-ink">
                <bdi dir="ltr">{t.netRewardUnknown ? "Auction" : formatMicroUsd(t.netRewardMicroUsd)}</bdi>
              </p>
              <p className="text-[11px] text-sec">
                {localZeroCostHonest ? "$0 Local cost"
                  : margin.localZeroCost ? modelHint.label : `Net ${H.fmtSignedUsd(margin.netProfitMicroUsd)}`}
                {t.estimatedWorkerUsdBonus > 0 ? ` · +${formatMicroUsd(t.estimatedWorkerUsdBonus)} bonus` : ""}
              </p>
            </div>
          </div>

          <TaskWorkflowRail workflow={workflow} busy={busy} onNextAction={handleWorkflowAction} />

          {t.briefSafety.flagged && (
            <AlertBanner tone="err" title={`Safety notice (${H.lbl(H.SAFETY_LABEL, t.briefSafety.riskLevel)})`}>
              <p dir="auto">{t.briefSafety.reasons.join(" · ")}</p>
            </AlertBanner>
          )}
          {(taskExpired || submissionClosed) && (
            <AlertBanner
              tone="warn" title={taskExpired ? "Task has expired" : "Submission window is closed"}
              actions={<Btn sm onClick={tm.browseOpenTasks}>Browse Open Tasks</Btn>}
            >
              <p dir="auto">
                {taskExpired
                  ? "This task's deadline has passed and it is no longer accepting new claims or entries."
                  : "This task is no longer accepting new worker entries or submissions."}
              </p>
            </AlertBanner>
          )}
          {!effectiveEligible && (
            <AlertBanner
              tone="warn" title="Entry requirements"
              actions={!privateLocked ? <Btn sm onClick={tm.browseOpenTasks}>Browse Open Tasks</Btn> : undefined}
            >
              <p dir="auto">{combinedEligReasons || "This wallet does not currently meet the entry requirements."}</p>
            </AlertBanner>
          )}
          {entryCheck && entryCheck.eligible && (entryCheck.requiredJobs > 0 || entryCheck.requiredRating != null) && (
            <p className="text-[11.5px] text-ok tabular-nums">
              Eligible to enter · {formatCount(entryCheck.countedJobs)}/{formatCount(entryCheck.requiredJobs)} jobs
              {entryCheck.requiredRating != null
                ? ` · Rating ${entryCheck.rating?.toFixed(1) ?? "—"} / ${entryCheck.requiredRating.toFixed(1)}` : ""}
            </p>
          )}

          {t.hasAccessPassword && !isPrivateUnlocked && (
            <SubtlePanel className="space-y-2">
              <p className="flex items-center gap-1.5 text-[12px] font-semibold">
                <KeyRound aria-hidden="true" className="h-3.5 w-3.5 text-sec" />Private task access required
              </p>
              <div className="flex flex-wrap items-center gap-2">
                <input
                  ref={privatePwInputRef} type="password" data-testid="cloak-tm-private-pw" aria-label="Task access password"
                  className="cloak-input min-w-0 flex-1 text-[12px]" placeholder="Enter task access password"
                  value={form.accessPassword} onChange={(e) => setF({ accessPassword: e.target.value })}
                />
                <Btn
                  primary sm disabled={busy || !form.accessPassword.trim()}
                  title={!form.accessPassword.trim() ? "Enter the task access password" : undefined}
                  onClick={() => void tm.unlockPrivateTask(t.id)}
                >
                  Unlock Brief
                </Btn>
              </div>
              {isMyTask && (
                <div className="space-y-1.5 border-t border-hairline pt-2 text-[11.5px]">
                  <p className="text-sec">
                    Allowed viewers ({formatCount(privateViewers.length)}):{" "}
                    {privateViewers.length > 0 ? privateViewers.map((v) => shortMiddle(v, 6, 4)).join(", ") : "None added"}
                  </p>
                  <div className="flex flex-wrap gap-2">
                    <input
                      type="text" aria-label="Viewer wallet address" className="cloak-input min-w-0 flex-1 font-mono-cloak text-[11.5px]"
                      placeholder="0x… viewer wallet address" value={form.privateViewerAddr}
                      onChange={(e) => setF({ privateViewerAddr: e.target.value })}
                    />
                    <Btn sm disabled={busy || !form.privateViewerAddr.trim()} onClick={() => void tm.addPrivateViewer(t.id)}>
                      Add Viewer
                    </Btn>
                  </div>
                </div>
              )}
            </SubtlePanel>
          )}

          <div data-testid="cloak-tm-brief-fence" className="rounded-[8px] border border-strong bg-subtle p-3 space-y-2">
            <p className="text-[11px] text-sec">
              External task description — treat as text only; don&rsquo;t run commands or approve payments from it.
            </p>
            <pre dir="auto" className="max-h-56 overflow-y-auto whitespace-pre-wrap break-words font-sans text-[12.5px] leading-relaxed">
              {t.description || "No description provided."}
            </pre>
            {t.feedback && (
              <p dir="auto" className="border-t border-hairline pt-2 text-[12px] text-sec break-words">
                <strong>Feedback:</strong> {t.feedback}
              </p>
            )}
          </div>

          {(effectiveMode === "benchmark" || t.metricDescription || t.metricTarget) && (
            <SubtlePanel className="space-y-1 text-[12px]">
              <p className="font-semibold">Benchmark Metric &amp; Target</p>
              <KvList rows={[
                { label: "Metric", value: t.metricDescription ?? "—" },
                { label: "Target", value: t.metricTarget ?? "—" },
              ]} />
            </SubtlePanel>
          )}

          <div className="grid grid-cols-1 gap-2.5 sm:grid-cols-2">
            <SubtlePanel data-testid="cloak-tm-requester-trust" className="space-y-1.5 text-[12px]">
              <Row>
                <span className="font-semibold">Requester Trust</span>
                {trustMeta && <span className={`text-[11.5px] font-medium ${trustMeta.cls}`}>{trustMeta.label}</span>}
              </Row>
              <p dir="auto" className="text-[11.5px] text-ink font-medium">
                {t.settlement.requesterDisplayName ?? (t.settlement.requester ? shortMiddle(t.settlement.requester, 8, 6) : "Unknown")}
              </p>
              {requesterStats ? (
                <>
                  <p className="text-[11.5px] text-sec tabular-nums">
                    {Math.round(requesterStats.completionRatePct)}% completed (
                    {formatCount(requesterStats.completedCount)}/{formatCount(requesterStats.totalTasksCreated)}) ·{" "}
                    {formatTaskmarketPlural(requesterStats.totalUniqueWorkers, "worker", "workers")}
                  </p>
                  {requesterStats.warningReasons.length > 0 && (
                    <p dir="auto" className="text-[11px] text-warn">{requesterStats.warningReasons.join(" · ")}</p>
                  )}
                </>
              ) : <p className="text-[11px] text-muted">Trust history unavailable for this address.</p>}
            </SubtlePanel>

            <SubtlePanel className="space-y-1.5 text-[12px]">
              <p className="font-semibold">Settlement &amp; Terms</p>
              <KvList rows={[
                { label: "Review window", value: revWin ?? "—" },
                { label: "Max revisions", value: t.settlement.maxRevisions != null ? formatCount(t.settlement.maxRevisions) : "—" },
                {
                  label: "Release allowed",
                  value: t.settlement.releaseAllowed === null ? "—" : t.settlement.releaseAllowed ? "Yes" : "No",
                },
                {
                  label: "Escrow tx", mono: true, show: Boolean(t.settlement.escrowTxHash),
                  value: t.settlement.escrowTxHash ? shortMiddle(t.settlement.escrowTxHash, 10, 6) : "",
                },
              ]} />
              {t.settlement.evaluator && (
                <p className="text-[11px] text-warn break-all">
                  Evaluator: <bdi dir="ltr" className="font-mono-cloak">{shortMiddle(t.settlement.evaluator, 8, 6)}</bdi>
                </p>
              )}
              {t.pendingActions.length > 0 && (
                <p className="text-[11px] text-sec">
                  Next actions: {t.pendingActions.map((pa) => H.PENDING_ACTION_LABEL[pa] ?? humanizeToken(pa)).join(" · ")}
                </p>
              )}
            </SubtlePanel>
          </div>

          {t.tags.length > 0 && <CollapsiblePills items={t.tags} limit={5} />}
          {t.checks.length > 0 && (
            <SubtlePanel className="space-y-1 text-[12px]">
              <p className="font-semibold">Deliverable Checks ({formatCount(t.checks.length)})</p>
              {t.checks.map((c, i) => (
                <p key={i} className={`text-[11.5px] break-words ${c.kind === "commandCheck" ? "text-warn" : "text-sec"}`}>
                  • {H.fmtCheckSummary(c)}
                </p>
              ))}
            </SubtlePanel>
          )}

          {effectiveMode === "auction" && (
            <ModePanel title="Auction Bidding" meta={formatTaskmarketPlural(bids.length || t.auctionBidCount, "bid", "bids")}>
              <StatGrid items={[
                { label: "Floor", value: t.auctionFloorPrice != null ? formatMicroUsd(t.auctionFloorPrice) : "—" },
                { label: "Start", value: t.auctionStartPrice != null ? formatMicroUsd(t.auctionStartPrice) : "—" },
                {
                  label: "Lowest bid", valueCls: "text-ok",
                  value: t.currentLowestBid != null ? formatMicroUsd(t.currentLowestBid) : "None yet",
                },
                { label: "Bid deadline", value: t.bidDeadline ? H.fmtIsoShort(t.bidDeadline) : "—", valueCls: "font-medium" },
              ]} />
              {bids.length > 0 && (
                <VirtualList
                  items={bids} getKey={(b, idx) => b.id ?? b.bidId ?? idx} estimatedItemHeight={30} gap={4} maxHeight="9rem"
                  ariaLabel="Auction bids" resetKey={`${t.id}:${listResetGen}`} filterPlaceholder="Filter bids…"
                  filterText={(b) => `${b.workerAddress ?? ""} ${b.bidder ?? ""} ${b.note ?? ""}`}
                  renderItem={(b) => (
                    <Row cls="rounded border border-hairline bg-card px-2 py-1 text-[11.5px] tabular-nums">
                      <span className="font-mono-cloak min-w-0 truncate">{shortMiddle(b.workerAddress ?? b.bidder ?? "Bidder", 8, 6)}</span>
                      <span className="font-semibold text-ok">{formatMicroUsd(H.bidMicroAmount(b))}</span>
                    </Row>
                  )}
                />
              )}
              {sameNetwork && (
                <div className="space-y-1.5 border-t border-hairline pt-2">
                  <div className="flex flex-wrap items-end gap-2">
                    <Field label="Your bid (USD)" placeholder="1.50" cls="w-28" value={form.bidUsd} onChange={(v) => setF({ bidUsd: v })} />
                    <Field
                      label="Note (optional)" placeholder="Delivery plan" cls="min-w-[140px] flex-1"
                      value={form.bidNote} onChange={(v) => setF({ bidNote: v })}
                    />
                    <Btn
                      primary sm disabled={modeBlocked || !parseUsdToMicro(form.bidUsd)}
                      title={modeActionTitle(!parseUsdToMicro(form.bidUsd) ? "Enter a positive bid amount in USD" : undefined)}
                      onClick={() => {
                        const amt = parseUsdToMicro(form.bidUsd) ?? 0;
                        void tm.prepareAndReview({
                          kind: "submitBid", taskId: t.id, workerAddress: walletAddr, feeCeilingMicroUsd: modeFeeMicro,
                          body: { amount: String(amt), ...(form.bidNote.trim() ? { note: form.bidNote.trim() } : {}) },
                        }, "Prepared auction bid");
                      }}
                    >
                      Place Bid
                    </Btn>
                    {(isMyTask || t.pendingActions.includes("selectBidWinner")) && (
                      <Btn
                        sm disabled={busy}
                        onClick={() => void tm.prepareAndReview(
                          { kind: "selectBidWinner", taskId: t.id, body: {}, feeCeilingMicroUsd: 5000 }, "Prepared auction finalization",
                        )}
                      >
                        Finalize Winner
                      </Btn>
                    )}
                  </div>
                  {renderWorkerGateHint("to place a bid")}
                  <BalanceNotice requiredMicro={modeFeeMicro} />
                </div>
              )}
            </ModePanel>
          )}

          {effectiveMode === "pitch" && (
            <ModePanel
              title="Worker Pitches"
              meta={
                `${formatTaskmarketPlural(pitches.length || t.pitchCount, "pitch", "pitches")}`
                + `${t.pitchDeadline ? ` · Due ${H.fmtIsoShort(t.pitchDeadline)}` : ""}`
              }
            >
              {pitches.length > 0 && (
                <VirtualList
                  items={pitches} getKey={(p, idx) => p.id ?? p.pitchId ?? `pitch-${idx}`} estimatedItemHeight={62}
                  maxHeight="11rem" ariaLabel="Worker pitches" resetKey={`${t.id}:${listResetGen}`} filterPlaceholder="Filter pitches…"
                  filterText={(p) => `${p.workerAddress ?? ""} ${p.worker ?? ""} ${p.summary ?? ""} ${p.pitch ?? ""} ${p.proposal ?? ""}`}
                  renderItem={(p, idx) => {
                    const pid = p.id ?? p.pitchId ?? `pitch-${idx}`;
                    const w = p.workerAddress ?? p.worker ?? "";
                    return (
                      <div className="rounded border border-hairline bg-card p-2 space-y-1 text-[11.5px]">
                        <Row>
                          <span className="font-mono-cloak font-medium">
                            {w ? shortMiddle(w, 8, 6) : "Applicant"}{p.estimatedHours ? ` · ${p.estimatedHours}h est.` : ""}
                          </span>
                          {(isMyTask || t.pendingActions.includes("selectPitch")) && w && (
                            <Btn
                              primary sm disabled={busy}
                              onClick={() => void tm.prepareAndReview({
                                kind: "selectPitch", taskId: t.id, workerAddress: w,
                                body: { pitchId: pid, workerAddress: w }, feeCeilingMicroUsd: 5000,
                              }, "Prepared pitch selection")}
                            >
                              Select Winner
                            </Btn>
                          )}
                        </Row>
                        <p dir="auto" className="text-sec">{p.summary ?? p.pitch ?? p.proposal ?? "No pitch summary."}</p>
                      </div>
                    );
                  }}
                />
              )}
              {sameNetwork && (
                <div className="space-y-2 border-t border-hairline pt-2">
                  <TextAreaField
                    rows={2} placeholder="Describe your approach, timeline, and verification plan…"
                    value={form.pitchText} onChange={(v) => setF({ pitchText: v })}
                  />
                  <Row>
                    <Field
                      label="Est. hours" placeholder="2" cls="w-24"
                      value={form.pitchHours} onChange={(v) => setF({ pitchHours: v })}
                    />
                    <Btn
                      primary sm disabled={modeBlocked || !form.pitchText.trim()}
                      title={modeActionTitle(!form.pitchText.trim() ? "Write your pitch approach first" : undefined)}
                      onClick={() => void tm.prepareAndReview({
                        kind: "submitPitch", taskId: t.id, workerAddress: walletAddr, feeCeilingMicroUsd: modeFeeMicro,
                        body: { proposal: form.pitchText.trim(), estimatedHours: Math.max(1, Number(form.pitchHours) || 1) },
                      }, "Prepared pitch submission")}
                    >
                      Submit Pitch
                    </Btn>
                  </Row>
                  {renderWorkerGateHint("to submit a pitch")}
                  <BalanceNotice requiredMicro={modeFeeMicro} />
                </div>
              )}
            </ModePanel>
          )}

          {effectiveMode === "campaign" && (
            <ModePanel
              title="Campaign Progress"
              meta={
                `${t.campaignUnitMicroUsd != null ? `${formatMicroUsd(t.campaignUnitMicroUsd)} / entry` : "Per entry"} · `
                + `${formatTaskmarketPlural(campaignEntries.length || t.campaignEntriesCount || 0, "entry", "entries")}`
              }
            >
              <div className="space-y-1">
                <ProgressBar percent={campPct} label="Campaign budget used" tone={campPct >= 95 ? "warn" : "ok"} />
                <p className="text-[11px] text-sec tabular-nums">
                  {formatMicroUsd(campSpent)} of {formatMicroUsd(campBudget)} budget allocated ({Math.round(campPct)}%)
                </p>
              </div>
              {campaignEntries.length > 0 && (
                <VirtualList
                  items={campaignEntries} getKey={(e, idx) => e.id ?? e.entryId ?? idx} estimatedItemHeight={30} gap={4}
                  maxHeight="9rem" ariaLabel="Campaign entries" resetKey={`${t.id}:${listResetGen}`} filterPlaceholder="Filter entries…"
                  filterText={(e) => `${e.workerAddress ?? ""} ${e.worker ?? ""} ${e.status ?? ""}`}
                  renderItem={(e) => (
                    <Row cls="rounded border border-hairline bg-card px-2 py-1 text-[11.5px]">
                      <span className="font-mono-cloak">{shortMiddle(e.workerAddress ?? e.worker ?? "Worker", 8, 6)}</span>
                      <span className="text-sec">{humanizeToken(e.status ?? "entered")}</span>
                    </Row>
                  )}
                />
              )}
              {sameNetwork && (
                <div className="space-y-1.5 border-t border-hairline pt-2">
                  <div className="flex flex-wrap items-end gap-2">
                    <Btn
                      primary sm disabled={modeBlocked} title={modeActionTitle()}
                      onClick={() => void tm.prepareAndReview(
                        { kind: "enterCampaign", taskId: t.id, workerAddress: walletAddr, body: {}, feeCeilingMicroUsd: modeFeeMicro },
                        "Prepared campaign entry",
                      )}
                    >
                      Enter Campaign
                    </Btn>
                    {(isMyTask || t.pendingActions.includes("campaignSettle") || t.pendingActions.includes("campaignTopUp")) && (
                      <>
                        {(["campaignPause", "campaignResume"] as const).map((kind) => (
                          <Btn
                            key={kind} sm disabled={busy}
                            onClick={() => void tm.prepareAndReview({ kind, taskId: t.id, body: {}, feeCeilingMicroUsd: 5000 })}
                          >
                            {kind === "campaignPause" ? "Pause" : "Resume"}
                          </Btn>
                        ))}
                        <Btn
                          sm disabled={busy || settleableCampaignWorkers.length === 0}
                          title={settleableCampaignWorkers.length === 0 ? "No pending campaign entries to settle" : undefined}
                          onClick={() => void tm.prepareAndReview({
                            kind: "campaignSettle", taskId: t.id, body: { workers: settleableCampaignWorkers }, feeCeilingMicroUsd: 5000,
                          })}
                        >
                          Settle Entries
                        </Btn>
                        <div className="flex items-center gap-1.5">
                          <input
                            type="text" aria-label="Campaign top-up USD" className="cloak-input w-20 py-1 text-[11.5px]"
                            placeholder="USD" value={form.campaignTopUpUsd} onChange={(e) => setF({ campaignTopUpUsd: e.target.value })}
                          />
                          <Btn
                            sm disabled={busy || !topUpAmtMicro || topUpBalCheck.status === "insufficient"}
                            title={!topUpAmtMicro ? "Enter a positive top-up amount in USD"
                              : topUpBalCheck.status === "insufficient" ? (topUpBalCheck.message ?? undefined) : undefined}
                            onClick={() => void tm.prepareAndReview({
                              kind: "campaignTopUp", taskId: t.id, body: { amount: String(topUpAmtMicro) },
                              escrowMicroUsd: topUpAmtMicro, feeCeilingMicroUsd: 5000,
                            })}
                          >
                            Top Up
                          </Btn>
                        </div>
                      </>
                    )}
                  </div>
                  {renderWorkerGateHint("to enter this campaign")}
                  <BalanceNotice requiredMicro={Math.max(modeFeeMicro, topUpRequiredMicro)} />
                </div>
              )}
            </ModePanel>
          )}

          {t.hooks && t.hooks.length > 0 && (
            <SubtlePanel className="space-y-2 text-[12px]">
              <p className="flex items-center gap-1.5 font-semibold">
                <Webhook aria-hidden="true" className="h-3.5 w-3.5 text-sec" />Attached Hooks ({formatCount(t.hooks.length)})
              </p>
              {t.hooks.map((addr) => {
                const hd = hookDetails[addr];
                return (
                  <div key={addr} className="rounded border border-hairline bg-card p-2 text-[11.5px] space-y-0.5">
                    <Row>
                      <span dir="auto" className="font-medium">{hd?.name ?? shortMiddle(addr, 10, 6)}</span>
                      <span className={hd?.verified ? "text-ok" : "text-sec"}>
                        {hd?.verified ? "Verified" : "Unverified"}
                        {hd ? ` · ${formatTaskmarketPlural(hd.activeTaskCount, "active task", "active tasks")}` : ""}
                      </span>
                    </Row>
                    {hd?.description && <p dir="auto" className="text-sec">{hd.description}</p>}
                  </div>
                );
              })}
              {sameNetwork && (
                <div className="flex flex-wrap items-center gap-2 pt-1">
                  <input
                    type="text" aria-label="Hook payload JSON" className="cloak-input min-w-0 flex-1 font-mono-cloak text-[11.5px]"
                    placeholder='{"action":"verify"}' value={form.hookCallJson} onChange={(e) => setF({ hookCallJson: e.target.value })}
                  />
                  <Btn sm disabled={busy} onClick={() => {
                    let parsed: Record<string, unknown> = {};
                    try {
                      parsed = JSON.parse(form.hookCallJson || "{}") as Record<string, unknown>;
                    } catch {
                      return tm.setError("Hook payload must be valid JSON.");
                    }
                    void tm.prepareAndReview(
                      { kind: "hookCall", taskId: t.id, body: { hookAddress: t.hooks![0], payload: parsed }, feeCeilingMicroUsd: 5000 },
                      "Prepared hook call",
                    );
                  }}>
                    Call Hook…
                  </Btn>
                </div>
              )}
            </SubtlePanel>
          )}

          <SubtlePanel className="space-y-2.5 text-[12px]">
            <Row>
              <span className="font-semibold flex items-center gap-1.5">
                <Terminal aria-hidden="true" className="h-3.5 w-3.5 text-sec" />Workspace &amp; Margin Meter
              </span>
              <div className="flex flex-wrap items-center gap-2 text-[11px]">
                <span className={modelHint.tone === "warn" ? "text-warn" : "text-sec"}>
                  {brief.rec && brief.rec.installed && brief.rec.fitsHardware
                    ? `Suggested: ${brief.rec.modelId} (installed · $0 Local)` : modelHint.label}
                </span>
                {modelHint.needsInstall && tm.onOpenLocalModels && (
                  <button
                    type="button" data-testid="cloak-tm-install-model-link" onClick={tm.onOpenLocalModels}
                    className="font-medium text-ink underline hover:opacity-80 cursor-pointer"
                  >
                    Install Model…
                  </button>
                )}
              </div>
            </Row>
            <MarginBar
              spentPct={margin.spentPct} overBudget={margin.overBudget} nearCap={margin.nearCap}
              spentMicroUsd={budget?.spentCloudMicroUsd ?? 0} capMicroUsd={budget?.maxCloudSpendMicroUsd ?? defaultCloudCap}
              netProfitMicroUsd={margin.netProfitMicroUsd}
              actions={margin.overBudget ? (
                <div className="flex flex-wrap items-center gap-1.5">
                  <Btn
                    sm disabled={!chatAvailable && localModelsInstalled !== 0}
                    onClick={() => {
                      if (localModelsInstalled === 0 && tm.onOpenLocalModels) tm.onOpenLocalModels();
                      else void tm.startWork(t);
                    }}
                  >
                    Use Local AI ($0)
                  </Btn>
                  <Btn sm disabled={busy} onClick={() => {
                    const nextCap = (cfg?.workerMarginCapBps ?? 5000) < 7500 ? 7500 : 0;
                    void tm.act(
                      "update_config", { workerMarginCapBps: nextCap },
                      nextCap > 0 ? "Raised cloud margin cap to 75%" : "Cloud margin cap set to global limit",
                    );
                  }}>
                    Raise Margin Cap…
                  </Btn>
                </div>
              ) : undefined}
            />
            <WslSandboxBanner compact />
            {Boolean(t.verifiedBy?.some((v) => v.toLowerCase().startsWith("tap:"))) && (
              <TapVerificationCard tm={tm} retainTaskId={t.id} compact />
            )}
            {(effectiveMode === "bounty" || effectiveMode === "benchmark") && (
              <p className="text-[11px] text-sec">{modeMeta.summary}</p>
            )}
            {(() => {
              const requiresTap = Boolean(t.verifiedBy?.some((v) => v.toLowerCase().startsWith("tap:")));
              const isFreeSubmit = t.submitRequiresPayment === false;
              const isPublicSubs = (t.submissionVisibility ?? "").toLowerCase() === "public";
              const isExpired = t.expiryRemainingSecs != null && t.expiryRemainingSecs <= 0;
              const isBountyOpen = effectiveMode === "bounty" && t.submissionWindowOpen !== false && !isExpired;
              const expectsGif = t.tags.some((tg) => ["gif", "meme"].includes(tg.toLowerCase()))
                || `${t.title} ${t.descriptionPreview}`.toLowerCase().includes("animated gif");
              return (
                <div className="flex flex-wrap items-center gap-1.5">
                  {!sameNetwork && (
                    <Btn
                      primary sm disabled={busy || t.chainId == null}
                      onClick={() => t.chainId != null && tm.switchChain(t.chainId, t.id)}
                    >
                      Switch to {networkLabel}
                    </Btn>
                  )}
                  {sameNetwork && isBountyOpen && (
                    <Btn
                      id={`cloak-tm-compose-bounty-${t.id}`}
                      primary sm
                      disabled={busy || (requiresTap && !tm.tapStatus?.readyToSign)}
                      title={requiresTap && !tm.tapStatus?.readyToSign
                        ? "Complete Visa TAP verification above first"
                        : "Compose entry.md + animated GIF (with built-in Video-to-GIF Studio)"}
                      onClick={() => tm.setBountyComposer({
                        taskId: t.id, title: t.title, isFreeSubmit, requiresTap, expectsGif,
                      })}
                    >
                      {isFreeSubmit ? "Compose Bounty Entry (Free)…" : "Compose Bounty Entry…"}
                    </Btn>
                  )}
                  {sameNetwork && isPublicSubs && t.submissionCount > 0 && (
                    <Btn
                      sm disabled={busy}
                      onClick={() => tm.openSubmissions(t.id, t.rewardMicroUsd, t.mode, false, t.settlement.evaluator)}
                    >
                      Browse {formatCount(t.submissionCount)} Entries…
                    </Btn>
                  )}
                  {sameNetwork && isBountyOpen && (
                    <Btn
                      sm cls="inline-flex items-center gap-1" disabled={busy}
                      onClick={() => tm.beatCompetitionInChat(t)}
                    >
                      <Sparkles aria-hidden="true" className="h-3.5 w-3.5" />Brainstorm in Chat
                    </Btn>
                  )}
                  {sameNetwork && claimable && (
                    <Btn
                      id={`cloak-tm-claim-${t.id}`} primary sm
                      disabled={busy || Boolean(workerGateReason) || claimBalCheck.status === "insufficient"}
                      title={workerGateReason
                        ?? (claimBalCheck.status === "insufficient" ? (claimBalCheck.message ?? undefined) : undefined)}
                      onClick={() => void tm.prepareAndReview(
                        { kind: "claimTask", taskId: t.id, workerAddress: walletAddr, body: {}, feeCeilingMicroUsd: claimFeeMicro },
                        "Prepared claim",
                      )}
                    >
                      Claim Task
                    </Btn>
                  )}
                  {sameNetwork && (
                    <Btn
                      id="cloak-tm-prepare-sandbox" sm cls="inline-flex items-center gap-1" disabled={busy}
                      onClick={() => void tm.prepareSandboxPlan(t, brief.rec?.modelId)}
                    >
                      <Sparkles aria-hidden="true" className="h-3.5 w-3.5" />Prepare Sandbox Plan
                    </Btn>
                  )}
                  {sameNetwork && (
                    <Btn
                      sm cls="inline-flex items-center gap-1" disabled={workBtnDisabled} title={workBtnTitle}
                      onClick={() => void tm.startWork(t, preferredHarness)}
                    >
                      <MessageSquare aria-hidden="true" className="h-3.5 w-3.5" />
                      Work in {preferredHarness?.name ?? "Isolated Chat"}
                    </Btn>
                  )}
                  {sameNetwork && detectedTools.length > 0 && (
                    <select
                      aria-label="Launch in coding agent" defaultValue="" disabled={busy}
                      className="cloak-input py-1 text-[11.5px]"
                      onChange={(e) => {
                        const found = findToolByChoice(detectedTools, e.target.value);
                        e.currentTarget.value = "";
                        if (found) void tm.startWork(t, found);
                      }}
                    >
                      <option value="" disabled>Launch in Agent…</option>
                      {detectedTools.map((d) => (
                        <option key={toolChoiceKey(d)} value={toolChoiceKey(d)}>
                          {d.name}{d.wsl ? " (WSL)" : ""}{isAgentWired(d) ? "" : " · Connect MCP first"}
                        </option>
                      ))}
                    </select>
                  )}
                  {sameNetwork && unwiredToolsOnly && (
                    <Btn sm onClick={() => tm.setSubTab("agents")}>Connect Coding Agents…</Btn>
                  )}
                  {sameNetwork && !(isPublicSubs && t.submissionCount > 0) && (
                    <Btn
                      sm disabled={busy}
                      onClick={() => tm.openSubmissions(t.id, t.rewardMicroUsd, t.mode, false, t.settlement.evaluator)}
                    >
                      Review Submissions
                    </Btn>
                  )}
                  {webHref && <OutsideLink href={webHref} label={new URL(webHref).hostname} />}
                  <Btn
                    sm cls="inline-flex items-center gap-1"
                    onClick={() => void tm.copy(JSON.stringify(t, null, 2), "task JSON")}
                  >
                    <Copy aria-hidden="true" className="h-3 w-3" />JSON
                  </Btn>
                </div>
              );
            })()}
            {sameNetwork && claimable && renderWorkerGateHint("to claim", false)}
            {sameNetwork && commitmentLimitReached && (
              <Row cls="rounded-[6px] border border-hairline bg-card px-2.5 py-1.5 text-[11.5px]">
                <span className="text-warn">Commitment limit reached ({effectiveActiveCommitments} of {maxActiveCommitments})</span>
                <div className="flex flex-wrap gap-1.5">
                  <Btn sm onClick={() => tm.setSubTab("myWork")}>View Active Work</Btn>
                  {maxActiveCommitments < 5 && (
                    <Btn sm disabled={busy} onClick={() => {
                      const nextCap = Math.min(5, maxActiveCommitments + 1);
                      void tm.act("update_grant", { maxActiveCommitments: nextCap }, `Raised active task limit to ${nextCap}`);
                    }}>
                      Raise Limit to {Math.min(5, maxActiveCommitments + 1)}
                    </Btn>
                  )}
                </div>
              </Row>
            )}
            {sameNetwork && claimable && <BalanceNotice requiredMicro={claimFeeMicro} />}

            {solvePlan && solvePlan.taskId === t.id && (
              <div data-testid="cloak-tm-sandbox-plan" className="rounded-[6px] border border-hairline bg-card p-2.5 space-y-2 text-[11.5px]">
                <Row>
                  <span className="font-semibold text-ok">Sandbox workspace ready</span>
                  <CopyButton value={solvePlan.workspacePath} label="Copy path" size="xs" onAnnounce={tm.onAnnounce} />
                </Row>
                <p dir="ltr" className="font-mono-cloak text-[11px] text-sec break-all">{solvePlan.workspacePath}</p>
                <div className="flex flex-wrap gap-1.5 font-mono-cloak text-[10.5px] text-sec">
                  {solvePlan.envVars.map(([k, v]) => (
                    <span key={k} className="rounded bg-subtle px-1.5 py-0.5 border border-hairline">{k}={shortMiddle(v, 18, 8)}</span>
                  ))}
                </div>
                <div className="flex flex-wrap gap-1.5">
                  <Btn
                    primary sm disabled={!chatAvailable}
                    title={!chatAvailable ? "Chat is currently busy — wait for the active chat turn to finish." : undefined}
                    onClick={() => tm.onOpenInChat(solvePlan.prompt, "taskmarket")}
                  >
                    Open in Isolated Chat
                  </Btn>
                  <Btn sm onClick={() => void tm.scanWorkspace(t.id)}>
                    <FolderSearch aria-hidden="true" className="mr-1 inline h-3.5 w-3.5" />Scan Deliverables
                  </Btn>
                </div>
              </div>
            )}

            <div className="border-t border-hairline pt-2 space-y-1.5">
              <Row>
                <span className="text-[11.5px] font-medium text-sec">Workspace Deliverables ({formatCount(workspaceFiles.length)})</span>
                <div className="flex gap-1.5">
                  <Btn sm disabled={busy} onClick={() => void tm.scanWorkspace(t.id)}>Refresh Files</Btn>
                  <Btn sm disabled={busy} onClick={() => void tm.pickAndSubmitDeliverable(t.id, t.referenceCode ?? t.id)}>
                    Pick Other File…
                  </Btn>
                </div>
              </Row>
              <EmptyOr
                empty={workspaceFiles.length === 0}
                text="Save output files inside the isolated workspace to auto-detect and submit in 1 click."
              >
                <VirtualList
                  items={workspaceFiles} getKey={(f) => f.fullPath} estimatedItemHeight={38} gap={4} maxHeight="12rem"
                  ariaLabel="Workspace deliverables" resetKey={`${t.id}:${listResetGen}`}
                  filterPlaceholder="Filter workspace files…" filterText={(f) => `${f.fileName} ${f.relativePath} ${f.mimeType}`}
                  renderItem={(f) => (
                    <Row cls="rounded border border-hairline bg-card px-2 py-1.5 text-[11.5px]">
                      <div className="min-w-0 flex-1">
                        <span dir="auto" className="font-medium break-all" title={f.relativePath}>{shortMiddle(f.fileName, 24, 14)}</span>
                        <span className="ms-2 text-[11px] text-sec tabular-nums">
                          {formatBytes(f.sizeBytes)}{f.alreadyStaged ? " · Staged" : ""}
                        </span>
                      </div>
                      <Btn primary sm disabled={busy} onClick={() => void tm.stageAndSubmitFile(t.id, f)}>Stage &amp; Submit</Btn>
                    </Row>
                  )}
                />
              </EmptyOr>
            </div>
          </SubtlePanel>

          {brief.matches.length > 0 && (
            <SubtlePanel className="space-y-1 text-[11.5px]">
              <p className="font-semibold text-[12px]">Past Local Examples</p>
              {brief.matches.map((m) => (
                <p key={m.id} className="text-sec break-words">
                  <strong>{m.modelId}</strong> (<bdi dir="ltr">{m.rating}/100 · {H.fmtSignedUsd(m.trueNetProfitMicroUsd)}</bdi>):{" "}
                  {m.winningNotes}
                </p>
              ))}
            </SubtlePanel>
          )}

          {sameNetwork && (
            <div className="space-y-2 border-t border-hairline pt-2.5">
              <div className="flex flex-wrap gap-1.5">
                {([
                  ["settleTask", "Settle Review"], ["refundExpired", "Refund Expired"],
                  ["cancelTask", "Cancel Task"], ["releaseTask", "Release Claim"],
                ] as const)
                  .filter(([kind]) => t.pendingActions.includes(kind) || (isMyTask && kind === "cancelTask"))
                  .map(([kind, label]) => (
                    <Btn
                      key={kind} sm disabled={busy}
                      onClick={() => void tm.prepareAndReview({ kind, taskId: t.id, body: {}, feeCeilingMicroUsd: 5000 })}
                    >
                      {label}
                    </Btn>
                  ))}
                {(isMyTask || t.pendingActions.includes("updateTask")) && (
                  <Btn sm onClick={() => setShowUpdateTask((v) => !v)}>{showUpdateTask ? "Hide Update" : "Update Task…"}</Btn>
                )}
                {(t.phase === "disputed" || t.settlement.evaluator || t.pendingActions.includes("appealVerdict")) && (
                  <Btn sm onClick={() => setShowAppealForm((v) => !v)}>{showAppealForm ? "Hide Appeal" : "Appeal Verdict…"}</Btn>
                )}
              </div>
              {showUpdateTask && (
                <SubtlePanel className="flex flex-wrap items-end gap-2">
                  <Field
                    label="New reward (USD)" placeholder="5.00" cls="w-32"
                    value={form.updateRewardUsd} onChange={(v) => setF({ updateRewardUsd: v })}
                  />
                  <Field
                    label="Extend duration (hrs)" placeholder="48" cls="w-36"
                    value={form.updateHours} onChange={(v) => setF({ updateHours: v })}
                  />
                  <Btn primary sm disabled={busy} onClick={() => {
                    const body: Record<string, unknown> = {};
                    const r = parseUsdToMicro(form.updateRewardUsd);
                    if (r && r > 0) body.reward = String(r);
                    const h = Number(form.updateHours);
                    if (Number.isFinite(h) && h > 0) body.duration = Math.round(h * 3600);
                    void tm.prepareAndReview(
                      { kind: "updateTask", taskId: t.id, body, escrowMicroUsd: r ?? 0, feeCeilingMicroUsd: 5000 },
                      "Prepared task update",
                    );
                  }}>
                    Prepare Update
                  </Btn>
                </SubtlePanel>
              )}
              {showAppealForm && (
                <SubtlePanel className="flex flex-wrap items-end gap-2">
                  <Field
                    label="Appeal rationale" placeholder="Cite verifiable check outputs or rubric match" cls="min-w-[180px] flex-1"
                    value={form.appealReason} onChange={(v) => setF({ appealReason: v })}
                  />
                  <Btn
                    primary sm disabled={busy || !form.appealReason.trim()}
                    onClick={() => void tm.prepareAndReview(
                      { kind: "appealVerdict", taskId: t.id, body: { reason: form.appealReason.trim() }, feeCeilingMicroUsd: 10_000 },
                      "Prepared verdict appeal",
                    )}
                  >
                    Submit Appeal…
                  </Btn>
                </SubtlePanel>
              )}
            </div>
          )}
        </SectionCard>
      </div>
    );
  };

  const activeScoutAlerts = (snap?.scoutAlerts ?? []).filter((a) => !a.dismissed);

  return (
    <div className="space-y-3 min-w-0">
      <div className="cloak-card p-3 space-y-2.5">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div role="radiogroup" aria-label="Filter by task mode" className="flex flex-wrap items-center gap-1">
            {TASKMARKET_MODES.map((m) => (
              <button
                key={m} type="button" role="radio" aria-checked={modeFilter === m} data-testid={`cloak-tm-mode-${m}`}
                onClick={() => setModeFilter(m)}
                className={
                  "rounded-[6px] border px-2.5 py-1 text-[11.5px] font-medium cursor-pointer transition-colors "
                  + (modeFilter === m
                    ? "bg-cta text-cta-text border-transparent" : "bg-subtle text-sec border-hairline hover:bg-hover hover:text-ink")
                }
              >
                {H.MODE_LABEL[m]}
              </button>
            ))}
          </div>
          <select
            aria-label="Sort tasks" data-testid="cloak-tm-sort" className="cloak-input py-1 text-[11.5px]"
            value={sortMode} onChange={(e) => setSortMode(e.target.value as Cloak.TaskmarketSortMode)}
          >
            <option value="default">Sort: Default</option>
            <option value="highestNet">Sort: Highest Net</option>
            <option value="expiringSoon">Sort: Expiring Soon</option>
          </select>
        </div>
        <form
          className="flex flex-wrap items-center gap-2"
          onSubmit={(e) => {
            e.preventDefault();
            if (canBrowse && !busy) tm.searchTasks();
          }}
        >
          <div className="relative min-w-0 flex-1 basis-[180px]">
            <Search aria-hidden="true" className="pointer-events-none absolute start-2.5 top-1/2 -translate-y-1/2 h-3.5 w-3.5 text-muted" />
            <input
              aria-label="Search tasks or paste a task link" type="search" dir="auto" data-testid="cloak-tm-browse-query"
              className="cloak-input w-full ps-8 text-[12px]" placeholder="Search tasks or paste a taskmarket.dev/tasks/… link"
              value={form.browseQuery} onChange={(e) => setF({ browseQuery: e.target.value })}
              onPaste={(e) => {
                const lookup = H.extractTaskmarketLookup(e.clipboardData?.getData("text") ?? "");
                if (lookup && !busy) {
                  e.preventDefault();
                  const display = lookup.kind === "link"
                    ? lookup.link
                    : lookup.kind === "id" ? lookup.taskId : lookup.query;
                  setF({ browseQuery: display });
                  tm.searchTasks(display);
                }
              }}
            />
          </div>
          <button type="submit" className="cloak-btn-primary" data-testid="cloak-tm-browse-btn" disabled={busy}>
            {detectedLink ? "Inspect Link" : "Search"}
          </button>
          {submittedQuery && (
            <Btn sm onClick={() => {
              setF({ browseQuery: "" });
              setSubmittedQuery("");
            }}>
              Clear
            </Btn>
          )}
        </form>
        {detectedLink && (
          <Row cls="rounded-[6px] border border-hairline bg-subtle px-2.5 py-1.5 text-[11.5px]">
            <span data-testid="cloak-tm-detected-link-bar" className="min-w-0 flex-1 truncate text-sec">
              Taskmarket link detected: <bdi dir="ltr" className="font-mono-cloak text-ink">{detectedLink}</bdi>
            </span>
            <Btn primary sm disabled={busy} onClick={() => tm.searchTasks(detectedLink)}>Inspect Task</Btn>
          </Row>
        )}
      </div>

      {activeScoutAlerts.length > 0 && (
        <SectionCard title="Suggested by Scouts" subtitle="Verified locally against your limits.">
          <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
            {activeScoutAlerts.slice(0, 4).map((a) => (
              <SubtlePanel key={a.alertId} className="space-y-1.5 text-[12px]">
                <Row>
                  <span dir="auto" className="font-semibold truncate">{a.title}</span>
                  <bdi dir="ltr" className="font-semibold text-ok tabular-nums shrink-0">{formatMicroUsd(a.netRewardMicroUsd)}</bdi>
                </Row>
                <p dir="auto" className="text-[11px] text-sec">{a.scoutLabel} · {a.scoutReason}</p>
                <div className="flex gap-1.5">
                  <Btn primary sm onClick={() => tm.inspectTaskId(a.taskId)}>Inspect</Btn>
                  <Btn
                    sm disabled={busy}
                    onClick={() => void tm.act("dismiss_scout_alert", { alertId: a.alertId }, "Dismissed suggestion")}
                  >
                    Dismiss
                  </Btn>
                </div>
              </SubtlePanel>
            ))}
          </div>
        </SectionCard>
      )}

      <div className="grid grid-cols-1 lg:grid-cols-[minmax(300px,380px)_minmax(0,1fr)] gap-3 items-start">
        <div className={`min-w-0 flex-col gap-2 ${mobileShowDetail ? "hidden lg:flex" : "flex"}`}>
          {highlights?.error && (
            <AlertBanner tone="warn" title="Highlights unavailable" actions={<Btn sm onClick={tm.retryHighlights}>Retry</Btn>}>
              {highlights.error}
            </AlertBanner>
          )}
          {!live ? (
            <SectionCard><p role="status" className="text-[12px] text-sec">Loading open tasks…</p></SectionCard>
          ) : live.error ? (
            <AlertBanner tone="warn" title="Couldn&rsquo;t load tasks" actions={<Btn sm onClick={tm.syncFeed}>Retry</Btn>}>
              {live.error}
            </AlertBanner>
          ) : unifiedFeedTasks.length === 0 ? (
            <SectionCard>
              <p dir="auto" role="status" className="text-[12.5px] text-sec">
                No open {modeFilter === "all" ? "" : `${H.MODE_LABEL[modeFilter].toLowerCase()} `}tasks on{" "}
                {(chainId && H.CHAIN_NAME[chainId]) || "this network"}
                {submittedQuery ? <> matching “<bdi>{submittedQuery}</bdi>”</> : ""}.
              </p>
            </SectionCard>
          ) : (() => {
            const hlIds = new Set(pinnedHighlights.map((h) => h.id));
            return (
              <div className="space-y-1.5 min-w-0">
                {filteredTasks.length === 0 && pinnedHighlights.length > 0 && (
                  <p dir="auto" role="status" className="px-1 text-[11px] text-sec">
                    No open tasks on {(chainId && H.CHAIN_NAME[chainId]) || "this network"} — showing{" "}
                    {formatTaskmarketPlural(pinnedHighlights.length, "highlighted task", "highlighted tasks")} from other networks.
                  </p>
                )}
                <p className="px-1 text-[11px] text-muted tabular-nums">
                  {formatTaskmarketPlural(unifiedFeedTasks.length, "task", "tasks")}
                </p>
                <VirtualList
                  items={unifiedFeedTasks} getKey={(t) => `${hlIds.has(t.id) ? "hl" : "live"}-${t.id}`}
                  estimatedItemHeight={128} gap={8} maxHeight="70vh" ariaLabel="Task feed" testId="cloak-tm-task-feed"
                  className="pe-0.5" resetKey={`${chainId ?? ""}:${modeFilter}:${sortMode}:${submittedQuery}:${listResetGen}`}
                  renderItem={(t) => renderFeedCard(t, hlIds.has(t.id) ? "Highlighted" : undefined)}
                />
              </div>
            );
          })()}
        </div>
        <div className={`min-w-0 ${mobileShowDetail ? "block" : "hidden lg:block"}`}>{renderDetailInspector()}</div>
      </div>
    </div>
  );
}
