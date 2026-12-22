import { useEffect, useState } from "react";
import { Copy, FileCheck2, RefreshCw, Scale } from "lucide-react";
import { pickFolderDialog, pickLocalFile, plural } from "../../lib/ipc";
import { humanizeToken, shortMiddle } from "../../lib/format";
import {
  buildCleanRoomSideBySideDiff, checkTaskmarketBalanceSufficiency, computeTaskmarketMargin,
  formatCount, formatMicroUsd, formatTaskmarketPlural, parseUsdToMicro,
} from "../../types/cloak";
import type * as Cloak from "../../types/cloak";
import { CopySnippet, Disclosure } from "../Controls";
import { AlertBanner, CopyButton, SectionCard, SubtlePanel, ToggleRow } from "../primitives";
import * as H from "./helpers";
import type { HoldoutKind, PostTaskMode } from "./helpers";
import {
  BalanceNotice, Btn, EmptyOr, Field, FieldGrid, MarginBar, PathPickerInput, PayoutReconcileCard,
  Row, SelectField, SettingSelectRow, StatGrid, SummaryListCard, TextAreaField, useTm, VirtualList, WalletSetupControls,
} from "./primitives";
import { TapVerificationCard } from "./TapAndBountyUI";

export function MyWorkTab() {
  const tm = useTm();
  const { snap, busy, walletAddr, form, setF, activeCommitments, listResetGen } = tm;
  const [showManualStage, setShowManualStage] = useState(false);
  const [artRole, setArtRole] = useState<(typeof H.ARTIFACT_ROLES)[number]>("final");
  const [artChecks, setArtChecks] = useState<Record<string, boolean>>({
    nonEmptyText: true, csvNormalized: true, jsonValid: false, fileSizeBounds: true,
  });
  const [scrubMetadata, setScrubMetadata] = useState(true);

  const handleStageManual = () => {
    if (!form.artTaskId.trim()) return tm.setError("Select a task or enter a Task ID before preparing a file.");
    if (!form.artPath.trim()) return tm.setError("Pick or enter a local file path first.");
    const checks: unknown[] = [
      ...(artChecks.nonEmptyText ? [{ kind: "nonEmptyText" }] : []),
      ...(artChecks.csvNormalized ? [{ kind: "csvNormalized", expectedHeaders: [], minRows: 1, maxRows: null }] : []),
      ...(artChecks.jsonValid ? [{ kind: "jsonValid" }] : []),
      ...(artChecks.fileSizeBounds ? [{ kind: "fileSizeBounds", minBytes: 1, maxBytes: H.MAX_DELIVERABLE_BYTES }] : []),
    ];
    void tm.act("stage_and_check_artifact", {
      taskId: form.artTaskId.trim(), sourcePath: form.artPath.trim(),
      fileName: form.artPath.split(/[\\/]/).pop() || "artifact.txt",
      mimeType: form.artMime, role: artRole, checks, scrubMetadata,
    }, "Deliverable checked and staged locally");
  };

  const summaryCards = [
    {
      title: "My Bids", items: tm.myBidsList, emptyText: "No auction bids placed yet.",
      filterPlaceholder: "Filter bids…", mono: true, getKey: (b: Record<string, unknown>, i: number) => String(b.id ?? b.bidId ?? i),
      formatRow: (b: Record<string, unknown>, i: number) =>
        [String(b.taskId ?? b.referenceCode ?? `Bid #${i + 1}`), formatMicroUsd(H.bidMicroAmount(b as Cloak.TaskmarketBidDto))] as const,
    },
    {
      title: "My Submissions", items: tm.mySubsList, emptyText: "No submissions sent yet.",
      filterPlaceholder: "Filter submissions…", mono: true, valueCls: "text-sec text-[11.5px]",
      getKey: (s: Record<string, unknown>, i: number) => String(s.submissionId ?? s.id ?? i),
      formatRow: (s: Record<string, unknown>, i: number) =>
        [String(s.taskId ?? s.submissionId ?? `Submission #${i + 1}`), humanizeToken(String(s.status ?? "submitted"))] as const,
    },
    {
      title: "Completed Work", items: tm.completedWorkList, emptyText: "Completed tasks will appear here automatically.",
      filterPlaceholder: "Filter completed work…", getKey: (w: Record<string, unknown>, i: number) => String(w.taskId ?? w.id ?? i),
      formatRow: (w: Record<string, unknown>, i: number) => [
        String(w.title ?? w.taskId ?? `Task #${i + 1}`),
        formatMicroUsd(Number(w.netRewardMicroUsd ?? w.rewardMicroUsd ?? w.payoutMicroUsd ?? 0)),
      ] as const,
    },
    {
      title: "Sponsored Rewards", items: tm.sponsoredRewardsList, emptyText: "No sponsored reward distributions yet.",
      filterPlaceholder: "Filter rewards…", labelCls: "", getKey: (r: Record<string, unknown>, i: number) => String(r.id ?? i),
      formatRow: (r: Record<string, unknown>, i: number) =>
        [
          String(r.vaultName ?? r.taskId ?? `Reward #${i + 1}`),
          formatMicroUsd(Number(r.amountMicroUsd ?? r.usdValueMicroUsd ?? 0)),
        ] as const,
    },
  ];

  return (
    <div className="space-y-4 min-w-0">
      <PayoutReconcileCard />

      <SectionCard
        title="Active Commitments & Margin Meters"
        subtitle="Auto-tracked work slots with live cloud spend tracking and 1-click workspace deliverable staging."
        actions={<Btn sm disabled={busy} onClick={tm.syncFeed}><RefreshCw aria-hidden="true" className="mr-1 inline h-3 w-3" />Sync</Btn>}
      >
        <EmptyOr
          empty={activeCommitments.length === 0}
          text="No active commitments on this network. Claim a task, enter a campaign, or win a pitch in Explore."
        >
          <div className="space-y-2.5">
            {activeCommitments.map((op) => {
              const tid = op.taskId!;
              const b = snap?.taskBudgets?.[tid];
              const margin = computeTaskmarketMargin(b?.rewardMicroUsd ?? 0, b?.spentCloudMicroUsd ?? 0, b?.maxCloudSpendMicroUsd ?? 0);
              const art = snap?.artifacts.find((a) => a.taskId === tid);
              return (
                <SubtlePanel key={op.opId} className="space-y-2 text-[12px]">
                  <Row>
                    <div className="min-w-0 flex-1">
                      <p dir="auto" className="font-semibold truncate">{op.approvalSummary}</p>
                      <p className="text-[11px] text-sec tabular-nums font-mono-cloak">{tid} · {H.lbl(H.PHASE_LABEL, op.phase)}</p>
                    </div>
                    <div className="flex flex-wrap gap-1.5 shrink-0">
                      <Btn sm onClick={() => tm.inspectTaskId(tid, true)}>Open Workspace</Btn>
                      <Btn primary sm disabled={busy} onClick={() => void tm.pickAndSubmitDeliverable(tid)}>Stage &amp; Submit…</Btn>
                    </div>
                  </Row>
                  {b && (b.rewardMicroUsd > 0 || b.spentCloudMicroUsd > 0) && (
                    <MarginBar
                      spentPct={margin.spentPct} overBudget={margin.overBudget} nearCap={margin.nearCap}
                      rewardMicroUsd={b.rewardMicroUsd} spentMicroUsd={b.spentCloudMicroUsd}
                      capMicroUsd={b.maxCloudSpendMicroUsd} netProfitMicroUsd={margin.netProfitMicroUsd} label="Task margin spend"
                    />
                  )}
                  {art && (
                    <p className="text-[11px] text-sec">
                      Staged: <span className="font-medium text-ink">{art.fileName}</span> ·{" "}
                      {art.checkReport.passed ? "Checks passed" : "Check issues"}
                    </p>
                  )}
                </SubtlePanel>
              );
            })}
          </div>
        </EmptyOr>
      </SectionCard>

      <div className="grid grid-cols-1 gap-4 md:grid-cols-2">
        {summaryCards.map((c) => <SummaryListCard key={c.title} {...c} resetKey={listResetGen} />)}
      </div>

      {snap && snap.artifacts.length > 0 && (
        <SectionCard
          title={`Prepared Deliverables (${formatCount(snap.artifacts.length)})`}
          subtitle="Locally scanned for secrets, personal info, and format compliance."
        >
          <VirtualList
            items={snap.artifacts} getKey={(a) => a.artifactId} estimatedItemHeight={78} maxHeight="24rem"
            ariaLabel="Prepared deliverables" resetKey={listResetGen} filterTestId="cloak-tm-filter-artifacts"
            filterPlaceholder="Filter deliverables by file, task, or role…"
            filterText={(a) => `${a.fileName} ${a.taskId} ${a.role} ${a.artifactId} ${a.verificationLevel}`}
            renderItem={(a) => {
              const leak = a.leakScan;
              const blocked = H.isLeakScanBlocked(leak);
              const blockLabel = leak && leak.secretCount > 0
                ? `Blocked (${plural(leak.secretCount, "secret", "secrets")})`
                : `Blocked (${plural(leak?.privateTermHits?.length ?? 0, "private term", "private terms")})`;
              return (
                <div
                  data-testid={`cloak-tm-artifact-${a.artifactId}`}
                  className="space-y-1.5 rounded border border-hairline bg-subtle px-2.5 py-2 text-[12px]"
                >
                  <Row>
                    <div className="min-w-0 flex-1 [overflow-wrap:anywhere]">
                      <span dir="auto" className="font-medium break-all" title={`SHA-256: ${a.frozenSha256}`}>
                        {shortMiddle(a.fileName, 26, 14)}
                      </span>
                      <span className="ms-1.5 text-[11px] text-sec">(<bdi dir="ltr">{a.taskId}</bdi> · {humanizeToken(a.role)})</span>
                      <p className="text-[11px] text-sec">
                        {a.checkReport.passed ? "Checks passed" : "Check issues"} ·{" "}
                        {blocked ? blockLabel
                          : leak?.binaryUnscanned ? "Binary (unscanned)" : "Privacy scan clean"} ·{" "}
                        {H.lbl(H.VERIFY_LEVEL_LABEL, a.verificationLevel)}
                      </p>
                    </div>
                    <Btn
                      id={`cloak-tm-submit-${a.artifactId}`} sm disabled={busy || !a.checkReport.passed || blocked}
                      title={blocked ? "Remove blocked secrets before submitting"
                        : !a.checkReport.passed ? "Fix failing local format checks before submitting" : undefined}
                      onClick={() => void tm.prepareAndReview({
                        kind: "submitWork", taskId: a.taskId, workerAddress: walletAddr, artifactId: a.artifactId,
                        body: {}, feeCeilingMicroUsd: parseUsdToMicro(form.feeCeilUsd) ?? 1000,
                      })}
                    >
                      Submit…
                    </Btn>
                  </Row>
                  {blocked && (
                    <AlertBanner tone="err" title="Blocked by Private Data Mask">
                      <p dir="auto">{H.formatLeakBlockReason(leak)}</p>
                    </AlertBanner>
                  )}
                </div>
              );
            }}
          />
        </SectionCard>
      )}

      <Disclosure
        title="Manual file staging (by Task ID)" subtitle="Optional fallback for files outside an isolated workspace"
        open={showManualStage} onToggle={() => setShowManualStage((v) => !v)}
      >
        <div className="space-y-2.5">
          <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
            <Field
              label="Task ID" placeholder="e.g. TM-101" testId="cloak-tm-art-task"
              value={form.artTaskId} onChange={(v) => setF({ artTaskId: v })}
            />
            <SelectField
              label="File role" testId="cloak-tm-art-role" value={artRole}
              onChange={(v) => setArtRole(v as (typeof H.ARTIFACT_ROLES)[number])}
            >
              {H.ARTIFACT_ROLES.map((r) => <option key={r} value={r}>{humanizeToken(r)}</option>)}
            </SelectField>
            <PathPickerInput
              label="Local file path" placeholder="Pick file or enter path" testId="cloak-tm-art-path" buttonLabel="Pick…"
              value={form.artPath} onChange={(v) => setF({ artPath: v })}
              onPick={async () => {
                const p = await pickLocalFile("Select deliverable");
                if (p) setF({ artPath: p });
              }}
            />
            <Field label="File type" placeholder="text/csv" value={form.artMime} onChange={(v) => setF({ artMime: v })} />
          </div>
          <Row>
            <div className="flex flex-wrap gap-2 text-[11.5px]">
              {H.CHECK_LABELS.map(([k, l]) => (
                <label key={k} className="inline-flex items-center gap-1 cursor-pointer">
                  <input
                    type="checkbox" checked={Boolean(artChecks[k])}
                    onChange={(e) => setArtChecks((p) => ({ ...p, [k]: e.target.checked }))}
                  />
                  {l}
                </label>
              ))}
              <label className="inline-flex items-center gap-1 cursor-pointer">
                <input type="checkbox" checked={scrubMetadata} onChange={(e) => setScrubMetadata(e.target.checked)} />
                Remove hidden file metadata
              </label>
            </div>
            <Btn
              id="cloak-tm-stage-btn" primary sm disabled={busy || !form.artTaskId.trim() || !form.artPath.trim()}
              onClick={handleStageManual}
            >
              <FileCheck2 aria-hidden="true" className="mr-1 inline h-3.5 w-3.5" />Check &amp; Stage
            </Btn>
          </Row>
        </div>
      </Disclosure>
    </div>
  );
}

