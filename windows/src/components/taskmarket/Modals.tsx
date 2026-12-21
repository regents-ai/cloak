import { useEffect, useMemo, useState } from "react";
import { CheckCircle2, Copy, Download, Eye, Layers, Play, RefreshCw, ShieldAlert, ShieldCheck, XCircle } from "lucide-react";
import { pickFolderDialog, plural } from "../../lib/ipc";
import { formatBytes, formatDateTime, humanizeToken, shortMiddle } from "../../lib/format";
import {
  formatCompactCount, formatCount, formatMicroUsd, formatSignedUsd,
  formatTaskmarketPlural, formatTaskmarketRequestBodySummary, parseUsdToMicro,
} from "../../types/cloak";
import type * as Cloak from "../../types/cloak";
import { Modal } from "../Controls";
import { SendToPrivateModal } from "../SendToPrivateModal";
import { AlertBanner, CopyButton, KvList, SectionCard, SubtlePanel, ToggleRow } from "../primitives";
import * as H from "./helpers";
import {
  ArtifactPreviewStudio, Btn, EmptyOr, Field, FieldGrid, LegalReviewBody, ModalFooterRow,
  OutcomePills, Row, useTm, VirtualList, WalletSetupControls, WslSandboxBanner,
} from "./primitives";
import { BountyEntryComposerModal } from "./TapAndBountyUI";