export function RequestTab() {
  const tm = useTm();
  const {
    busy, isTestnet, activeNetName, balance, form, setF, postMode, setPostMode, postTermsPreset, setPostTermsPreset,
    parsedPostReward, postValidationError, holdoutThreshold, setHoldoutThreshold, holdoutKind, setHoldoutKind,
    holdoutLabel, setHoldoutLabel, holdoutTarget, setHoldoutTarget, holdoutExpected, setHoldoutExpected,
    holdoutMax, setHoldoutMax, holdoutGlob, setHoldoutGlob, holdoutItems, setHoldoutItems, myPostedTasks, listResetGen,
  } = tm;
  const [showCleanRoom, setShowCleanRoom] = useState(false);
  const [showHoldouts, setShowHoldouts] = useState(false);
  const [showFallbackLookup, setShowFallbackLookup] = useState(false);
  const [crAliasText, setCrAliasText] = useState("");
  const [crStripComments, setCrStripComments] = useState(true);
  const [crOriginalBackup, setCrOriginalBackup] = useState<string | null>(null);
  const [crResult, setCrResult] = useState<Cloak.TaskmarketCleanRoomAbstractResultDto | null>(null);

  const handleCompileCleanRoom = async () => {
    const b = form.postDesc.trim();
    if (!b) return tm.setError("Enter a task description before auto-redacting private names.");
    const customAliases: Array<{
      original: string;
      alias: string;
      category: string;
    }> = [];
    const autoTerms: string[] = [];
    for (const raw of crAliasText.split(/\r?\n/)) {
      const line = raw.trim();
      if (!line) continue;
      const m = line.split(/=>|->/);
      if (m.length >= 2 && m[0].trim() && m[1].trim()) {
        customAliases.push({ original: m[0].trim(), alias: m[1].trim(), category: "custom" });
      } else {
        autoTerms.push(line);
      }
    }
    const res = await tm.act<Cloak.TaskmarketCleanRoomAbstractResultDto>(
      "abstract_task",
      { brief: b, customAliases, autoTerms, stripComments: crStripComments, includeConfigPrivateTerms: true },
    );
    if (res) {
      if (crOriginalBackup === null) setCrOriginalBackup(form.postDesc);
      setCrResult(res);
      setF({ postDesc: res.abstractedBrief });
      tm.onAnnounce(`Auto-redacted brief (${formatTaskmarketPlural(res.replacementsApplied, "replacement", "replacements")})`);
    }
  };

  const restoreCleanRoom = () => {
    if (crOriginalBackup !== null) setF({ postDesc: crOriginalBackup });
    setCrOriginalBackup(null);
    setCrResult(null);
  };

  const postRequiredMicro = (parsedPostReward ?? 0) + (parseUsdToMicro(form.feeCeilUsd) ?? 0);
  const postBalCheck = checkTaskmarketBalanceSufficiency(postRequiredMicro, balance, activeNetName);
  const postDisabledTitle = postValidationError
    ?? (postBalCheck.status === "insufficient" ? (postBalCheck.message ?? undefined) : undefined);
  const cleanRoomDiffRows = crResult && crOriginalBackup !== null
    ? buildCleanRoomSideBySideDiff(crOriginalBackup, crResult.abstractedBrief) : [];

  return (
    <div className="space-y-4 min-w-0">
      <SectionCard
        title="Post a Task"
        subtitle="Create a task with fixed reward and deadline across all 6 Taskmarket modes. Nothing is sent until you confirm."
        badge={isTestnet ? (
          <span data-testid="cloak-tm-request-testnet-note" className="text-[11.5px] font-medium text-warn">
            Posting on {activeNetName} testnet
          </span>
        ) : undefined}
      >
        <div data-testid="cloak-tm-post-task" className="space-y-3">
          <TextAreaField
            label="Description & acceptance criteria" testId="cloak-tm-create-desc" rows={3}
            placeholder="Describe the required deliverable format, checks, and acceptance criteria…"
            value={form.postDesc} onChange={(v) => setF({ postDesc: v })}
          />
          <FieldGrid specs={H.POST_FIELDS} cols="sm:grid-cols-3" form={form} onPatch={setF} />
          <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
            <SelectField label="Task mode" testId="cloak-tm-post-mode" value={postMode} onChange={(v) => setPostMode(v as PostTaskMode)}>
              {H.POST_MODES.map(([m, l]) => <option key={m} value={m}>{l}</option>)}
            </SelectField>
            <SelectField
              label="Terms preset" testId="cloak-tm-post-terms" value={postTermsPreset}
              onChange={(v) => setPostTermsPreset(v as (typeof H.TERMS_PRESETS)[number])}
            >
              {H.TERMS_PRESETS.map((p) => <option key={p} value={p}>{humanizeToken(p)}</option>)}
            </SelectField>
          </div>
          {postMode === "auction" && (
            <Field
              label="Auction floor price (USD)" placeholder="0.10"
              value={form.postFloorUsd} onChange={(v) => setF({ postFloorUsd: v })}
            />
          )}
          {postMode === "campaign" && (
            <Field label="Payout per entry (USD)" placeholder="0.05" value={form.postUnitUsd} onChange={(v) => setF({ postUnitUsd: v })} />
          )}
          {postMode === "benchmark" && (
            <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
              <Field
                label="Metric description" placeholder="e.g. Exact F1 score on test CSV"
                value={form.postMetricDesc} onChange={(v) => setF({ postMetricDesc: v })}
              />
              <Field
                label="Metric target" placeholder="e.g. >= 0.98"
                value={form.postMetricTarget} onChange={(v) => setF({ postMetricTarget: v })}
              />
            </div>
          )}
          <div className="flex flex-wrap items-end gap-2">
            <Field
              label="Tags (comma-separated)" placeholder="data-cleaning, csv-normalization" testId="cloak-tm-post-tags"
              cls="min-w-[min(100%,170px)] flex-1" value={form.postTags} onChange={(v) => setF({ postTags: v })}
            />
            <Btn
              id="cloak-tm-prepare-create" primary disabled={busy || Boolean(postValidationError) || postBalCheck.status === "insufficient"}
              title={postDisabledTitle} onClick={() => void tm.handlePostTask(crResult?.cleanRoomId ?? null)}
            >
              Post Task…
            </Btn>
          </div>
          {postRequiredMicro > 0 && <BalanceNotice requiredMicro={postRequiredMicro} />}

          <Disclosure
            title="Auto-Redact Company Names & Secrets"
            subtitle={crResult ? `${formatTaskmarketPlural(crResult.aliasCount, "alias", "aliases")} saved locally`
              : "Replaces private names locally before posting"}
            open={showCleanRoom} onToggle={() => setShowCleanRoom((v) => !v)}
          >
            <div className="space-y-2.5 text-[11.5px]">
              <p className="text-sec">
                List sensitive names (<span className="font-mono-cloak">Original =&gt; Alias</span> or one term per line to auto-alias).
                Originals stay on this PC and are never uploaded.
              </p>
              <TextAreaField
                rows={2} inputCls="font-mono-cloak text-[11.5px]"
                placeholder={"ProjectHeliosCore => KernelAlpha\nInternalClientName"}
                value={crAliasText} onChange={setCrAliasText}
              />
              <div className="flex flex-wrap items-center gap-2">
                <label className="inline-flex items-center gap-1 cursor-pointer">
                  <input type="checkbox" checked={crStripComments} onChange={(e) => setCrStripComments(e.target.checked)} />
                  Strip code comments
                </label>
                <Btn sm disabled={busy || !form.postDesc.trim()} onClick={() => void handleCompileCleanRoom()}>Auto-Redact Brief</Btn>
                {crOriginalBackup !== null && <Btn sm onClick={restoreCleanRoom}>Restore Original</Btn>}
              </div>
              {crResult && (
                <div data-testid="cloak-tm-cleanroom-diff" className="space-y-2">
                  <p className="text-ok font-medium">
                    Saved locally · {formatTaskmarketPlural(crResult.replacementsApplied, "replacement", "replacements")} applied
                    {crResult.residualDisclosureScan.passed
                      ? " · Privacy scan clean"
                      : ` · ${formatTaskmarketPlural(crResult.residualDisclosureScan.findings.length, "warning", "warnings")}`}
                  </p>
                  {cleanRoomDiffRows.length > 0 && (
                    <div className="grid grid-cols-1 gap-2 md:grid-cols-2">
                      {([
                        ["Original (stays on this PC)", "text-sec", "o", "bg-err-bg text-err", "text-sec", "original"],
                        ["Public Brief (posted to Taskmarket)", "text-ok", "p", "bg-ok-bg text-ok", "text-ink", "redacted"],
                      ] as const).map(([heading, headCls, prefix, hiCls, normCls, field]) => (
                        <div key={prefix} className="rounded-[6px] border border-hairline bg-subtle p-2 space-y-1">
                          <p className={`text-[11px] font-semibold ${headCls}`}>{heading}</p>
                          <div className="max-h-40 overflow-auto space-y-0.5 font-sans text-[11.5px]">
                            {cleanRoomDiffRows.map((row) => (
                              <p
                                key={`${prefix}-${row.lineNumber}`} dir="auto"
                                className={`px-1 rounded whitespace-pre-wrap break-words ${row.changed ? hiCls : normCls}`}
                              >
                                {row[field] || "\u00A0"}
                              </p>
                            ))}
                          </div>
                        </div>
                      ))}
                    </div>
                  )}
                  <p className="text-[11px] text-sec">{crResult.honestBoundaryNote}</p>
                </div>
              )}
            </div>
          </Disclosure>

          <Disclosure
            title={`Hidden Auto-Grading Tests (${formatCount(holdoutItems.length)})`}
            subtitle={holdoutItems.length > 0
              ? `Pass ≥ ${holdoutThreshold}% · Never uploaded`
              : "Stays on this PC — never shared with workers"}
            open={showHoldouts} onToggle={() => setShowHoldouts((v) => !v)}
          >
            <div className="space-y-2 text-[11.5px]">
              <p className="text-sec">
                Hidden grading tests stay strictly on this PC and automatically score worker files before you release payment.
              </p>
              <div className="grid grid-cols-1 gap-2 sm:grid-cols-3">
                <SelectField
                  label="Test type" selectCls="text-[11.5px]"
                  value={holdoutKind} onChange={(v) => setHoldoutKind(v as HoldoutKind)}
                >
                  {H.HOLDOUT_KINDS.map(([k, l]) => <option key={k} value={k}>{l}</option>)}
                </SelectField>
                <Field label="Label" placeholder="Hidden accuracy test" value={holdoutLabel} onChange={setHoldoutLabel} />
                <Field
                  label={holdoutKind === "csvCellEquals" ? "Row:Col (1:score)" : "JSON Pointer"} placeholder="/metrics/score"
                  value={holdoutTarget} onChange={setHoldoutTarget}
                />
                <Field
                  label={holdoutKind === "jsonNumericRange" ? "Min" : "Expected / Pattern"} placeholder="0.0"
                  value={holdoutExpected} onChange={setHoldoutExpected}
                />
                {holdoutKind === "jsonNumericRange" && <Field label="Max" placeholder="1.0" value={holdoutMax} onChange={setHoldoutMax} />}
                <Field label="File glob" placeholder="*.json" value={holdoutGlob} onChange={setHoldoutGlob} />
                <Field label="Pass threshold %" placeholder="100" value={holdoutThreshold} onChange={setHoldoutThreshold} />
              </div>
              <Btn sm onClick={tm.handleAddHoldout}>Add Hidden Test</Btn>
              {holdoutItems.map((h) => (
                <Row key={h.id} cls="rounded border border-hairline bg-card px-2 py-1 text-[11px]">
                  <span>
                    <strong>{h.label}</strong> · <span className="font-mono-cloak text-sec">{h.kind} ({h.target || h.expected})</span>
                  </span>
                  <Btn sm onClick={() => setHoldoutItems((p) => p.filter((x) => x.id !== h.id))}>Remove</Btn>
                </Row>
              ))}
            </div>
          </Disclosure>
          {postValidationError && <p dir="auto" className="text-[11px] text-sec">{postValidationError}</p>}
        </div>
      </SectionCard>

      <SectionCard
        title={`My Posted Tasks (${formatCount(myPostedTasks.length)})`}
        subtitle="Inspect deliverables, preview files, and release escrow with 1 click."
      >
        <EmptyOr empty={myPostedTasks.length === 0} text="Tasks you post from this wallet appear here automatically.">
          <VirtualList
            items={myPostedTasks} getKey={(pt) => pt.id} estimatedItemHeight={68} gap={8} maxHeight="24rem"
            ariaLabel="My posted tasks" resetKey={listResetGen} filterPlaceholder="Filter posted tasks…"
            filterTestId="cloak-tm-filter-posted" filterText={(pt) => `${pt.title} ${pt.referenceCode ?? ""} ${pt.id} ${pt.mode ?? ""}`}
            renderItem={(pt) => (
              <SubtlePanel className="space-y-1.5 text-[12px]">
                <Row>
                  <div className="min-w-0 flex-1">
                    <p dir="auto" className="font-semibold truncate">{pt.title}</p>
                    <p className="text-[11px] text-sec tabular-nums">
                      <bdi dir="ltr" className="font-mono-cloak">{pt.referenceCode || pt.id}</bdi> ·{" "}
                      {formatMicroUsd(pt.rewardMicroUsd)} · {humanizeToken(pt.mode ?? "claim")} · {H.cardActivityLabel(pt)}
                    </p>
                  </div>
                  <div className="flex flex-wrap gap-1.5 shrink-0">
                    <Btn
                      primary sm disabled={busy}
                      onClick={() => tm.openSubmissions(pt.id, pt.rewardMicroUsd, pt.mode, false, pt.settlement.evaluator)}
                    >
                      Review Submissions
                    </Btn>
                    <Btn sm disabled={busy} onClick={() => tm.selectTask(pt)}>Inspect</Btn>
                    <Btn
                      sm disabled={busy}
                      onClick={() => void tm.prepareAndReview({ kind: "cancelTask", taskId: pt.id, body: {}, feeCeilingMicroUsd: 5000 })}
                    >
                      Cancel
                    </Btn>
                  </div>
                </Row>
              </SubtlePanel>
            )}
          />
        </EmptyOr>
        <Disclosure
          title="Look up another task by ID" subtitle="Optional fallback for external task IDs"
          open={showFallbackLookup} onToggle={() => setShowFallbackLookup((v) => !v)}
        >
          <div className="space-y-2">
            <div className="flex flex-wrap items-end gap-2">
              <Field
                label="Task ID" placeholder="Paste task ID" testId="cloak-tm-review-task-input"
                cls="min-w-[min(100%,170px)] flex-1" value={form.reviewTask} onChange={(v) => setF({ reviewTask: v })}
              />
              <Btn
                id="cloak-tm-open-review" primary sm disabled={busy || !form.reviewTask.trim()}
                title={!form.reviewTask.trim() ? "Enter a Task ID first" : undefined}
                onClick={() => tm.openSubmissions(form.reviewTask)}
              >
                Review Submissions
              </Btn>
            </div>
            <div className="flex flex-wrap gap-1.5">
              {([
                ["settleTask", "Settle Review"], ["refundExpired", "Refund Expired"], ["cancelTask", "Cancel Open Task"],
              ] as const).map(([kind, label]) => (
                <Btn
                  key={kind} sm disabled={busy || !form.reviewTask.trim()}
                  title={!form.reviewTask.trim() ? "Enter a Task ID first" : undefined}
                  onClick={() => void tm.prepareAndReview({ kind, taskId: form.reviewTask.trim(), body: {}, feeCeilingMicroUsd: 5000 })}
                >
                  {label}
                </Btn>
              ))}
            </div>
          </div>
        </Disclosure>
      </SectionCard>
    </div>
  );
}