export function TaskmarketModals() {
  const tm = useTm();
  const {
    state, snap, busy, error, canBrowse, hasVaultKey, osManagedVault, walletAddr, torRunning, osAuthLabel,
    form, setF, listResetGen, activityOpen, setActivityOpen, unreadCount, trackedTaskIds, reversedEvents,
    subs, setSubs, artifactPreview, previewLoading, previewError, legalModalOpen, legalStatus, legalDoc,
    tourOpen, tourStep, setTourStep, sendPrivSource, recoveryCodeModal, setRecoveryCodeModal,
    liveReviewOp, setReviewOp, reviewLegalBlocked, advisoryReview, advisoryBusy,
  } = tm;

  const [actionQueue, setActionQueue] = useState<Cloak.TaskmarketActionQueueDto | null>(null);
  const [pbAccepted, setPbAccepted] = useState(true);
  const [loraPrep, setLoraPrep] = useState<Cloak.TaskmarketLoraFlywheelPrepDto | null>(null);
  const [proNote, setProNote] = useState<string | null>(null);
  const [lastExport, setLastExport] = useState<{ outputPath: string; exportedCount: number } | null>(null);
  const [showRecordOutcome, setShowRecordOutcome] = useState(false);
  const [showPromoteLora, setShowPromoteLora] = useState(false);
  const [showAddDeadEnd, setShowAddDeadEnd] = useState(false);
  const [overlapAck, setOverlapAck] = useState(false);
  const [recoverySavedAck, setRecoverySavedAck] = useState(false);

  useEffect(() => {
    setActionQueue(null);
    setLastExport(null);
  }, [tm.chainId, state.securityProfile, state.offlineSessionEnforced, walletAddr, listResetGen]);
  useEffect(() => {
    setOverlapAck(false);
    setRecoverySavedAck(false);
  }, [liveReviewOp?.opId, recoveryCodeModal?.code]);

  const handleRecordOutcome = async () => {
    if (!form.pbTask.trim() || !form.pbModel.trim()) return tm.setError("Enter task ID and model ID to record an outcome.");
    const res = await tm.act("record_outcome", {
      taskId: form.pbTask.trim(), category: form.pbCat.trim() || "coding", tags: [],
      modelId: form.pbModel.trim(), adapterId: form.pbAdapter.trim() || null, accepted: pbAccepted,
      rating: Math.min(100, Math.max(0, Number(form.pbRating) || 0)),
      netRewardMicroUsd: parseUsdToMicro(form.pbReward) ?? 0, bonusMicroUsd: parseUsdToMicro(form.pbBonus) ?? 0,
      cloudSpendMicroUsd: parseUsdToMicro(form.pbCloud) ?? 0, feesMicroUsd: parseUsdToMicro(form.pbFees) ?? 0,
      computeSecs: Math.max(0, Number(form.pbSecs) || 0), winningNotes: form.pbNotes.trim(),
    }, "Outcome recorded to local playbook");
    if (res) setF({ pbTask: "", pbNotes: "" });
  };

  const handlePrepareLoraFlywheel = async (category: string, baseModelId?: string) => {
    const res = await tm.act<Cloak.TaskmarketLoraFlywheelPrepDto>(
      "prepare_lora_flywheel", { category, baseModelId: baseModelId || null },
      `Prepared scrubbed LoRA dataset & RAM plan for ${category}`,
    );
    if (res) {
      setLoraPrep(res);
      setF({ proCat: res.category, proBase: res.baseModelId, ...(form.proAdp ? {} : { proAdp: `${res.category}-lora-v1` }) });
    }
  };

  const handlePromoteAdapter = async () => {
    if (!form.proCat.trim() || !form.proBase.trim() || !form.proAdp.trim()) {
      return tm.setError("Category, base model ID, and LoRA adapter ID are required.");
    }
    const num = (raw: string) => (raw.trim() === "" ? Number.NaN : Number(raw.trim()));
    const [bp, ap, bt, at] = [num(form.proBasePass), num(form.proAdpPass), num(form.proBaseTps), num(form.proAdpTps)];
    if (!Number.isFinite(bp) || bp < 0 || bp > 100 || !Number.isFinite(ap) || ap < 0 || ap > 100
      || !Number.isFinite(bt) || bt <= 0 || !Number.isFinite(at) || at <= 0) {
      return tm.setError("Enter valid finite metrics: pass rates between 0 and 100%, and throughput > 0 tok/s.");
    }
    const res = await tm.act<{
      decision: {
        promoteRecommended: boolean;
        qualityDeltaPct: number;
        summary: string;
      };
    }>(
      "promote_specialist_adapter",
      {
        category: form.proCat.trim(), baseModelId: form.proBase.trim(), adapterId: form.proAdp.trim(),
        datasetSha256: loraPrep?.category === form.proCat.trim() ? loraPrep.dataset.datasetSha256 : null,
        basePassPct: bp, adapterPassPct: ap, baseTps: bt, adapterTps: at,
      },
    );
    if (res) {
      setProNote(res.decision.summary);
      const { promoteRecommended, qualityDeltaPct, summary } = res.decision;
      tm.onAnnounce(
        promoteRecommended
          ? `Promoted specialist LoRA ${form.proAdp.trim()} (+${qualityDeltaPct.toFixed(1)}%)`
          : `Promotion blocked: ${summary}`,
      );
    }
  };

  const handleRecordDeadEnd = async () => {
    if (!form.deScope.trim() || !form.deTitle.trim() || !form.deRule.trim()) {
      return tm.setError("Scope, title, and avoidance rule are required to record a lesson.");
    }
    const tags = form.deTags.split(",").map((s) => s.trim()).filter(Boolean);
    const res = await tm.act("record_dead_end", {
      scope: form.deScope.trim(), title: form.deTitle.trim(), attemptedApproach: form.deApproach.trim(),
      failureSymptom: form.deSymptom.trim(), avoidanceRule: form.deRule.trim(), tags,
    }, "Saved lesson (secrets removed)");
    if (res) setF({ deTitle: "", deApproach: "", deSymptom: "", deRule: "", deTags: "" });
  };

  const cfg = snap?.config;
  const reviewArt = liveReviewOp?.artifactId ? (snap?.artifacts.find((a) => a.artifactId === liveReviewOp.artifactId) ?? null) : null;
  const reviewHasOverlap = Boolean(reviewArt?.leakScan?.corpusOverlapHits && reviewArt.leakScan.corpusOverlapHits.length > 0);
  const reviewNeedsOverlapAck = reviewHasOverlap && !overlapAck;
  const reviewBudget = liveReviewOp?.taskId ? (snap?.taskBudgets?.[liveReviewOp.taskId] ?? null) : null;
  const reviewOpExecutable = Boolean(liveReviewOp && (liveReviewOp.phase === "prepared" || liveReviewOp.phase === "approved"));
  const reviewPolicyEpoch = liveReviewOp?.policyEpoch ?? snap?.policyEpoch ?? null;
  const reviewRequestBodySummary = useMemo(
    () => (liveReviewOp
      ? formatTaskmarketRequestBodySummary(liveReviewOp.requestBodyJson, { omitDescription: liveReviewOp.kind === "createTask" })
      : []),
    [liveReviewOp],
  );

  return (
    <>
      <Modal
        variant="drawer" maxWidth="max-w-3xl" open={activityOpen} busy={busy} title="Activity & Audit"
        subtitle="Durable operation journal, crash recovery, live updates, model earnings, and local learning."
        onClose={() => !busy && setActivityOpen(false)}
      >
        <div data-testid="cloak-tm-activity-drawer" className="space-y-4">
          <SectionCard
            title={`Operation Journal (${formatCount(snap?.operations.length ?? 0)})`}
            actions={(
              <Btn
                id="cloak-tm-action-queue" sm disabled={busy || !hasVaultKey || !canBrowse}
                onClick={async () => {
                  const r = await tm.act<Cloak.TaskmarketActionQueueDto>("action_queue", { limit: 20 }, "Loaded action queue");
                  if (r) setActionQueue(r);
                }}
              >
                Check Action Queue
              </Btn>
            )}
          >
            {actionQueue && (actionQueue.items?.length ?? 0) > 0 && (
              <SubtlePanel className="space-y-1.5">
                <p className="text-[12px] font-semibold tabular-nums">Pending Exits ({formatCount(actionQueue.items!.length)})</p>
                <VirtualList
                  items={actionQueue.items!} getKey={(item, i) => `${item.taskId ?? i}-${i}`} estimatedItemHeight={34}
                  maxHeight="14rem" ariaLabel="Pending exits" resetKey={listResetGen}
                  filterPlaceholder="Filter pending exits…" filterTestId="cloak-tm-filter-action-queue"
                  filterText={(item) => `${item.taskId ?? ""} ${item.command ?? ""} ${item.action ?? ""} ${item.reason ?? ""}`}
                  renderItem={(item) => (
                    <Row cls="text-[11.5px]">
                      <span dir="auto" className="min-w-0 flex-1 [overflow-wrap:anywhere]">
                        <bdi dir="ltr" className="font-mono-cloak font-semibold">{item.taskId ?? "—"}</bdi> ·{" "}
                        {item.command ?? item.action ?? "action"}{item.reason ? ` (${item.reason})` : ""}
                      </span>
                      {item.taskId && (
                        <div className="flex shrink-0 items-center gap-1.5">
                          <Btn sm onClick={() => {
                            setActivityOpen(false);
                            tm.inspectTaskId(item.taskId!, true);
                          }}>
                            Open Task
                          </Btn>
                          <Btn sm onClick={() => {
                            setActivityOpen(false);
                            void tm.prepareAndReview({
                              kind: (item.command ?? "").includes("refund") ? "refundExpired" : "settleTask",
                              taskId: item.taskId, body: {}, feeCeilingMicroUsd: 5000,
                            });
                          }}>
                            Prepare Exit
                          </Btn>
                        </div>
                      )}
                    </Row>
                  )}
                />
              </SubtlePanel>
            )}
            <EmptyOr empty={!snap?.operations.length} text="No operations recorded yet.">
              <VirtualList
                items={snap?.operations ?? []} getKey={(op) => op.opId} estimatedItemHeight={132} gap={8} maxHeight="26rem"
                ariaLabel="Operation journal" resetKey={listResetGen} filterTestId="cloak-tm-filter-operations"
                filterPlaceholder="Filter operations by summary, task, status, or agent…"
                filterText={(op) => [
                  op.approvalSummary, op.exactEffect, op.opId, op.taskId ?? "", op.kind,
                  op.phase, H.PHASE_LABEL[op.phase] ?? "", op.proposedBy ?? "", op.lastError ?? "",
                ].join(" ")}
                renderItem={(op) => (
                  <SubtlePanel className="min-w-0 space-y-2">
                    <Row cls="!items-start">
                      <div className="min-w-0 flex-1 [overflow-wrap:anywhere]">
                        <p dir="auto" className="text-[12.5px] font-semibold">
                          {op.approvalSummary}{op.proposedBy ? <span className="font-normal text-sec"> · via {op.proposedBy}</span> : null}
                        </p>
                        <p dir="auto" className="text-[11.5px] text-sec">{op.exactEffect}</p>
                      </div>
                      <div className="flex min-w-0 max-w-full flex-wrap items-center gap-1.5">
                        <span className={`text-[11.5px] font-medium ${H.opToneClass({ phase: op.phase })}`}>
                          {H.lbl(H.PHASE_LABEL, op.phase)}
                        </span>
                        {(op.phase === "prepared" || op.phase === "approved") && (
                          <Btn
                            id={`cloak-tm-review-${op.opId}`} primary sm
                            onClick={() => {
                              setActivityOpen(false);
                              tm.setError(null);
                              setReviewOp(op);
                            }}
                          >
                            Confirm &amp; Send
                          </Btn>
                        )}
                        {H.RECOVERABLE_PHASES.has(op.phase) && (
                          <Btn
                            id={`cloak-tm-journal-resume-${op.opId}`} sm disabled={busy}
                            onClick={() => void tm.act("retry_op", { opId: op.opId }, "Checked payment status")}
                          >
                            Check Status
                          </Btn>
                        )}
                        {H.CANCELABLE_PHASES.has(op.phase) && (
                          <Btn
                            id={`cloak-tm-cancel-${op.opId}`} sm cls="inline-flex items-center gap-1" disabled={busy}
                            onClick={() => void tm.act("cancel_op", { opId: op.opId }, "Cancelled operation")}
                          >
                            <XCircle className="h-3 w-3" />Cancel
                          </Btn>
                        )}
                      </div>
                    </Row>
                    <OutcomePills op={op} showVerified />
                    {op.lastError && <p dir="auto" className="text-[11px] text-err [overflow-wrap:anywhere]">{op.lastError}</p>}
                  </SubtlePanel>
                )}
              />
            </EmptyOr>
          </SectionCard>

          <SectionCard
            title="Task Updates"
            subtitle={`${formatTaskmarketPlural(snap?.events.length ?? 0, "event", "events")} · ${formatCount(unreadCount)} unread`}
            actions={(
              <div className="flex flex-wrap gap-1.5">
                {unreadCount > 0 && (
                  <Btn
                    id="cloak-tm-ack-notifs" sm disabled={busy}
                    onClick={() => void tm.act("ack_notifications", { ids: [] }, "Cleared unread updates")}
                  >
                    Clear Unread
                  </Btn>
                )}
                <Btn
                  id="cloak-tm-poll-events" sm disabled={busy || !canBrowse}
                  onClick={() => void tm.act("poll_events", { trackedTaskIds }, "Checked for updates")}
                >
                  Check Updates
                </Btn>
              </div>
            )}
          >
            <EmptyOr empty={reversedEvents.length === 0} text="No task updates yet.">
              <VirtualList
                items={reversedEvents} getKey={(ev) => ev.id} estimatedItemHeight={40} gap={4} maxHeight="14rem"
                ariaLabel="Task updates" resetKey={listResetGen} filterTestId="cloak-tm-filter-events"
                filterPlaceholder="Filter updates by event or task ID…"
                filterText={(ev) => `${ev.kind} ${ev.taskId ?? ""} ${ev.id} ${ev.createdAt ?? ""}`}
                renderItem={(ev) => (
                  <Row cls="rounded border border-hairline bg-subtle px-2.5 py-1.5 text-[11.5px]">
                    <span className="min-w-0 font-medium break-all">
                      {humanizeToken(ev.kind.replaceAll(".", "_"))}{ev.taskId ? ` · ${ev.taskId}` : ""}
                    </span>
                    <div className="flex items-center gap-2 shrink-0">
                      <bdi dir="ltr" className="font-mono-cloak text-[11px] tabular-nums text-sec">
                        {ev.createdAt ? formatDateTime(ev.createdAt) : ev.id}
                      </bdi>
                      <Btn sm disabled={busy} onClick={() => void tm.act("mark_events_seen", { eventId: ev.id }, "Marked event seen")}>
                        Seen
                      </Btn>
                    </div>
                  </Row>
                )}
              />
            </EmptyOr>
          </SectionCard>

          <SectionCard
            title="Earnings, LoRA Flywheel & Saved Lessons"
            subtitle={formatTaskmarketPlural(snap?.playbookCount ?? 0, "recorded outcome", "recorded outcomes")}
            actions={(
              <div className="flex flex-wrap gap-1.5">
                <Btn sm onClick={() => setShowRecordOutcome((v) => !v)}>{showRecordOutcome ? "Hide Form" : "Record Outcome…"}</Btn>
                <Btn
                  id="cloak-tm-export-lora" sm cls="inline-flex items-center gap-1" disabled={busy}
                  onClick={async () => {
                    const r = await tm.act<{ outputPath: string; exportedCount: number }>(
                      "export_lora_jsonl", {}, "Exported training file",
                    );
                    if (r) setLastExport(r);
                  }}
                >
                  <Download className="h-3.5 w-3.5" />Export JSONL
                </Btn>
              </div>
            )}
          >
            {lastExport && (
              <AlertBanner
                tone="ok" title={`Exported ${formatTaskmarketPlural(lastExport.exportedCount, "training row", "training rows")}`}
                actions={<CopyButton value={lastExport.outputPath} label="Copy path" size="xs" onAnnounce={tm.onAnnounce} />}
              >
                <bdi dir="ltr" className="font-mono-cloak text-[11px] break-all">{lastExport.outputPath}</bdi>
              </AlertBanner>
            )}
            <EmptyOr empty={!snap?.modelLeaderboard.length} text="No model outcomes recorded yet.">
              <VirtualList
                items={snap?.modelLeaderboard ?? []} getKey={(r) => `${r.harnessId ?? ""}-${r.modelId}-${r.adapterId ?? ""}-${r.category}`}
                estimatedItemHeight={30} maxHeight="18rem" ariaLabel="Model leaderboard" resetKey={listResetGen}
                filterTestId="cloak-tm-filter-leaderboard" filterPlaceholder="Filter models, LoRAs, or categories…"
                filterText={(r) => `${r.harnessId ?? ""} ${r.modelId} ${r.adapterId ?? ""} ${r.category}`}
                table={{
                  testId: "cloak-tm-leaderboard", colSpan: 5,
                  header: (
                    <tr>
                      <th className="py-1 pr-2">Model / LoRA</th>
                      <th className="py-1 pr-2">Category</th>
                      <th className="py-1 pr-2">Accept</th>
                      <th className="py-1 pr-2">Total Net</th>
                      <th className="py-1 text-right">$/hr</th>
                    </tr>
                  ),
                }}
                renderItem={(r) => {
                  const l = `${r.harnessId ? `[${r.harnessId}] ` : ""}${r.modelId}${r.adapterId ? ` + ${r.adapterId}` : ""}`;
                  return (
                    <>
                      <td className="max-w-[180px] truncate py-1 pr-2 font-mono-cloak text-[11.5px]" title={l}>{l}</td>
                      <td dir="auto" className="max-w-[110px] truncate py-1 pr-2" title={r.category}>{r.category}</td>
                      <td className="py-1 pr-2 whitespace-nowrap">
                        <bdi dir="ltr">
                          {Number.isFinite(r.acceptRatePct) ? r.acceptRatePct.toFixed(0) : "0"}% (
                          {formatCompactCount(r.accepted)}/{formatCompactCount(r.attempts)})
                        </bdi>
                      </td>
                      <td className={`py-1 pr-2 font-semibold whitespace-nowrap ${r.totalNetProfitMicroUsd < 0 ? "text-err" : ""}`}>
                        <bdi dir="ltr">{H.fmtSignedUsd(r.totalNetProfitMicroUsd)}</bdi>
                      </td>
                      <td className={`py-1 text-right whitespace-nowrap ${r.netUsdPerHour < 0 ? "text-err" : ""}`}>
                        <bdi dir="ltr">{Number.isFinite(r.netUsdPerHour) ? formatSignedUsd(r.netUsdPerHour) : "—"}</bdi>
                      </td>
                    </>
                  );
                }}
              />
            </EmptyOr>
            {showRecordOutcome && (
              <SubtlePanel className="space-y-2.5">
                <FieldGrid specs={H.PB_GRID} cols="sm:grid-cols-4" form={form} onPatch={setF} testId="cloak-tm-record-outcome-form" />
                <div className="flex flex-wrap items-end gap-2">
                  {H.PB_ROW.map(([k, l, ph, id, cls]) => (
                    <Field key={k} label={l} placeholder={ph} testId={id} cls={cls} value={form[k]} onChange={(v) => setF({ [k]: v })} />
                  ))}
                  <label className="inline-flex h-[32px] items-center gap-1.5 text-[12px] cursor-pointer">
                    <input type="checkbox" checked={pbAccepted} onChange={(e) => setPbAccepted(e.target.checked)} />
                    Accepted
                  </label>
                  <Btn id="cloak-tm-record-outcome" primary sm disabled={busy} onClick={() => void handleRecordOutcome()}>Record</Btn>
                </div>
              </SubtlePanel>
            )}
            {(snap?.loraCandidates?.length ?? 0) > 0 && (
              <div className="space-y-2 border-t border-hairline pt-3">
                <Row>
                  <span className="text-[12px] font-semibold">Custom Model Training (LoRA Flywheel)</span>
                  <Btn sm onClick={() => setShowPromoteLora((v) => !v)}>
                    {showPromoteLora ? "Hide Evaluation" : "Evaluate Adapter…"}
                  </Btn>
                </Row>
                <VirtualList
                  items={snap!.loraCandidates!} getKey={(c) => c.category} estimatedItemHeight={68} maxHeight="16rem"
                  ariaLabel="LoRA candidates" resetKey={listResetGen} filterPlaceholder="Filter LoRA categories…"
                  filterText={(c) => `${c.category} ${c.headline} ${c.promotedAdapter?.adapterId ?? ""}`}
                  renderItem={(c) => (
                    <SubtlePanel className="space-y-1 text-[11.5px] tabular-nums">
                      <Row>
                        <span>
                          <strong>{c.category}</strong> · {c.acceptedCount}/{c.threshold} wins
                          {c.promotedAdapter ? <span className="text-ok font-medium"> · Active: {c.promotedAdapter.adapterId}</span> : ""}
                        </span>
                        <div className="flex gap-1.5">
                          {c.readyToTrain && (
                            <Btn primary sm disabled={busy} onClick={() => void handlePrepareLoraFlywheel(c.category, c.topBaseModel)}>
                              Prepare Data
                            </Btn>
                          )}
                          {c.promotedAdapter && (
                            <Btn
                              sm disabled={busy}
                              onClick={() => void tm.act(
                                "rollback_specialist_adapter",
                                { category: c.category },
                                `Rolled back ${c.category}`,
                              )}
                            >
                              Rollback
                            </Btn>
                          )}
                        </div>
                      </Row>
                      <p className="text-sec">{c.headline}</p>
                    </SubtlePanel>
                  )}
                />
                {loraPrep && (
                  <AlertBanner
                    tone="info"
                    title={`Prepared ${loraPrep.category} training file (${formatCount(loraPrep.dataset.rowCount)} rows)`}
                  >
                    <p className="text-[11.5px]">{loraPrep.honestNote}</p>
                  </AlertBanner>
                )}
                {showPromoteLora && (
                  <SubtlePanel className="space-y-2">
                    <FieldGrid specs={H.PRO_FIELDS} cols="sm:grid-cols-4" form={form} onPatch={setF} />
                    <Row>
                      <span className="text-[11px] text-sec">{proNote ?? "Blocks promotion if quality drops or speed falls >25%."}</span>
                      <Btn primary sm disabled={busy} onClick={() => void handlePromoteAdapter()}>Evaluate &amp; Promote</Btn>
                    </Row>
                  </SubtlePanel>
                )}
              </div>
            )}
            <div className="space-y-2 border-t border-hairline pt-3">
              <Row>
                <span className="text-[12px] font-semibold">Saved Lessons ({formatCount(snap?.deadEnds?.length ?? 0)})</span>
                <Btn sm onClick={() => setShowAddDeadEnd((v) => !v)}>{showAddDeadEnd ? "Hide Form" : "Add Lesson…"}</Btn>
              </Row>
              <EmptyOr empty={!snap?.deadEnds?.length} text="Save approaches that failed so your agents avoid repeating dead ends.">
                <VirtualList
                  items={snap?.deadEnds ?? []} getKey={(de) => de.id} estimatedItemHeight={58} maxHeight="14rem"
                  ariaLabel="Saved lessons" resetKey={listResetGen} filterPlaceholder="Filter saved lessons…"
                  filterText={(de) => `${de.title} ${de.scope} ${de.avoidanceRule}`}
                  renderItem={(de) => (
                    <SubtlePanel className="text-[11.5px]">
                      <p dir="auto"><strong>{de.title}</strong> · <span className="text-sec">{de.scope}</span></p>
                      <p dir="auto" className="text-sec">Avoid: {de.avoidanceRule}</p>
                    </SubtlePanel>
                  )}
                />
              </EmptyOr>
              {showAddDeadEnd && (
                <SubtlePanel className="space-y-2">
                  <FieldGrid specs={H.DE_TOP_FIELDS} cols="sm:grid-cols-3" form={form} onPatch={setF} />
                  <FieldGrid specs={H.DE_MID_FIELDS} cols="sm:grid-cols-2" form={form} onPatch={setF} />
                  <div className="flex flex-wrap items-end gap-2">
                    <Field
                      label="What to avoid (secrets removed)" placeholder="Validate calldata length before decoding"
                      cls="min-w-[200px] flex-1" value={form.deRule} onChange={(v) => setF({ deRule: v })}
                    />
                    <Btn primary sm disabled={busy} onClick={() => void handleRecordDeadEnd()}>Save Lesson</Btn>
                  </div>
                </SubtlePanel>
              )}
            </div>
          </SectionCard>
        </div>
      </Modal>

      <Modal
        variant="drawer" maxWidth="max-w-3xl" open={Boolean(subs)} busy={busy}
        title={`Review Submissions · ${subs?.taskId ?? ""}`}
        subtitle="Preview submitted deliverables, verify SHA-256 checksums, and check hidden grading verdicts before paying."
        onClose={() => !busy && tm.closeSubs()}
      >
        {subs && (() => {
          const activeTask = tm.detail.brief?.task.id === subs.taskId ? tm.detail.brief.task : null;
          const isPublicGallery = Boolean(
            activeTask && (activeTask.submissionVisibility ?? "").toLowerCase() === "public"
            && (!walletAddr || activeTask.settlement.requester?.toLowerCase() !== walletAddr.toLowerCase()),
          );
          const galleryRequiresTap = Boolean(activeTask?.verifiedBy?.some((v) => v.toLowerCase().startsWith("tap:")));
          const galleryExpectsGif = Boolean(
            activeTask && (
              activeTask.tags.some((tg) => ["gif", "meme"].includes(tg.toLowerCase()))
              || `${activeTask.title} ${activeTask.descriptionPreview}`.toLowerCase().includes("animated gif")
            ),
          );
          return (
          <div data-testid="cloak-tm-review-submissions" className="space-y-3 text-[12.5px]">
            {error && <AlertBanner tone="err" title="Submissions error"><p dir="auto">{error}</p></AlertBanner>}
            <Row>
              <span className="text-sec tabular-nums">
                {subs.list ? `${formatTaskmarketPlural(subs.list.count, "submission", "submissions")} fetched`
                  : busy ? "Loading submissions…" : "Submissions unavailable"} · Escrow:{" "}
                <bdi dir="ltr">{subs.escrowMicro !== null ? formatMicroUsd(subs.escrowMicro) : "Unknown"}</bdi>
              </span>
              <Btn
                sm disabled={busy}
                onClick={() => tm.openSubmissions(subs.taskId, subs.escrowMicro ?? undefined, subs.mode, true, subs.evaluator)}
              >
                <RefreshCw className="mr-1 inline h-3 w-3" />Refresh
              </Btn>
            </Row>
            <WslSandboxBanner compact />
            {isPublicGallery && activeTask && (
              <AlertBanner
                tone="info"
                title={`Public Competition Gallery (${formatCount(subs.list?.submissions.length ?? 0)} entries)`}
                actions={(
                  <div className="flex flex-wrap gap-1.5">
                    <Btn primary sm onClick={() => tm.beatCompetitionInChat(activeTask, subs.list?.submissions ?? [])}>
                      Beat These Entries in Chat
                    </Btn>
                    {activeTask.submissionWindowOpen !== false && (
                      <Btn sm onClick={() => {
                        tm.closeSubs();
                        tm.setBountyComposer({
                          taskId: activeTask.id, title: activeTask.title,
                          isFreeSubmit: activeTask.submitRequiresPayment === false,
                          requiresTap: galleryRequiresTap, expectsGif: galleryExpectsGif,
                        });
                      }}>
                        Compose My Entry…
                      </Btn>
                    )}
                  </div>
                )}
              >
                <p dir="auto">
                  Inspect existing entries and animated GIFs below, then brainstorm a stronger angle or submit your own entry.
                </p>
              </AlertBanner>
            )}
            {subs.hasEvaluator ? (
              <AlertBanner
                tone="info"
                title={
                  `Settled automatically by assigned evaluator `
                  + `(${subs.evaluator ? shortMiddle(subs.evaluator, 8, 6) : "external evaluator"})`
                }
                actions={<Btn sm onClick={() => tm.jumpToAppealFromSubs(subs.taskId)}>Appeal Verdict…</Btn>}
              >
                <p dir="auto">
                  Direct payment acceptance is disabled because this task&rsquo;s assigned evaluator
                  grades and settles payouts automatically.
                </p>
              </AlertBanner>
            ) : (
              <AlertBanner tone="info" title="Payment acceptance scope">
                <p dir="auto">
                  Accepting confirms <strong>“Pay this worker for this task”</strong> and saves the reviewed
                  submission ID &amp; file check as evidence.
                </p>
              </AlertBanner>
            )}
            <Field
              label="Structured revision feedback or rejection reason" placeholder="Sent to worker on revision or rejection"
              value={subs.note} onChange={(note) => setSubs((p) => (p ? { ...p, note } : p))}
            />
            {subs.list && !subs.list.submissions.length && <p className="text-sec">No submissions found for this task yet.</p>}
            {subs.list && subs.list.submissions.length > 0 && (
              <VirtualList
                items={subs.list.submissions} getKey={(s, idx) => s.submissionId ?? `sub-${idx}`} estimatedItemHeight={122} gap={8}
                maxHeight="22rem" ariaLabel="Task submissions" resetKey={`${subs.taskId}:${listResetGen}`}
                filterTestId="cloak-tm-filter-submissions" filterPlaceholder="Filter by author, code, write-up, or status…"
                filterText={(s) => {
                  const preview = (Array.isArray(s.artifacts) ? s.artifacts : [])
                    .map((a) => String(a.textPreview ?? "")).join(" ");
                  return `${s.workerDisplayName ?? ""} ${s.referenceCode ?? ""} ${s.workerAddress ?? ""} `
                    + `${s.submissionId ?? ""} ${preview} ${s.status ?? ""}`;
                }}
                renderItem={(s, idx) => {
                  const sid = s.submissionId ?? `sub-${idx}`;
                  const isRejected = Boolean(s.isRejected || s.rejectedAt);
                  const base = {
                    taskId: subs.taskId,
                    workerAddress: s.workerAddress ?? undefined,
                    submissionId: s.submissionId ?? undefined,
                  };
                  const feeMicro = parseUsdToMicro(form.feeCeilUsd) ?? 5000;
                  const rejTitle = isRejected ? "Submission already rejected" : undefined;
                  const workerTitle = rejTitle ?? (!s.workerAddress ? "Missing worker wallet address" : undefined);
                  const isMulti = subs.mode === "bounty" || subs.mode === "benchmark";
                  const artList = Array.isArray(s.artifacts) ? s.artifacts : [];
                  const mdSnippet = artList.map((a) => String(a.textPreview ?? "")).find((x) => x.trim().length > 0);
                  const authorLabel = s.workerDisplayName || shortMiddle(s.workerAddress ?? "Unknown worker", 8, 6);
                  return (
                    <SubtlePanel className="space-y-2 min-w-0">
                      <Row>
                        <div className="min-w-0 flex-1">
                          <div className="flex flex-wrap items-center gap-1.5">
                            <span className="text-[12px] font-semibold text-ink">{authorLabel}</span>
                            <bdi dir="ltr" className="font-mono-cloak text-[11px] text-sec">
                              {s.referenceCode ?? shortMiddle(sid, 8, 4)}
                            </bdi>
                            {isRejected && <span className="text-[11px] font-semibold text-err">Rejected</span>}
                          </div>
                          <p className="text-[11px] text-sec break-all tabular-nums">
                            {humanizeToken(s.status ?? "submitted")} ·{" "}
                            {formatTaskmarketPlural(s.artifactCount, "file", "files")}
                          </p>
                          {mdSnippet && (
                            <p dir="auto" className="mt-1 line-clamp-2 text-[11.5px] text-sec">
                              {mdSnippet}
                            </p>
                          )}
                        </div>
                        {s.submissionId && (
                          <div className="flex flex-wrap gap-1.5 shrink-0">
                            <Btn sm disabled={busy} onClick={() => tm.inspectSubmission(sid, "manifest")}>Files &amp; Preview</Btn>
                            <Btn sm disabled={busy} onClick={() => tm.inspectSubmission(sid, "quarantine")}>Run Checks</Btn>
                          </div>
                        )}
                      </Row>
                      {(() => {
                        const requesterActions = (
                          <div className="flex flex-wrap items-center gap-1.5">
                            {subs.hasEvaluator ? (
                              <>
                                <span data-testid={`cloak-tm-eval-settled-${sid}`} className="text-[11.5px] text-sec">
                                  Settled by evaluator ({subs.evaluator ? shortMiddle(subs.evaluator, 8, 6) : "assigned"})
                                </span>
                                <Btn sm onClick={() => tm.jumpToAppealFromSubs(subs.taskId)}>Appeal Verdict…</Btn>
                              </>
                            ) : (
                              <Btn
                                id={`cloak-tm-accept-${sid}`} primary sm disabled={busy || isRejected || !s.workerAddress}
                                title={workerTitle}
                                onClick={() => void tm.handleSubmissionDecision({
                                  ...base, kind: "acceptSubmission", body: { worker: s.workerAddress, submissionId: s.submissionId },
                                  escrowMicroUsd: subs.escrowMicro ?? 0, feeCeilingMicroUsd: parseUsdToMicro(form.feeCeilUsd) ?? 10000,
                                })}
                              >
                                Pay This Worker
                              </Btn>
                            )}
                            <Btn
                              id={`cloak-tm-revision-${sid}`} sm disabled={busy || isRejected} title={rejTitle}
                              onClick={() => void tm.handleSubmissionDecision({
                                ...base, kind: "requestRevision", escrowMicroUsd: 0, feeCeilingMicroUsd: feeMicro,
                                body: { feedback: { text: subs.note.trim() || "Please revise deliverable per checks." } },
                              })}
                            >
                              Request Revision
                            </Btn>
                            <Btn
                              id={isMulti ? `cloak-tm-reject-sub-${sid}` : `cloak-tm-reject-${sid}`} sm
                              disabled={busy || isRejected || (isMulti && !s.workerAddress)} title={isMulti ? workerTitle : rejTitle}
                              onClick={() => void tm.handleSubmissionDecision({
                                ...base, kind: isMulti ? "rejectSubmission" : "rejectDelivery",
                                escrowMicroUsd: 0, feeCeilingMicroUsd: feeMicro,
                                body: isMulti
                                  ? { worker: s.workerAddress, reason: subs.note.trim() || "Entry rejected." }
                                  : { reason: subs.note.trim() || "Deliverable failed checks." },
                              })}
                            >
                              {isMulti ? "Reject Entry" : "Reject Delivery"}
                            </Btn>
                          </div>
                        );
                        return isPublicGallery ? (
                          <details className="pt-1 text-[11px] text-sec">
                            <summary className="cursor-pointer select-none hover:text-ink">Requester review actions</summary>
                            <div className="pt-1.5">{requesterActions}</div>
                          </details>
                        ) : requesterActions;
                      })()}
                    </SubtlePanel>
                  );
                }}
              />
            )}

            {subs.manifest && (
              <SubtlePanel className="space-y-1.5 min-w-0">
                <Row>
                  <span className="font-semibold [overflow-wrap:anywhere]">
                    Submitted Files (<bdi dir="ltr">{subs.manifest.submissionId}</bdi>)
                  </span>
                  <span className={`text-[11.5px] font-medium ${subs.manifest.allArtifactsHaveSha256 ? "text-ok" : "text-warn"}`}>
                    {subs.manifest.commitmentVerified ? "On-chain verified · " : ""}
                    {subs.manifest.allArtifactsHaveSha256 ? "All files hashed" : "Unverified file"}
                  </span>
                </Row>
                {subs.manifest.artifacts.map((a, i) => {
                  const subMatch = subs.list?.submissions.find((s) => s.submissionId === subs.manifest?.submissionId);
                  const aid = tm.resolvePreviewArtifactId(a, subMatch) ?? `artifact-${i}`;
                  return (
                    <Row key={aid} cls="rounded border border-hairline bg-card px-2.5 py-1.5 text-[11.5px]">
                      <div className="min-w-0 flex-1 [overflow-wrap:anywhere]">
                        <span dir="auto" className="font-medium">{a.fileName ?? a.key ?? "file"}</span>
                        {a.sizeBytes != null && <span className="ms-1.5 text-sec tabular-nums">({formatBytes(a.sizeBytes)})</span>}
                      </div>
                      <div className="flex items-center gap-2 shrink-0">
                        <span className={`text-[11px] ${a.hasSha256 ? "text-ok" : "text-warn"}`} title={a.sha256 ?? undefined}>
                          {a.sha256 ? "SHA-256 ✓" : "No checksum"}
                        </span>
                        <Btn
                          sm cls="inline-flex items-center gap-1"
                          onClick={() => tm.openArtifactPreview(
                            subs.taskId, subs.manifest!.submissionId, aid, a.fileName ?? a.key, a.mimeType, a.sha256,
                          )}
                        >
                          <Eye aria-hidden="true" className="h-3 w-3" />Preview
                        </Btn>
                      </div>
                    </Row>
                  );
                })}
              </SubtlePanel>
            )}

            <ArtifactPreviewStudio
              preview={artifactPreview} loading={previewLoading} error={previewError}
              onCopy={(txt, name) => void tm.copy(txt, name)}
            />

            {subs.holdoutVerdicts && subs.holdoutVerdicts.length > 0 && (
              <SubtlePanel data-testid="cloak-tm-holdout-verdicts" className="space-y-1.5 text-[11.5px]">
                <p className="font-semibold text-[12px] flex items-center gap-1.5">
                  <Layers aria-hidden="true" className="h-3.5 w-3.5 text-sec" />
                  Sandboxed Holdout Verdicts ({formatCount(subs.holdoutVerdicts.length)})
                </p>
                {subs.holdoutVerdicts.map((v) => (
                  <div key={`${v.checkId}-${v.recordedAt}`} className="rounded border border-hairline bg-card p-2 space-y-1">
                    <Row>
                      <span className={`font-semibold ${v.passed ? "text-ok" : "text-err"}`}>
                        {v.passed ? "Passed" : `Failed (exit ${v.exitStatus})`} · {v.checkId}
                      </span>
                      <span className="text-sec">
                        {v.executedInSandbox ? "Verified sandbox" : "Unverified"} ·{" "}
                        <bdi dir="ltr" className="font-mono-cloak">{shortMiddle(v.outputSha256, 8, 6)}</bdi>
                      </span>
                    </Row>
                    {v.command && <p dir="ltr" className="font-mono-cloak text-[10.5px] text-sec break-all">$ {v.command}</p>}
                    {v.stdoutExcerpt && (
                      <pre dir="ltr" className="max-h-24 overflow-auto rounded bg-subtle p-1.5 font-mono-cloak text-[10.5px]">
                        {v.stdoutExcerpt}
                      </pre>
                    )}
                    {v.stderrExcerpt && (
                      <pre dir="ltr" className="max-h-20 overflow-auto rounded bg-err-bg p-1.5 font-mono-cloak text-[10.5px] text-err">
                        {v.stderrExcerpt}
                      </pre>
                    )}
                  </div>
                ))}
              </SubtlePanel>
            )}

            {subs.quarantined && (() => {
              const q = subs.quarantined;
              const nChecks = q.files.reduce((s, f) => s + (f.checkReport?.results.length ?? 0), 0);
              return (
                <SubtlePanel className="space-y-2 min-w-0">
                  <Row>
                    <span className="font-semibold">Automated Check Report (<bdi dir="ltr">{q.submissionId}</bdi>)</span>
                    <span className={q.allChecksPassed ? "text-ok text-[11.5px] font-medium" : "text-err text-[11.5px] font-medium"}>
                      {nChecks === 0 ? "No public checks" : q.allChecksPassed ? "Checks passed" : "Checks failed"}
                    </span>
                  </Row>
                  {q.holdoutReport && (
                    <div className="space-y-1 text-[11.5px]">
                      <p className="text-sec">
                        Hidden tests: {q.holdoutReport.passedCount}/{q.holdoutReport.totalCount} ({q.holdoutReport.scorePct}%) ·{" "}
                        {q.holdoutReport.executionBoundary}
                      </p>
                      {q.holdoutReport.results.map((r) => (
                        <p key={r.id} className={r.status === "passed" ? "text-ok" : r.status === "unsupported" ? "text-warn" : "text-err"}>
                          • [{humanizeToken(r.status)}] {r.label}: {r.detail}
                        </p>
                      ))}
                    </div>
                  )}
                  {(snap?.cleanRooms ?? []).some((cr) => cr.taskId === subs.taskId || cr.cleanRoomId === subs.taskId) && (
                    <div className="space-y-2 border-t border-hairline pt-2">
                      <fieldset disabled={busy} className="flex min-w-0 flex-wrap items-end gap-2">
                        <Field
                          label="Local project folder (optional)" placeholder="/path/to/repo" cls="flex-1 min-w-[160px]"
                          value={subs.projectRoot ?? ""}
                          onChange={(projectRoot) => {
                            tm.invalidateSubsSeq();
                            setSubs((p) => p && { ...p, projectRoot, deabstract: null, reintegration: null });
                          }}
                        />
                        <Btn sm disabled={busy} onClick={async () => {
                          const p = await pickFolderDialog();
                          if (p) {
                            tm.invalidateSubsSeq();
                            setSubs((cur) => cur && { ...cur, projectRoot: p, deabstract: null, reintegration: null });
                          }
                        }}>
                          Browse…
                        </Btn>
                        <Btn sm disabled={busy} onClick={tm.stageDiff}>Restore Names &amp; Preview Diff</Btn>
                      </fieldset>
                      {subs.deabstract && (
                        <div className="space-y-1.5 text-[11.5px]">
                          <div className="flex flex-wrap items-center gap-2">
                            <span className="font-medium text-ok">
                              Restored {formatTaskmarketPlural(subs.deabstract.totalRestored, "private name", "private names")}
                            </span>
                            {subs.deabstract.stagedDiffManifest && (
                              <>
                                <span className="text-sec">
                                  {plural(subs.deabstract.stagedDiffManifest.changes.length, "changed file", "changed files")}
                                </span>
                                <Btn
                                  sm primary
                                  disabled={busy || !subs.deabstract.stagedSessionId || !subs.deabstract.stagedDiffManifest.manifestSha256}
                                  onClick={tm.applyStagedDiff}
                                >
                                  Apply Changes to Project
                                </Btn>
                              </>
                            )}
                          </div>
                          {subs.deabstract.stagedDiffManifest?.changes.map((ch) => (
                            <pre
                              key={ch.relativePath} dir="ltr"
                              className="max-h-32 overflow-auto rounded border border-hairline bg-card p-2 font-mono-cloak text-[10.5px]"
                            >
                              {`${ch.kind.toUpperCase()}: ${ch.relativePath}\n${ch.previewDiff}`}
                            </pre>
                          ))}
                          {subs.reintegration && <p className="text-ok">Applied cleanly: {subs.reintegration.appliedPaths.join(", ")}</p>}
                        </div>
                      )}
                    </div>
                  )}
                </SubtlePanel>
              );
            })()}
          </div>
          );
        })()}
      </Modal>

      <Modal
        maxWidth="max-w-2xl" open={legalModalOpen} busy={busy} title="Taskmarket Legal Terms"
        subtitle="Terms of Service, Privacy Policy, Risk Disclosure, and Acceptable Use Policy."
        onClose={() => !busy && tm.closeLegalModal()}
      >
        <div data-testid="cloak-tm-legal-modal" className="space-y-3 text-[12.5px]">
          {error && <AlertBanner tone="err" title="Legal notice">{error}</AlertBanner>}
          {legalStatus || legalDoc ? (
            <LegalReviewBody
              checkTestId="cloak-tm-legal-confirm-check" acceptBtnId="cloak-tm-legal-accept-submit"
              walletMissingHint="Set up a Taskmarket wallet first"
              onAccept={() => void tm.handleAcceptLegal(true)} onClose={tm.closeLegalModal}
            />
          ) : !canBrowse ? (
            <div className="space-y-2.5">
              <p className="text-sec">
                No cached legal bundle is saved on this PC yet. Go online once with Cloud allowed to download and SHA-256 verify
                the Taskmarket legal terms.
              </p>
              <ModalFooterRow><Btn disabled={busy} onClick={tm.closeLegalModal}>Close</Btn></ModalFooterRow>
            </div>
          ) : error ? (
            <ModalFooterRow>
              <Btn disabled={busy} onClick={tm.closeLegalModal}>Close</Btn>
              <Btn primary disabled={busy} onClick={tm.openLegalReview}>Retry</Btn>
            </ModalFooterRow>
          ) : <p className="text-sec">Loading legal terms…</p>}
        </div>
      </Modal>

      <Modal
        maxWidth="max-w-xl" open={tourOpen} busy={busy} title="Set Up Taskmarket Wallet"
        subtitle={`Step ${tourStep + 1} of 3 · Wallet, Network & Legal Terms`} onClose={() => !busy && tm.finishTour()}
      >
        <div className="space-y-3 text-[12.5px]">
          {error && <AlertBanner tone="err" title="Setup error"><p dir="auto">{error}</p></AlertBanner>}
          {tourStep === 0 && (
            <div className="space-y-2.5">
              <p className="text-sec">
                Create a dedicated Taskmarket wallet sealed in your OS vault, or reuse an existing Cloak Cloud wallet.
              </p>
              <WalletSetupControls mode="tour" />
            </div>
          )}
          {tourStep === 1 && cfg && (
            <div className="space-y-3">
              <ToggleRow
                title="Enable Taskmarket actions" description="Allows supervised claims, bids, pitches, and task creation."
                checked={cfg.enabled} disabled={busy} onChange={(v) => void tm.act("update_config", { enabled: v })}
              />
              <div className="space-y-1.5 border-t border-hairline pt-2.5">
                <p className="text-[12px] font-medium text-ink">Active Taskmarket network</p>
                <div
                  role="radiogroup" aria-label="Tour Taskmarket network selector"
                  data-testid="cloak-tm-tour-network-selector" className="grid grid-cols-1 gap-1.5 sm:grid-cols-2"
                >
                  {H.CHAINS.map(([id, label]) => {
                    const selected = cfg.chainId === id;
                    return (
                      <button
                        key={id} type="button" role="radio" aria-checked={selected} data-testid={`cloak-tm-tour-chain-${id}`}
                        disabled={busy} onClick={() => void tm.act("update_config", { chainId: id }, `Switched to ${label}`)}
                        className={
                          "flex items-center justify-between rounded-[7px] border px-2.5 py-2 text-left text-[12px] "
                          + "cursor-pointer transition-colors "
                          + (selected
                            ? "border-strong bg-active font-semibold text-ink"
                            : "border-hairline bg-subtle text-sec hover:bg-hover hover:text-ink")
                        }
                      >
                        <span>{label}</span>
                        <span className="text-[10.5px] font-normal text-muted">{H.isTestnetChain(id) ? "Testnet" : "Mainnet"}</span>
                      </button>
                    );
                  })}
                </div>
              </div>
            </div>
          )}
          {tourStep === 2 && (
            <div data-testid="cloak-tm-tour-legal-step" className="space-y-2.5">
              <LegalReviewBody
                compact checkTestId="cloak-tm-tour-legal-check" acceptBtnId="cloak-tm-tour-legal-accept"
                draftTestId="cloak-tm-tour-legal-draft" walletMissingHint="Set up a Taskmarket wallet in Step 1 first"
                onAccept={() => void tm.handleAcceptLegal(false)}
              />
            </div>
          )}
          <ModalFooterRow cls="pt-2" left={<Btn sm disabled={busy} onClick={tm.finishTour}>Skip</Btn>}>
            {tourStep > 0 && <Btn disabled={busy} onClick={() => setTourStep((s) => s - 1)}>Back</Btn>}
            {tourStep < 2
              ? <Btn primary disabled={busy} onClick={() => setTourStep((s) => s + 1)}>Continue</Btn>
              : <Btn primary disabled={busy} onClick={tm.finishTour}>Done</Btn>}
          </ModalFooterRow>
        </div>
      </Modal>

      <SendToPrivateModal
        open={sendPrivSource !== null} initialSourceKind={sendPrivSource ?? "taskmarket"} torRunning={torRunning}
        securityProfile={state.offlineSessionEnforced ? "localOnly" : state.securityProfile}
        platform={state.platform} policyEpoch={snap?.policyEpoch} onClose={tm.closeSendPrivate}
        onStartTor={tm.onStartTor} onOpenGeneral={tm.onOpenGeneral} onCompleted={tm.onOpenFunds} onAnnounce={tm.onAnnounce}
      />

      <Modal
        open={Boolean(recoveryCodeModal)} busy={!recoverySavedAck} title="Save One-Time Account Recovery Code"
        subtitle="Displayed ONLY ONCE. Save it offline before closing."
        onClose={() => recoverySavedAck && setRecoveryCodeModal(null)}
      >
        {recoveryCodeModal && (
          <div data-testid="cloak-tm-recovery-code-modal" className="space-y-3 text-[12.5px]">
            <AlertBanner tone="warn" title="One-time secret — cannot be recovered later">
              <p>
                Chain {recoveryCodeModal.chainId} withdrawal address set to{" "}
                <bdi dir="ltr" className="font-mono-cloak break-all">{recoveryCodeModal.address}</bdi>.
              </p>
            </AlertBanner>
            <SubtlePanel className="flex flex-wrap items-center justify-between gap-2">
              <bdi dir="ltr" className="min-w-0 font-mono-cloak text-[13px] font-bold break-all">{recoveryCodeModal.code}</bdi>
              <Btn sm cls="inline-flex items-center gap-1 shrink-0" onClick={() => void tm.copyRecoveryCode(recoveryCodeModal.code)}>
                <Copy className="h-3.5 w-3.5 shrink-0" />Copy (60s clear)
              </Btn>
            </SubtlePanel>
            <label className="flex items-center gap-2 text-[12px] cursor-pointer">
              <input type="checkbox" checked={recoverySavedAck} onChange={(e) => setRecoverySavedAck(e.target.checked)} />
              <span>I have safely stored this one-time recovery code.</span>
            </label>
            <ModalFooterRow>
              <Btn primary disabled={!recoverySavedAck} onClick={() => setRecoveryCodeModal(null)}>Done</Btn>
            </ModalFooterRow>
          </div>
        )}
      </Modal>

      <Modal
        open={Boolean(liveReviewOp)} busy={busy} title="Confirm & Send" subtitle={liveReviewOp?.approvalSummary}
        onClose={() => !busy && setReviewOp(null)}
        footer={liveReviewOp ? (
          <ModalFooterRow>
            <Btn disabled={busy} onClick={() => setReviewOp(null)}>Close</Btn>
            {H.CANCELABLE_PHASES.has(liveReviewOp.phase) && (
              <Btn id="cloak-tm-modal-cancel-op" disabled={busy} onClick={async () => {
                const r = await tm.act<Cloak.TaskmarketOperationDto>("cancel_op", { opId: liveReviewOp.opId }, "Cancelled operation");
                if (r) setReviewOp(r);
              }}>
                Cancel Action
              </Btn>
            )}
            {liveReviewOp.phase === "prepared" && (
              <Btn
                id="cloak-tm-approve-only" disabled={busy || reviewNeedsOverlapAck}
                title={reviewNeedsOverlapAck ? "Confirm the private-doc overlap checkbox above first" : undefined}
                onClick={() => tm.handleApproveExec(false)}
              >
                <ShieldCheck aria-hidden="true" className="mr-1 inline h-3.5 w-3.5" />Approve Only
              </Btn>
            )}
            {reviewOpExecutable && (
              <Btn
                id="cloak-tm-approve-exec" primary disabled={busy || reviewNeedsOverlapAck || !hasVaultKey}
                title={!hasVaultKey ? "Set up a Taskmarket wallet first"
                  : reviewNeedsOverlapAck ? "Confirm the private-doc overlap checkbox above before sending" : undefined}
                onClick={() => tm.handleApproveExec(true)}
              >
                <Play aria-hidden="true" className="mr-1 inline h-3.5 w-3.5" />
                {liveReviewOp.phase === "approved" ? "Verify & Send Now" : "Confirm & Send"}
              </Btn>
            )}
            {H.RECOVERABLE_PHASES.has(liveReviewOp.phase) && (
              <Btn id="cloak-tm-modal-reconcile" primary disabled={busy} onClick={async () => {
                const r = await tm.act<Cloak.TaskmarketOperationDto>("retry_op", { opId: liveReviewOp.opId }, "Checked payment status");
                if (r) setReviewOp(r);
              }}>
                Resume / Reconcile
              </Btn>
            )}
          </ModalFooterRow>
        ) : undefined}
      >
        {liveReviewOp && (() => {
          const modalLegalBtn = (
            <Btn id="cloak-tm-modal-open-legal" primary sm disabled={busy} onClick={tm.openLegalReview}>
              Review &amp; Accept Terms…
            </Btn>
          );
          const isAcceptEscrowZero = (liveReviewOp.kind === "acceptSubmission" || liveReviewOp.kind === "acceptSubmissions")
            && liveReviewOp.escrowMicroUsd === 0;
          const reviewTone = liveReviewOp.phase === "completed" ? "ok"
            : H.RECOVERABLE_PHASES.has(liveReviewOp.phase) ? "warn" : liveReviewOp.phase === "failed" ? "err" : "info";
          const desc = liveReviewOp.kind === "createTask" ? H.parseCreateTaskDesc(liveReviewOp) : null;
          return (
            <div className="space-y-3 text-[12.5px]">
              {error && (
                <AlertBanner tone="err" title="Action error" actions={reviewLegalBlocked ? modalLegalBtn : undefined}>
                  <p dir="auto">{error}</p>
                </AlertBanner>
              )}
              {!error && reviewLegalBlocked && (
                <AlertBanner tone="warn" title="Legal terms required" actions={modalLegalBtn}>
                  <p dir="auto">Accept the current Taskmarket legal bundle before sending this operation.</p>
                </AlertBanner>
              )}
              {liveReviewOp.kind === "createTask" && (
                <AlertBanner tone="warn" title="Public task — visible on Taskmarket">
                  <p dir="auto">Review the exact public text below before signing. Private names redacted locally stay on this PC.</p>
                  {desc && (
                    <pre
                      dir="auto"
                      className="mt-1.5 max-h-36 overflow-y-auto whitespace-pre-wrap break-words rounded border border-hairline bg-card/80 p-2 font-sans text-[11.5px]"
                    >
                      {desc}
                    </pre>
                  )}
                </AlertBanner>
              )}
              <AlertBanner
                tone={reviewTone}
                icon={liveReviewOp.phase === "completed" || liveReviewOp.approvedByHuman
                  ? <CheckCircle2 className="h-4 w-4" /> : <ShieldAlert className="h-4 w-4" />}
                title={`${liveReviewOp.exactEffect} · ${H.PHASE_LABEL[liveReviewOp.phase] ?? humanizeToken(liveReviewOp.phase)}`}
              >
                <p dir="auto">
                  {liveReviewOp.userMessage
                    || (reviewOpExecutable
                      ? "Confirm the rail, cost, and safety checks below before sending." : "This action has already been dispatched.")}
                </p>
              </AlertBanner>
              {liveReviewOp.phase !== "prepared" && <OutcomePills op={liveReviewOp} actionLabel="Task Action" showVerified />}
              <SubtlePanel>
                <KvList rows={[
                  { label: "Rail", value: H.CHAIN_NAME[liveReviewOp.chainId] ?? `Chain ${liveReviewOp.chainId}` },
                  {
                    label: "Proposed by", show: Boolean(liveReviewOp.proposedBy),
                    value: liveReviewOp.proposedBy ? <bdi dir="auto">{liveReviewOp.proposedBy}</bdi> : undefined,
                  },
                  {
                    label: "Policy epoch", show: reviewPolicyEpoch != null,
                    value: reviewPolicyEpoch != null ? `Epoch #${reviewPolicyEpoch}` : "Live posture",
                  },
                  {
                    label: "Proposal digest", mono: true, show: Boolean(liveReviewOp.proposalHash),
                    value: liveReviewOp.proposalHash
                      ? <span title={liveReviewOp.proposalHash}>{shortMiddle(liveReviewOp.proposalHash, 14, 8)}</span> : undefined,
                  },
                  {
                    label: "Acceptance scope", show: Boolean(liveReviewOp.acceptanceScope),
                    value: liveReviewOp.acceptanceScope === "workerTask"
                      ? "Worker + task payment (submission ID saved as evidence)" : liveReviewOp.acceptanceScope,
                  },
                  { label: "Worker", value: liveReviewOp.workerAddress ?? "—", mono: true },
                  {
                    label: "Escrow / Fee / Max",
                    value: (
                      <bdi dir="ltr">
                        {isAcceptEscrowZero ? "Task escrow" : formatMicroUsd(liveReviewOp.escrowMicroUsd)} ·{" "}
                        {formatMicroUsd(liveReviewOp.feeCeilingMicroUsd)} · {formatMicroUsd(liveReviewOp.approvedMaxMicroUsd)}
                      </bdi>
                    ),
                  },
                  {
                    label: "Margin summary",
                    show: Boolean(
                      liveReviewOp.kind === "submitWork" && reviewBudget
                      && (reviewBudget.rewardMicroUsd > 0 || reviewBudget.spentCloudMicroUsd > 0),
                    ),
                    value: reviewBudget ? (
                      <bdi dir="ltr">
                        Reward {formatMicroUsd(reviewBudget.rewardMicroUsd)} − Cloud{" "}
                        {formatMicroUsd(reviewBudget.spentCloudMicroUsd)} −{" "}
                        Fee {formatMicroUsd(liveReviewOp.feeCeilingMicroUsd)} ={" "}
                        {H.fmtSignedUsd(reviewBudget.rewardMicroUsd - reviewBudget.spentCloudMicroUsd - liveReviewOp.feeCeilingMicroUsd)}
                      </bdi>
                    ) : undefined,
                  },
                  {
                    label: "File checksum", mono: true,
                    value: liveReviewOp.approvedArtifactSha256 ?? (liveReviewOp.artifactId ? "Locked on confirmation" : "N/A"),
                  },
                  { label: "Tx hash", value: liveReviewOp.paymentTxHash, mono: true, show: Boolean(liveReviewOp.paymentTxHash) },
                ]} />
              </SubtlePanel>
              {reviewRequestBodySummary.length > 0 && (
                <SubtlePanel data-testid="cloak-tm-modal-request-body" className="space-y-1.5">
                  <p className="text-[11.5px] font-semibold text-ink">Signed Request Details</p>
                  <KvList rows={reviewRequestBodySummary.map((f) => ({
                    label: f.label, mono: f.mono,
                    value: <span className={f.highlight ? "font-semibold text-ink break-all" : "break-all"}>{f.value}</span>,
                  }))} />
                </SubtlePanel>
              )}
              {reviewArt?.metadataScrubbed?.scrubbed && (
                <p className="text-[11.5px] text-ok">
                  Removed hidden file metadata: {reviewArt.metadataScrubbed.removedFields.join(", ")}
                </p>
              )}
              {reviewHasOverlap && reviewArt?.leakScan?.corpusOverlapHits && (
                <AlertBanner tone="warn" title="Private-doc overlap detected in deliverable">
                  <p dir="auto">
                    {reviewArt.leakScan.corpusOverlapHits.map((h) => `${h.sourceLabel} (${h.matchedWords}w)`).join(", ")}
                  </p>
                  <label className="mt-1.5 flex items-center gap-2 text-[12px] cursor-pointer">
                    <input type="checkbox" checked={overlapAck} onChange={(e) => setOverlapAck(e.target.checked)} />
                    <span>I reviewed this overlap and confirm the file is safe to publish.</span>
                  </label>
                </AlertBanner>
              )}
              {(liveReviewOp.kind === "createTask" || Boolean(reviewArt)) && (
                <div className="space-y-2">
                  <div className="flex flex-wrap items-center gap-2">
                    <Btn sm disabled={advisoryBusy} onClick={() => tm.runAdvisoryReview(liveReviewOp)}>
                      {advisoryBusy ? "Running Local Review…" : "Run Local Privacy Review ($0)"}
                    </Btn>
                    <span className="text-[11px] text-sec">Local model only · never cloud</span>
                  </div>
                  {advisoryReview && (
                    <AlertBanner
                      tone={advisoryReview.flagged ? "warn" : "ok"}
                      title={advisoryReview.flagged
                        ? `Local Review Flagged Concerns (${advisoryReview.modelId})`
                        : `Local Review Found No Issues (${advisoryReview.modelId})`}
                    >
                      <p dir="auto">{advisoryReview.summary}</p>
                      {advisoryReview.concerns.length > 0 && (
                        <ul className="mt-1 list-disc pl-4 text-[11.5px]">
                          {advisoryReview.concerns.map((c, i) => <li key={i}>{c}</li>)}
                        </ul>
                      )}
                    </AlertBanner>
                  )}
                </div>
              )}
              {reviewOpExecutable && (
                <SubtlePanel data-testid="cloak-tm-os-auth-gate" className="space-y-1">
                  <Row>
                    <span dir="auto" className="text-[12px] font-semibold">{osAuthLabel} Verification Required</span>
                    <span className="text-[11.5px] font-medium text-ok">Required</span>
                  </Row>
                  <p dir="auto" className="text-[11.5px] text-sec">
                    Clicking <strong>{liveReviewOp.phase === "approved" ? "Verify & Send Now" : "Confirm & Send"}</strong> prompts{" "}
                    <strong>{osAuthLabel}</strong> once, bound to{" "}
                    {reviewPolicyEpoch != null ? `Policy Epoch #${reviewPolicyEpoch}` : "your current security posture"} and this exact
                    proposal digest. Cancelling or running without {osAuthLabel} stops the action automatically.
                  </p>
                </SubtlePanel>
              )}
              <Row cls="text-[12px]">
                <span dir="auto" className="text-sec min-w-0 break-all">
                  Wallet: {hasVaultKey ? <bdi dir="ltr" className="font-mono-cloak text-ink">{walletAddr}</bdi> : "No wallet configured"}
                </span>
                <span className={`text-[11.5px] font-medium ${hasVaultKey && osManagedVault ? "text-ok" : "text-warn"}`}>
                  {hasVaultKey ? (osManagedVault ? "Vault-secured" : "Local key file") : "Set up wallet first"}
                </span>
              </Row>
            </div>
          );
        })()}
      </Modal>
      <BountyEntryComposerModal tm={tm} />
    </>
  );
}