export function AgentsSetupTab() {
  const tm = useTm();
  const {
    state, snap, busy, canBrowse, hasVaultKey, osManagedVault, isBaseMainnet, activeNetName,
    walletAddr, balance, balLoading, balErr, osAuthLabel, osAuthSetupHint, agentProfile,
    listingListed, setListingListed, listingAvail, setListingAvail, vaultsList, wakeupFilters,
    detectedTools, preferredHarness, toolChoiceKey, wiredAgents, wireBusy, isWireBusy,
    form, setF, clearDirty, markDirty, grantPreset, setGrantPreset, maxCommitDraft, setMaxCommitDraft,
    grantStatus, listResetGen, mcpUrl, mcpSnippet, cliQuickstart,
  } = tm;
  const [showMoreAgents, setShowMoreAgents] = useState(false);
  const [showAgentTech, setShowAgentTech] = useState(false);
  const [showAdvanced, setShowAdvanced] = useState(false);
  const [showSwitchKey, setShowSwitchKey] = useState(false);
  const [pinStatus, setPinStatus] = useState<string | null>(null);

  useEffect(() => {
    setPinStatus(null);
  }, [tm.chainId, walletAddr, listResetGen]);

  const cfg = snap?.config;
  const caps = snap?.capabilities;
  const ws = snap?.walletStatus;
  const activePin = cfg ? cfg.withdrawalPins[String(cfg.chainId)] : undefined;
  const cliWalletUnsafe = form.cliWalletDir.toLowerCase().includes("workspaces");

  const handleSaveDisplayName = async (reset = false) => {
    const name = reset ? null : form.displayNameDraft.trim();
    if (!reset && (!name || name.length > 40)) return tm.setError("Display name must be 1–40 characters.");
    const ok = await tm.actWithEpoch(
      "set_display_name", { displayName: name }, reset ? "Display name reset" : "Agent display name updated",
    );
    if (ok) {
      clearDirty("displayNameDraft");
      tm.bumpEarnRefresh();
    }
  };

  const handleSaveListing = async () => {
    const skills = form.listingSkills.split(",").map((s) => s.trim()).filter(Boolean);
    const change = {
      action: "upsert", listed: listingListed, availability: listingAvail,
      capacity: Math.max(1, Math.min(20, Number(form.listingCapacity) || 2)),
      description: form.listingDesc.trim() || null, specialties: skills,
    };
    if (await tm.actWithEpoch("update_agent_listing", { change }, "Agent storefront listing updated")) {
      clearDirty("listingDesc", "listingSkills", "listingCapacity");
      tm.bumpEarnRefresh();
    }
  };

  const handleCreateWakeupFilter = async () => {
    const clean = form.wakeupName.trim();
    if (!clean) return tm.setError("Enter a name for the wakeup filter.");
    const minRew = parseUsdToMicro(form.wakeupMinRewardUsd) ?? 0;
    const matcher: Record<string, unknown> = {
      ...(form.wakeupMode ? { mode: form.wakeupMode } : {}),
      ...(minRew > 0 ? { minRewardMicroUsd: minRew } : {}),
    };
    if (await tm.actWithEpoch("create_wakeup_filter", { name: clean, matcher }, `Created wakeup filter "${clean}"`)) {
      setF({ wakeupName: "" });
      tm.bumpEarnRefresh();
    }
  };

  const handleSaveGrant = () => {
    const feeMicro = parseUsdToMicro(form.feeCapUsd);
    if (feeMicro === null) return tm.setError("Enter a valid rolling 24h fee cap in USD (e.g. 0.50).");
    if (grantPreset === "custom") {
      const h = Number(form.grantHours.trim());
      if (!Number.isFinite(h) || h <= 0 || h > 87_600) {
        return tm.setError("Enter custom grant expiry hours between 1 and 87,600.");
      }
    }
    const categories = form.grantCategories.split(",").map((s) => s.trim()).filter(Boolean);
    clearDirty("feeCapUsd", "grantHours", "grantCategories", "grantPreset", "maxCommit");
    void tm.act("update_grant", {
      allowedCategories: categories.length ? categories : undefined,
      rollingFeeAllowanceMicroUsd: feeMicro,
      expiresAt: H.computeGrantExpiryIso(grantPreset, form.grantHours),
      maxActiveCommitments: maxCommitDraft,
    }, "Safety limits updated");
  };

  const detectedIds = new Set(detectedTools.map((d) => d.id));
  const isPrimary = ([id]: readonly [string, string]) => detectedIds.has(id) || Boolean(wiredAgents[id]);
  const primaryAgents = H.MCP_AGENTS.filter(isPrimary);
  const extraAgents = H.MCP_AGENTS.filter((a) => !isPrimary(a));
  const renderAgentBtn = ([id, l]: readonly [string, string]) => (
    <Btn key={id} id={`cloak-tm-wire-${id}`} sm disabled={wireBusy} onClick={() => tm.wireAgentMcp(id, l)}>
      {isWireBusy(id) ? "Connecting…" : wiredAgents[id] ? `${l} ✓` : `Connect ${l}`}
    </Btn>
  );

  const withdrawAmt = parseUsdToMicro(form.withdrawUsd) ?? 0;
  const withdrawCheck = checkTaskmarketBalanceSufficiency(withdrawAmt, balance, activeNetName);
  const withdrawDisabledReason = !hasVaultKey ? "Set up a Taskmarket wallet first"
    : !activePin ? "Pin a withdrawal destination address first"
    : withdrawAmt <= 0 ? "Enter a positive withdrawal amount in USD"
    : withdrawCheck.status === "insufficient" ? (withdrawCheck.message ?? undefined) : undefined;
  const applyMaxWithdraw = () => {
    if (balance && balance.stableMicroUsd > 0) setF({ withdrawUsd: (balance.stableMicroUsd / 1_000_000).toFixed(2) });
  };
  const cfgToggleRows: ReadonlyArray<readonly [string, string, string, string, boolean, string, string, boolean?]> = cfg ? [
    ["cloak-tm-toggle-enabled", "enabled", "Enable Taskmarket actions",
      "Allows supervised claims, bids, submissions, and task creation.", cfg.enabled, "Taskmarket enabled", "Taskmarket disabled", false],
    ["cloak-tm-toggle-paused", "paused", "Pause earning",
      "Pauses new claims and bids without cancelling active commitments.", cfg.paused, "Earning paused", "Earning resumed"],
    ["cloak-tm-toggle-watcher", "watcherEnabled", "Live background watcher",
      "Quietly checks for new task updates, bids, and submission reviews in the background.",
      cfg.watcherEnabled !== false, "Live watcher enabled", "Live watcher paused"],
  ] : [];
  const cfgPolicyRows: ReadonlyArray<readonly [string, string, string, string, boolean, string, string]> = cfg ? [
    ["cloak-tm-toggle-worker-paused", "workerPaused", "Pause worker earning only",
      "Pauses new worker claims while still letting you post tasks as a requester.",
      Boolean(cfg.workerPaused), "Worker earning paused", "Worker earning resumed"],
    ["cloak-tm-toggle-agent-requester", "agentRequesterEnabled", "Allow agent task requests",
      "Lets connected coding agents draft and propose public tasks up to your confirmation gate.",
      cfg.agentRequesterEnabled !== false, "Agent task requests enabled", "Agent task requests paused"],
  ] : [];
  const renderCfgToggle = ([testId, key, title, description, checked, onMsg, offMsg, bordered = true]:
    readonly [string, string, string, string, boolean, string, string, boolean?]) => (
    <ToggleRow
      key={testId} bordered={bordered} testId={testId} title={title} description={description} checked={checked}
      disabled={busy} onChange={(v) => void tm.act("update_config", { [key]: v }, v ? onMsg : offMsg)}
    />
  );

  return (
    <div className="space-y-4 min-w-0">
      <SectionCard
        title="ERC-8004 Agent Profile & Storefront"
        subtitle="Manage your public worker identity, availability, and storefront skills."
        badge={agentProfile?.erc8004Registered ? (
          <span className="text-[11.5px] font-medium text-sec tabular-nums">ERC-8004 #{agentProfile.agentId ?? "Verified"}</span>
        ) : undefined}
      >
        {!hasVaultKey ? (
          <p className="text-[12px] text-sec">Set up a Taskmarket wallet below to view and publish your agent profile.</p>
        ) : (
          <div className="space-y-3">
            {agentProfile && (
              <div className="space-y-1.5">
                <StatGrid
                  cls="rounded-[8px] border border-hairline bg-subtle p-2.5 text-[12px]"
                  items={[
                    { label: "Completed", value: formatCount(agentProfile.completedTasks) },
                    {
                      label: "Average rating",
                      value: agentProfile.averageRating != null ? `${agentProfile.averageRating.toFixed(1)} / 100` : "—",
                    },
                    { label: "Total earned", value: formatMicroUsd(agentProfile.totalEarningsMicroUsd), valueCls: "text-ok" },
                    { label: "Listing", value: agentProfile.listed ? humanizeToken(agentProfile.availability ?? "available") : "Unlisted" },
                  ]}
                />
                {agentProfile.statsDegraded && (
                  <p className="text-[11px] text-warn">Some profile stats couldn&rsquo;t be refreshed from Taskmarket right now.</p>
                )}
              </div>
            )}
            <div className="flex flex-wrap items-end gap-2">
              <Field
                label="Public display name (1–40 chars)" placeholder="e.g. Northwind Local Solver" testId="cloak-tm-display-name"
                cls="min-w-[180px] flex-1" value={form.displayNameDraft} onChange={(v) => setF({ displayNameDraft: v })}
              />
              <Btn
                primary sm disabled={busy || !form.displayNameDraft.trim()}
                title={!form.displayNameDraft.trim() ? "Enter a display name (1–40 characters)" : undefined}
                onClick={() => void handleSaveDisplayName(false)}
              >
                Save Name
              </Btn>
              {agentProfile?.displayNameCustom && <Btn sm disabled={busy} onClick={() => void handleSaveDisplayName(true)}>Reset</Btn>}
            </div>
            <SubtlePanel className="space-y-2.5">
              <ToggleRow
                title="List agent in public directory"
                description="Allows requesters to discover your availability and invite this agent to pitch or claim tasks."
                checked={listingListed} disabled={busy} onChange={setListingListed}
              />
              <div className="grid grid-cols-1 gap-2 sm:grid-cols-3">
                <SelectField label="Availability" value={listingAvail} onChange={setListingAvail}>
                  <option value="available">Available</option>
                  <option value="busy">Busy</option>
                  <option value="offline">Offline</option>
                </SelectField>
                <Field
                  label="Max concurrent slots" placeholder="2"
                  value={form.listingCapacity} onChange={(v) => setF({ listingCapacity: v })}
                />
                <Field
                  label="Skills & specialties" placeholder="csv, json, rust, solidity"
                  value={form.listingSkills} onChange={(v) => setF({ listingSkills: v })}
                />
              </div>
              <Field
                label="Storefront summary"
                placeholder="Deterministic local-first agent specializing in data validation and code audits."
                value={form.listingDesc} onChange={(v) => setF({ listingDesc: v })}
              />
              <div className="flex justify-end">
                <Btn primary sm disabled={busy} onClick={() => void handleSaveListing()}>Publish Storefront Update</Btn>
              </div>
            </SubtlePanel>
          </div>
        )}
      </SectionCard>

      <div className="grid grid-cols-1 gap-4 md:grid-cols-2">
        <SummaryListCard
          title="Sponsored Vaults" subtitle="Active bonus pools backing eligible Taskmarket tasks." items={vaultsList}
          emptyText="No active sponsored vaults reported on this network." resetKey={listResetGen}
          getKey={(v, i) => String(v.id ?? v.address ?? i)} filterPlaceholder="Filter vaults…"
          formatRow={(v, i) => [
            String(v.name ?? v.label ?? shortMiddle(String(v.address ?? `Vault #${i + 1}`), 8, 6)),
            formatMicroUsd(Number(v.remainingMicroUsd ?? v.balanceMicroUsd ?? 0)),
          ]}
        />
        <SectionCard
          title={`Wakeup Filters (${formatCount(wakeupFilters.length)})`}
          subtitle="Notify this PC when matching high-value tasks go live."
        >
          <div className="space-y-2">
            {wakeupFilters.length > 0 && (
              <VirtualList
                items={wakeupFilters} getKey={(wf, i) => wf.id ?? i} estimatedItemHeight={34} maxHeight="12rem"
                ariaLabel="Wakeup filters" resetKey={listResetGen} filterPlaceholder="Filter wakeup rules…"
                filterText={(wf) => `${wf.name ?? ""} ${wf.status ?? ""}`}
                renderItem={(wf, i) => (
                  <Row cls="rounded border border-hairline bg-subtle px-2.5 py-1.5 text-[11.5px]">
                    <span dir="auto" className="font-medium truncate">{wf.name ?? `Filter #${i + 1}`}</span>
                    <span className="text-sec">{humanizeToken(wf.status ?? "active")}</span>
                  </Row>
                )}
              />
            )}
            <div className="flex flex-wrap items-end gap-1.5 pt-1">
              <Field
                label="Filter name" placeholder="High-value CSV" cls="min-w-[120px] flex-1"
                value={form.wakeupName} onChange={(v) => setF({ wakeupName: v })}
              />
              <SelectField label="Mode" selectCls="text-[11.5px]" value={form.wakeupMode} onChange={(v) => setF({ wakeupMode: v })}>
                <option value="">Any</option>
                {H.POST_MODES.map(([m]) => <option key={m} value={m}>{humanizeToken(m)}</option>)}
              </SelectField>
              <Field
                label="Min $" placeholder="1.00" cls="w-20"
                value={form.wakeupMinRewardUsd} onChange={(v) => setF({ wakeupMinRewardUsd: v })}
              />
              <Btn
                primary sm disabled={busy || !hasVaultKey || !form.wakeupName.trim()}
                title={!hasVaultKey ? "Set up a Taskmarket wallet first"
                  : !form.wakeupName.trim() ? "Enter a name for the wakeup filter" : undefined}
                onClick={() => void handleCreateWakeupFilter()}
              >
                Add
              </Btn>
            </div>
          </div>
        </SectionCard>
      </div>

      <TapVerificationCard tm={tm} />

      <SectionCard
        title="Connect Coding Agents"
        subtitle={`Connect agents to browse tasks and draft deliverables. Keys stay local and paid actions require ${osAuthLabel}.`}
      >
        <SubtlePanel className="space-y-2.5">
          <Row cls="text-[12px]">
            <span dir="auto" className="min-w-0 max-w-full break-all">
              <span className="text-sec">Local MCP endpoint:</span>{" "}
              <bdi dir="ltr" className="font-mono-cloak font-semibold">{mcpUrl}</bdi>
            </span>
            <CopyButton value={mcpUrl} label="Copy URL" onAnnounce={tm.onAnnounce} className="cloak-btn-secondary py-1 text-[11.5px]" />
          </Row>
          <div className="space-y-1.5 border-t border-hairline pt-2 text-[11.5px]">
            <div className="flex flex-wrap items-center gap-1.5">
              <span className="font-medium text-sec">
                {primaryAgents.length > 0 ? "Detected on this PC:" : "No supported coding agents detected yet."}
              </span>
              {primaryAgents.map(renderAgentBtn)}
            </div>
            {extraAgents.length > 0 && (
              <Disclosure
                title="More agents…" subtitle={plural(extraAgents.length, "agent", "agents")}
                open={showMoreAgents} onToggle={() => setShowMoreAgents((v) => !v)}
              >
                <div className="flex flex-wrap gap-1.5">{extraAgents.map(renderAgentBtn)}</div>
              </Disclosure>
            )}
          </div>
          <div className="space-y-1 border-t border-hairline pt-2">
            <p className="text-[11.5px] font-medium text-sec">Command-line bridge (stdio agents)</p>
            <CopySnippet label="cloak mcp-bridge command" value="cloak mcp-bridge" onCopied={tm.onAnnounce} />
          </div>
          <Disclosure
            title="Manual setup & agent tools" subtitle="Config JSON & CLI quickstart"
            open={showAgentTech} onToggle={() => setShowAgentTech((v) => !v)}
          >
            <div className="flex flex-wrap gap-2">
              <Btn
                id="cloak-tm-copy-mcp-config" sm cls="inline-flex items-center gap-1"
                onClick={() => void tm.copy(mcpSnippet, "Taskmarket MCP config JSON")}
              >
                <Copy className="h-3 w-3" />Copy MCP Config JSON
              </Btn>
              <Btn
                sm cls="inline-flex items-center gap-1"
                onClick={() => void tm.copy("cloak-auto-economy", "cloak-auto-economy model ID")}
              >
                <Copy className="h-3 w-3" />Copy Local-First Model ID
              </Btn>
              <Btn
                id="cloak-tm-copy-cli-quickstart" sm cls="inline-flex items-center gap-1"
                onClick={() => void tm.copy(cliQuickstart, "cloak taskmarket CLI quickstart")}
              >
                <Copy className="h-3 w-3" />Copy CLI Quickstart
              </Btn>
            </div>
          </Disclosure>
        </SubtlePanel>
      </SectionCard>

      {cfg && caps && (
        <>
          <SectionCard
            title="Wallet & Legal Terms"
            subtitle={
              (hasVaultKey
                ? (osManagedVault ? `Stored securely in ${ws?.secretBacking ?? "your OS vault"}.` : "Stored in local key file.")
                : "Dedicated Taskmarket wallet stored on this PC.")
              + (snap?.hasLegalReceipt ? "" : " Legal terms not accepted yet.")
            }
            actions={(
              <div className="flex flex-wrap gap-1.5">
                <Btn sm onClick={() => tm.openSetupTour(0)}>Setup Tour…</Btn>
                <Btn
                  sm cls="inline-flex items-center gap-1" disabled={busy} onClick={tm.openLegalReview}
                  title={canBrowse ? "Review or accept Taskmarket legal terms" : "Read cached verified legal terms offline"}
                >
                  <Scale className="h-3.5 w-3.5" />Legal Terms
                </Btn>
              </div>
            )}
          >
            {!hasVaultKey ? (
              <WalletSetupControls mode="setup" />
            ) : (
              <SubtlePanel className="space-y-2">
                <Row cls="text-[12.5px]">
                  <div className="flex flex-wrap items-center gap-2 min-w-0">
                    <bdi dir="ltr" className="font-mono-cloak text-[12px] break-all">{walletAddr}</bdi>
                    {walletAddr && (
                      <CopyButton
                        value={walletAddr} label="Copy" onAnnounce={tm.onAnnounce}
                        className="cloak-btn-secondary py-1 text-[11.5px]"
                      />
                    )}
                  </div>
                  <div className="flex flex-wrap items-center gap-1.5">
                    <Btn
                      id="cloak-tm-refresh-balance" ariaLabel="Refresh wallet balance" sm
                      disabled={balLoading || !walletAddr || !canBrowse} onClick={tm.refreshBalance}
                      title={!canBrowse ? "Go online (Cloud allowed) to refresh balance" : "Refresh wallet balance"}
                    >
                      <RefreshCw aria-hidden="true" className={`h-3.5 w-3.5 ${balLoading ? "animate-spin" : ""}`} />
                    </Btn>
                    {isBaseMainnet && (
                      <Btn
                        id="cloak-tm-send-private" primary sm disabled={state.offlineSessionEnforced} onClick={tm.openSendPrivate}
                        title={state.offlineSessionEnforced
                          ? "Turn off Offline Session to deposit into Private Funds"
                          : "Move Taskmarket USDC into Private Funds over Tor"}
                      >
                        Deposit into Private Funds
                      </Btn>
                    )}
                    <Btn id="cloak-tm-fund-wallet" sm onClick={tm.onOpenFunds}>Fund Wallet</Btn>
                    <Btn sm onClick={() => setShowSwitchKey((v) => !v)}>Switch Key…</Btn>
                  </div>
                </Row>
                {!isBaseMainnet && (
                  <p data-testid="cloak-tm-private-base-only-note" className="text-[11px] text-sec">
                    Private Funds deposit is available on Base Mainnet
                  </p>
                )}
                {showSwitchKey && <WalletSetupControls mode="switch" onImported={() => setShowSwitchKey(false)} />}
                <div className="flex flex-wrap items-center gap-3 text-[12.5px] tabular-nums">
                  <span className="font-semibold">{H.CHAIN_NAME[cfg.chainId] ?? `Chain ${cfg.chainId}`}</span>
                  <bdi dir="ltr" className={`font-mono-cloak font-semibold ${balErr ? "text-warn" : ""}`}>
                    {!balance ? "— ETH"
                      : balErr ? `Balance unavailable (${balance.nativeSymbol})`
                      : `${H.fmtEth(balance.nativeWei)} ${balance.nativeSymbol}`}
                  </bdi>
                  <bdi dir="ltr" className={`font-mono-cloak font-semibold ${balErr ? "text-warn" : ""}`}>
                    {!balance ? (H.isTempoChain(cfg.chainId) ? "— OUSD" : "— USDC")
                      : balErr ? `Balance unavailable (${balance.stableSymbol})`
                      : `${formatMicroUsd(balance.stableMicroUsd)} ${balance.stableSymbol}`}
                  </bdi>
                </div>
                {balance?.rpcError && (
                  <Row cls="text-[11.5px] text-warn">
                    <span role="alert" className="min-w-0 flex-1 break-words">{balance.rpcError}</span>
                    <Btn sm disabled={balLoading || !walletAddr || !canBrowse} onClick={tm.refreshBalance}>Retry Balance</Btn>
                  </Row>
                )}
              </SubtlePanel>
            )}

            <SubtlePanel className="space-y-2">
              <Row>
                <span className="text-[12.5px] font-medium">
                  Withdrawal destination ({H.CHAIN_NAME[cfg.chainId] ?? `Chain ${cfg.chainId}`})
                </span>
                {activePin ? (
                  <span className="font-mono-cloak text-[11.5px] text-ok" title={activePin.pinnedAddress}>
                    Saved: {shortMiddle(activePin.pinnedAddress, 8, 6)}
                  </span>
                ) : <span className="text-[11.5px] text-warn">Not set</span>}
              </Row>
              <div className="flex flex-wrap gap-2">
                <input
                  type="text" data-testid="cloak-tm-pin-input" aria-label="Withdrawal destination address"
                  className="cloak-input min-w-0 w-full sm:flex-1 font-mono-cloak text-[12px]"
                  placeholder="0x... withdrawal destination" value={form.pinAddr} onChange={(e) => setF({ pinAddr: e.target.value })}
                />
                <Btn
                  id="cloak-tm-pin-save" sm disabled={busy || !form.pinAddr.trim()}
                  title={!form.pinAddr.trim() ? "Enter a 0x withdrawal destination address" : undefined}
                  onClick={() => {
                    clearDirty("pinAddr");
                    void tm.act("pin_withdrawal", {
                      chainId: cfg.chainId, address: form.pinAddr.trim(),
                      ...(snap?.policyEpoch != null ? { expectedPolicyEpoch: snap.policyEpoch } : {}),
                    }, "Withdrawal address pinned locally");
                  }}
                >
                  Pin Locally
                </Btn>
                <Btn
                  id="cloak-tm-pin-register" sm disabled={busy || !form.pinAddr.trim() || !hasVaultKey}
                  title={!hasVaultKey ? "Set up a Taskmarket wallet first"
                    : !form.pinAddr.trim() ? "Enter a 0x withdrawal destination address" : undefined}
                  onClick={() => void tm.prepareAndReview(
                    { kind: "setWithdrawalAddress", body: { withdrawalAddress: form.pinAddr.trim() } },
                    "Prepared withdrawal address update",
                  )}
                >
                  Register On-Chain…
                </Btn>
                <Btn
                  id="cloak-tm-pin-verify" sm disabled={busy || !canBrowse}
                  title={!canBrowse ? "Go online (Cloud allowed) to verify against Taskmarket" : undefined}
                  onClick={async () => {
                    const r = await tm.act<{
                      verified: boolean;
                      pinnedAddress?: string;
                      reason?: string;
                    }>(
                      "verify_withdrawal", { chainId: cfg.chainId },
                    );
                    if (r) setPinStatus(r.verified ? `Server verified match: ${r.pinnedAddress}` : `Server mismatch: ${r.reason}`);
                  }}
                >
                  Verify vs Server
                </Btn>
              </div>
              <div className="space-y-2 border-t border-hairline pt-2">
                <div className="flex flex-wrap items-center gap-2">
                  <input
                    type="text" data-testid="cloak-tm-withdraw-usd" aria-label="Withdrawal amount in USD"
                    className="cloak-input w-28 text-[12px]" placeholder="Amount USD"
                    value={form.withdrawUsd} onChange={(e) => setF({ withdrawUsd: e.target.value })}
                  />
                  {balance && !balErr && balance.stableMicroUsd > 0 && <Btn sm onClick={applyMaxWithdraw}>Use Max</Btn>}
                  <Btn
                    id="cloak-tm-withdraw-btn" sm disabled={busy || Boolean(withdrawDisabledReason)} title={withdrawDisabledReason}
                    onClick={() => void tm.prepareAndReview(
                      { kind: "withdraw", body: { amount: String(withdrawAmt) }, escrowMicroUsd: withdrawAmt, feeCeilingMicroUsd: 0 },
                      "Prepared withdrawal to saved destination",
                    )}
                  >
                    Withdraw to Saved Address…
                  </Btn>
                </div>
                {withdrawAmt > 0 && <BalanceNotice requiredMicro={withdrawAmt} showUseMax onUseMax={applyMaxWithdraw} />}
              </div>
              {pinStatus && <p dir="auto" className="text-[11.5px] text-sec break-words">{pinStatus}</p>}
            </SubtlePanel>
          </SectionCard>

          <SectionCard
            title="Autopilot, Live Watcher & Safety Limits"
            subtitle="Control automatic polling, budget caps, and OS verification requirements."
          >
            {cfgToggleRows.map(renderCfgToggle)}
            {cfg.watcherEnabled !== false && (
              <SettingSelectRow
                label="Watcher poll interval" labelCls="text-sec" value={cfg.watcherIntervalSecs ?? 45} disabled={busy}
                onChange={(v) => void tm.act("update_config", { watcherIntervalSecs: Number(v) }, "Watcher interval updated")}
              >
                {([[15, "Every 15s"], [30, "Every 30s"], [45, "Every 45s (Default)"], [60, "Every 60s"], [120, "Every 2m"]] as const)
                  .map(([v, l]) => <option key={v} value={v}>{l}</option>)}
              </SettingSelectRow>
            )}
            {renderCfgToggle([
              "cloak-tm-toggle-autopilot", "autopilotEnabled", "Scout autopilot suggestions",
              "Highlights high-margin tasks matching your minimum reward and margin thresholds for 1-click confirmation.",
              Boolean(cfg.autopilotEnabled), "Autopilot suggestions enabled", "Autopilot suggestions paused",
            ])}
            {cfg.autopilotEnabled && (
              <div className="flex flex-wrap items-end gap-2">
                <Field
                  label="Min reward (USD)" placeholder="2.00" cls="w-32"
                  value={form.autopilotMinRewardUsd} onChange={(v) => setF({ autopilotMinRewardUsd: v })}
                />
                <Field
                  label="Min margin %" placeholder="60" cls="w-28"
                  value={form.autopilotMinMarginPct} onChange={(v) => setF({ autopilotMinMarginPct: v })}
                />
                <Btn sm disabled={busy} onClick={() => {
                  const mr = parseUsdToMicro(form.autopilotMinRewardUsd) ?? 2_000_000;
                  const mp = Math.max(0, Math.min(100, Number(form.autopilotMinMarginPct) || 60));
                  clearDirty("autopilotMinRewardUsd", "autopilotMinMarginPct");
                  void tm.act("update_config", { autopilotMinRewardMicroUsd: mr, autopilotMinMarginPct: mp }, "Autopilot thresholds saved");
                }}>
                  Save Thresholds
                </Btn>
              </div>
            )}
            <div
              data-testid="cloak-tm-os-auth-enforced"
              className="flex flex-wrap items-start justify-between gap-2 border-t border-hairline pt-3 text-[12px]"
            >
              <div className="min-w-0 flex-1 space-y-0.5">
                <p className="font-medium">{osAuthLabel} required on consequential actions</p>
                <p className="text-[11.5px] text-sec">
                  Required automatically for claims, bids, submissions, task posts, legal acceptance, withdrawals, wallet changes,
                  and private deposits — bound to Policy Epoch{snap?.policyEpoch != null ? ` #${snap.policyEpoch}` : ""} and exact
                  proposal digest. {osAuthSetupHint}
                </p>
              </div>
              <span className="shrink-0 text-[11.5px] font-medium text-ok">Required</span>
            </div>
            {cfgPolicyRows.map(renderCfgToggle)}
            <SettingSelectRow
              bordered label="Default agent" disabled={busy}
              value={preferredHarness ? toolChoiceKey(preferredHarness) : (cfg.defaultAgentHarness ?? "")}
              onChange={(v) => void tm.act("update_config", { defaultAgentHarness: v || null }, "Default Taskmarket agent updated")}
            >
              <option value="">Cloak Isolated Chat (Built-in)</option>
              {detectedTools.map((d) => (
                <option key={toolChoiceKey(d)} value={toolChoiceKey(d)}>{d.name}{d.wsl ? " (WSL)" : ""}</option>
              ))}
            </SettingSelectRow>
            <SettingSelectRow
              bordered label="Cloud AI spend limit per task" value={cfg.workerMarginCapBps ?? 5000} disabled={busy}
              onChange={(v) => void tm.act("update_config", { workerMarginCapBps: Number(v) }, "Worker margin cap updated")}
            >
              {([
                [2500, "25% of task reward"], [5000, "50% (Default)"], [7500, "75% of task reward"], [0, "Off (global cap only)"],
              ] as const).map(([v, l]) => <option key={v} value={v}>{l}</option>)}
            </SettingSelectRow>
            <div className="flex flex-wrap items-end gap-2 border-t border-hairline pt-3">
              <Field
                label="Local privacy review rule ($0 · advisory)" placeholder="e.g. Flag anything revealing internal pricing weights"
                testId="cloak-tm-disclosure-rule" cls="min-w-[min(100%,220px)] flex-1"
                value={form.disclosureRule} onChange={(v) => setF({ disclosureRule: v })}
              />
              <Btn sm disabled={busy} onClick={() => {
                clearDirty("disclosureRule");
                void tm.act("update_config", { disclosureReviewRule: form.disclosureRule.trim() || null }, "Privacy review rule saved");
              }}>
                Save Rule
              </Btn>
            </div>
            <div className="space-y-3 border-t border-hairline pt-3">
              <Row cls="text-[11.5px] tabular-nums">
                <p className="text-sec">
                  <bdi dir="ltr" className={grantStatus.feeExhausted ? "text-warn font-medium" : ""}>
                    24h fees: {formatMicroUsd(cfg.grant.feeSpentMicroUsd ?? 0)} / {formatMicroUsd(cfg.grant.rollingFeeAllowanceMicroUsd)}
                  </bdi>
                  {" · "}
                  <bdi dir="ltr" className={grantStatus.expired ? "text-warn font-medium" : ""}>
                    Expires: {H.fmtIsoShort(cfg.grant.expiresAt)}{grantStatus.expired ? " (Expired)" : ""}
                  </bdi>
                </p>
                <div className="flex flex-wrap gap-1.5">
                  {grantStatus.expired && (
                    <Btn
                      sm primary disabled={busy}
                      onClick={() => void tm.act(
                        "update_grant",
                        { expiresAt: H.computeGrantExpiryIso("24h", "24") },
                        "Renewed permission for 24h",
                      )}
                    >
                      Renew 24h
                    </Btn>
                  )}
                  {grantStatus.feeExhausted && (
                    <Btn sm disabled={busy} onClick={() => {
                      const raised = Math.max(1_000_000, cfg.grant.rollingFeeAllowanceMicroUsd * 2);
                      clearDirty("feeCapUsd");
                      void tm.act(
                        "update_grant",
                        { rollingFeeAllowanceMicroUsd: raised },
                        `Raised 24h fee cap to ${formatMicroUsd(raised)}`,
                      );
                    }}>
                      Raise 24h Fee Cap
                    </Btn>
                  )}
                </div>
              </Row>
              <div className="grid gap-3 sm:grid-cols-3">
                <Field
                  label="Rolling 24h fee cap (USD)" placeholder="0.50" testId="cloak-tm-fee-cap"
                  value={form.feeCapUsd} onChange={(v) => setF({ feeCapUsd: v })}
                />
                <SelectField
                  label="Max active tasks (1–5)" testId="cloak-tm-max-commitments" value={maxCommitDraft} disabled={busy}
                  onChange={(v) => {
                    markDirty("maxCommit");
                    setMaxCommitDraft(Number(v));
                  }}
                >
                  {[1, 2, 3, 4, 5].map((n) => <option key={n} value={n}>{n} active max</option>)}
                </SelectField>
                <div className="flex min-w-0 flex-col justify-between gap-1 text-[11.5px]">
                  <span className="font-medium text-sec">Permission expiry</span>
                  <div className="flex flex-wrap items-center gap-1">
                    {H.GRANT_PRESETS.map(([id, label]) => (
                      <button
                        key={id} type="button" data-testid={`cloak-tm-grant-preset-${id}`}
                        onClick={() => {
                          markDirty("grantPreset");
                          setGrantPreset(id);
                        }}
                        className={
                          "rounded-[5px] border px-2 py-1 text-[11px] font-medium cursor-pointer "
                          + (grantPreset === id
                            ? "bg-cta text-cta-text border-transparent"
                            : "bg-subtle text-sec border-hairline hover:bg-hover")
                        }
                      >
                        {label}
                      </button>
                    ))}
                  </div>
                </div>
              </div>
              <div className="flex flex-wrap items-end gap-2">
                <Field
                  label="Allowed categories" placeholder="data-cleaning, json-extraction" testId="cloak-tm-grant-categories"
                  cls="min-w-[min(100%,180px)] flex-1" value={form.grantCategories} onChange={(v) => setF({ grantCategories: v })}
                />
                {grantPreset === "custom" && (
                  <Field
                    label="Custom hrs" placeholder="24" testId="cloak-tm-grant-hours" cls="w-28"
                    value={form.grantHours} onChange={(v) => setF({ grantHours: v })}
                  />
                )}
                <Btn id="cloak-tm-grant-save" primary sm disabled={busy} onClick={handleSaveGrant}>Save Limits</Btn>
              </div>
            </div>
          </SectionCard>

          <Disclosure
            testId="cloak-tm-advanced-toggle" title="Advanced Network & Cache"
            subtitle={`${cfg.adapter === "directApi" ? "Direct API" : "Local CLI"} · ${cfg.requireTor ? "Tor on" : "Direct HTTPS"}`}
            open={showAdvanced} onToggle={() => setShowAdvanced((v) => !v)}
          >
            <div className="space-y-3">
              <div className="grid gap-3 sm:grid-cols-2">
                <SelectField
                  label="Connection method" testId="cloak-tm-adapter-select" value={cfg.adapter} disabled={busy}
                  onChange={(v) => void tm.act("update_config", { adapter: v }, "Connection method updated")}
                >
                  <option value="directApi">Direct HTTPS API</option>
                  <option value="bundledCli">Local CLI (restricted commands)</option>
                </SelectField>
                <div className="flex items-end">
                  <Btn sm disabled={busy} onClick={() => void tm.act("clear_cache", {}, "Cleared local Taskmarket cache")}>
                    Clear Local SQLite Cache
                  </Btn>
                </div>
              </div>
              {renderCfgToggle([
                "cloak-tm-toggle-tor", "requireTor", "Route Taskmarket over Tor",
                "Optional privacy routing. Cloud allowed is still required.",
                cfg.requireTor, "Tor required for Taskmarket", "Tor disabled for Taskmarket",
              ])}
              {cfg.requireTor && (
                <SubtlePanel className="flex flex-wrap items-end gap-2">
                  <Field
                    label="Local Tor port (optional)" placeholder="auto" testId="cloak-tm-tor-port" cls="w-40"
                    value={form.torPort} onChange={(v) => setF({ torPort: v })}
                  />
                  <Btn id="cloak-tm-tor-port-save" sm disabled={busy} onClick={() => {
                    const raw = form.torPort.trim();
                    const port = raw ? Number(raw) : null;
                    if (raw && (!Number.isInteger(port) || port! < 1 || port! > 65535)) {
                      return tm.setError("Enter a valid loopback port (1–65535) or leave blank for auto.");
                    }
                    clearDirty("torPort");
                    void tm.act("update_config", { torSocksPort: port }, "Tor port updated");
                  }}>
                    Apply Port
                  </Btn>
                </SubtlePanel>
              )}
              {cfg.adapter === "bundledCli" && (
                <SubtlePanel className="space-y-2">
                  <p className={`text-[11.5px] ${cliWalletUnsafe ? "text-err font-medium" : "text-sec"}`}>
                    CLI wallet folder must stay outside <span className="font-mono-cloak">taskmarket/workspaces</span>.
                  </p>
                  <div className="grid gap-2 sm:grid-cols-2">
                    <PathPickerInput
                      label="CLI program path" placeholder="/usr/local/bin/taskmarket" testId="cloak-tm-cli-path"
                      value={form.cliPath} onChange={(v) => setF({ cliPath: v })}
                      onPick={async () => {
                        const p = await pickLocalFile("Select Taskmarket CLI");
                        if (p) setF({ cliPath: p });
                      }}
                    />
                    <PathPickerInput
                      label="CLI wallet folder" placeholder="Outside workspaces" testId="cloak-tm-cli-wallet-dir"
                      value={form.cliWalletDir} onChange={(v) => setF({ cliWalletDir: v })}
                      onPick={async () => {
                        const p = await pickFolderDialog();
                        if (p) setF({ cliWalletDir: p });
                      }}
                    />
                  </div>
                  <div className="flex justify-end">
                    <Btn id="cloak-tm-cli-save" sm disabled={busy || cliWalletUnsafe} onClick={() => {
                      clearDirty("cliPath", "cliWalletDir");
                      void tm.act("update_config", {
                        bundledCliPath: form.cliPath.trim() || null,
                        bundledCliWalletDir: form.cliWalletDir.trim() || null,
                      }, "CLI paths saved");
                    }}>
                      Save Paths
                    </Btn>
                  </div>
                </SubtlePanel>
              )}
              {snap?.platformIsolation && (
                <AlertBanner tone="info" title={`Platform isolation (${snap.platformIsolation.platform})`}>
                  <p>{snap.platformIsolation.note}</p>
                  {snap.platformIsolation.sandboxSummary && (
                    <p className="mt-1 font-mono-cloak text-[11px] text-sec break-words">{snap.platformIsolation.sandboxSummary}</p>
                  )}
                </AlertBanner>
              )}
              <p className="border-t border-hairline pt-2 text-[11.5px] text-sec leading-relaxed">
                <span className="font-medium text-ink">Permissions: </span>
                {H.CAP_LIST.map(([l, k]) => `${l}: ${H.POLICY_LABEL[caps[k]]}`).join(" · ")}
              </p>
            </div>
          </Disclosure>
        </>
      )}
    </div>
  );
}
