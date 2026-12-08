import { useCallback, useEffect, useState } from "react";
import { AlertTriangle, Briefcase, CheckCircle2, ExternalLink, FileCheck2, RefreshCw, ShieldAlert, ShieldCheck } from "lucide-react";
import { cloakIpc, pickLocalFile } from "../lib/ipc";
import { errText } from "../lib/format";
import { platformLabel } from "../lib/platform";
import type { LocalWorkTab } from "../lib/navigation";
import { formatMicroUsd, parseUsdToMicro, type AppStateSnapshot, type Phase3RuntimeStatusDto, type TaskmarketActionPolicy, type TaskmarketOperationDto, type TaskmarketOutcomeTrack, type TaskmarketSnapshotDto } from "../types/cloak";
import { Modal, StatusPill } from "../components/Controls";
import { AlertBanner, SectionCard, SubtlePanel, ToggleRow } from "../components/primitives";

const CHAINS = [[84532, "Base Sepolia (84532 · Test default)"], [8453, "Base (8453)"], [4217, "Tempo (4217)"]] as const;
const OUTCOME_TONE: Record<TaskmarketOutcomeTrack, "green" | "amber" | "red" | "blue" | "neutral"> = { confirmed: "green", pending: "blue", uncertain: "amber", failed: "red", notStarted: "neutral", notApplicable: "neutral" };
const POLICY_TONE: Record<TaskmarketActionPolicy, "green" | "amber" | "red" | "blue" | "neutral"> = { allowed: "green", ask: "amber", ownerOnly: "blue", unsupported: "red" };
const RECONCILE_MSG = "The payment may have completed. Cloak is checking this action before trying again.";
type BrowseTaskRow = { id?: string; taskId?: string; title?: string; description?: string };

export function LocalWorkView({ state, phase3Status, requestedTab, onOpenGeneral, onStartTor, onAnnounce }: {
  state: AppStateSnapshot; phase3Status: Phase3RuntimeStatusDto | null; requestedTab?: { tab: LocalWorkTab; seq: number } | null;
  onOpenGeneral: () => void; onStartTor: () => void; onAnnounce: (msg: string) => void;
}) {
  const [tab, setTab] = useState<LocalWorkTab>(requestedTab?.tab ?? "taskmarket");
  useEffect(() => { if (requestedTab) setTab(requestedTab.tab); }, [requestedTab]);
  const [snap, setSnap] = useState<TaskmarketSnapshotDto | null>(null), [busy, setBusy] = useState(false), [error, setError] = useState<string | null>(null);
  const [walletInput, setWalletInput] = useState(""), [feeCapUsd, setFeeCapUsd] = useState("0.50"), [grantExpiry, setGrantExpiry] = useState("");
  const [pinAddr, setPinAddr] = useState(""), [pinStatus, setPinStatus] = useState<string | null>(null);
  const [browseQuery, setBrowseQuery] = useState(""), [tasks, setTasks] = useState<BrowseTaskRow[]>([]);
  const [taskDesc, setTaskDesc] = useState(""), [escrowUsd, setEscrowUsd] = useState("0.25"), [feeCeilUsd, setFeeCeilUsd] = useState("0.05");
  const [artTaskId, setArtTaskId] = useState("task-1"), [artPath, setArtPath] = useState(""), [artMime, setArtMime] = useState("text/csv");
  const [artChecks, setArtChecks] = useState<Record<string, boolean>>({ nonEmptyText: true, csvNormalized: true, jsonValid: false, fileSizeBounds: true });
  const [acceptTaskId, setAcceptTaskId] = useState(""), [acceptWorker, setAcceptWorker] = useState("");
  const [reviewOp, setReviewOp] = useState<TaskmarketOperationDto | null>(null), [signerKey, setSignerKey] = useState("");

  const syncSnap = useCallback((s: TaskmarketSnapshotDto) => {
    setSnap(s); setWalletInput(s.config.wallet.walletAddress ?? "");
    setFeeCapUsd((s.config.grant.rollingFeeAllowanceMicroUsd / 1_000_000).toFixed(2)); setGrantExpiry(s.config.grant.expiresAt ?? "");
    const pin = s.config.withdrawalPins[String(s.config.chainId)];
    if (pin) setPinAddr(pin.pinnedAddress);
  }, []);
  const refresh = useCallback(async () => {
    try { syncSnap(await cloakIpc.taskmarketAction<TaskmarketSnapshotDto>("snapshot")); setError(null); } catch (e) { setError(errText(e)); }
  }, [syncSnap]);
  useEffect(() => { if (tab === "taskmarket") void refresh(); }, [tab, state.securityProfile, phase3Status?.torState, refresh]);

  const act = async <T,>(action: string, params: Record<string, unknown> = {}, notice?: string): Promise<T | null> => {
    setBusy(true); setError(null);
    try {
      const res = await cloakIpc.taskmarketAction<T>(action, params);
      if (action === "update_config" || action === "update_grant" || action === "snapshot") syncSnap(res as TaskmarketSnapshotDto);
      else await refresh();
      if (notice) onAnnounce(notice);
      return res;
    } catch (e) { setError(errText(e)); return null; } finally { setBusy(false); }
  };

  const prepareAndReview = async (params: Record<string, unknown>, notice?: string) => {
    const op = await act<TaskmarketOperationDto>("prepare_op", params, notice);
    if (op) setReviewOp(op);
  };
  const handleStage = async () => {
    if (!artPath.trim()) return setError("Pick or enter a local file path first.");
    const checks: unknown[] = [
      ...(artChecks.nonEmptyText ? [{ kind: "nonEmptyText" }] : []),
      ...(artChecks.csvNormalized ? [{ kind: "csvNormalized", expected_headers: [], min_rows: 1, max_rows: null }] : []),
      ...(artChecks.jsonValid ? [{ kind: "jsonValid" }] : []),
      ...(artChecks.fileSizeBounds ? [{ kind: "fileSizeBounds", min_bytes: 1, max_bytes: 10_485_760 }] : []),
    ];
    await act("stage_and_check_artifact", { taskId: artTaskId.trim() || "task-1", sourcePath: artPath.trim(), fileName: artPath.split(/[\\/]/).pop() || "artifact.txt", mimeType: artMime, role: "deliverable", checks }, "Artifact staged and checked locally");
  };
  const handleApproveExec = async (exec: boolean) => {
    if (!reviewOp) return;
    const approved = reviewOp.approvedByHuman ? reviewOp : await act<TaskmarketOperationDto>("approve_op", { opId: reviewOp.opId, artifactId: reviewOp.artifactId }, "Operation approved");
    if (!approved) return;
    setReviewOp(approved);
    if (exec) {
      const done = await act<TaskmarketOperationDto>("execute_op", { opId: approved.opId, privateKeyHex: signerKey.trim() || undefined }, "Operation dispatched");
      setSignerKey("");
      if (done) setReviewOp(done);
    }
  };

  const cfg = snap?.config, gate = snap?.networkGate, caps = snap?.capabilities;
  const activePin = cfg ? cfg.withdrawalPins[String(cfg.chainId)] : undefined;
  const torRunning = phase3Status?.torState === "running" || Boolean(gate?.torSocksPort);
  const tabBtn = (id: LocalWorkTab, label: string) => (
    <button type="button" role="tab" aria-selected={tab === id} onClick={() => setTab(id)}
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
            <p>Darkbloom Idle Earn uses Apple Silicon unified memory and MLX compute, so it runs exclusively inside Regents Cloak for macOS. Your unified <strong>Local Work</strong> workspace stays consistent across Windows, Linux, and macOS — switch to the <strong>Taskmarket</strong> tab for supervised local tasks on this computer.</p>
          </AlertBanner>
          <div className="flex flex-wrap items-center gap-3 text-[12.5px]">
            <a href="https://darkbloom.dev" target="_blank" rel="noreferrer" className="cloak-btn-secondary inline-flex items-center gap-1.5">Learn about Darkbloom <ExternalLink aria-hidden="true" className="h-3.5 w-3.5" /></a>
            <button type="button" className="cloak-btn-primary" onClick={() => setTab("taskmarket")}>Open Taskmarket</button>
          </div>
        </SectionCard>
      )}

      {tab === "taskmarket" && (
        <div className="space-y-4">
          {error && <AlertBanner tone="err" title="Taskmarket notice">{error}</AlertBanner>}

          <SectionCard title="Security Profile, Tor Gate & Adapter" subtitle="Cloud allowed is required even over Tor because Taskmarket uses persistent wallet-linked external activity."
            badge={<div className="flex flex-wrap gap-1.5">
              <StatusPill tone={gate?.allowed ? "green" : "amber"}>{gate?.allowed ? "Gate open" : "Gate closed"}</StatusPill>
              <StatusPill tone={torRunning ? "green" : "amber"}>{torRunning ? `Tor :${gate?.torSocksPort ?? "on"}` : "Tor off"}</StatusPill>
              <StatusPill tone="blue">Compute: {cfg?.computePolicy === "privateCloudAllowed" ? "Private cloud" : "Local only"}</StatusPill>
            </div>}
            actions={<div className="flex gap-2">
              {state.securityProfile !== "privateCloud" && <button type="button" className="cloak-btn-primary" onClick={onOpenGeneral}>Switch to Cloud allowed</button>}
              {!torRunning && cfg?.requireTor && <button type="button" className="cloak-btn-secondary" onClick={onStartTor}>Start Tor</button>}
              <button type="button" className="cloak-btn-secondary" disabled={busy} onClick={() => void refresh()}><RefreshCw aria-hidden="true" className="h-3.5 w-3.5" /></button>
            </div>}>
            {gate && !gate.allowed && <AlertBanner tone="warn" title="External Taskmarket traffic blocked">{gate.reason}</AlertBanner>}
            {snap?.platformIsolation && <AlertBanner tone="info" title={`Platform isolation (${snap.platformIsolation.platform})`}><p>{snap.platformIsolation.note}</p></AlertBanner>}
            {cfg && (
              <div className="grid gap-3 sm:grid-cols-2">
                <label className="space-y-1 text-[12px]"><span className="font-medium text-sec">Adapter</span>
                  <select className="cloak-input w-full" value={cfg.adapter} disabled={busy} onChange={(e) => void act("update_config", { adapter: e.target.value }, "Adapter updated")}>
                    <option value="directApi">Direct API (TM-01 HTTP over isolated Tor)</option>
                    <option value="bundledCli">Bundled CLI (allowlisted subcommands only)</option>
                  </select>
                </label>
                <label className="space-y-1 text-[12px]"><span className="font-medium text-sec">Network profile</span>
                  <select className="cloak-input w-full" value={cfg.chainId} disabled={busy} onChange={(e) => void act("update_config", { chainId: Number(e.target.value) }, "Chain updated")}>
                    {CHAINS.map(([id, label]) => <option key={id} value={id}>{label}</option>)}
                  </select>
                </label>
                <div className="space-y-1 text-[12px] sm:col-span-2">
                  <div className="flex items-center justify-between gap-2"><span className="font-medium text-sec">Dedicated single-computer wallet address</span><StatusPill tone="neutral">Single-computer · Dedicated</StatusPill></div>
                  <div className="flex gap-2">
                    <input className="cloak-input flex-1 font-mono-cloak text-[12px]" placeholder="0x..." value={walletInput} onChange={(e) => setWalletInput(e.target.value)} />
                    <button type="button" className="cloak-btn-secondary" disabled={busy} onClick={() => void act("update_config", { walletAddress: walletInput.trim() || null }, "Wallet address saved")}>Save</button>
                  </div>
                </div>
              </div>
            )}
          </SectionCard>

          {cfg && caps && (
            <SectionCard title="Supervised Grants & Guardrails" subtitle="Fee allowance is capped separately from per-task escrow release approvals.">
              <ToggleRow title="Enable Taskmarket integration" description="Allows supervised browsing, task drafting, and approval-gated paid writes." checked={cfg.enabled} disabled={busy} onChange={(enabled) => void act("update_config", { enabled }, enabled ? "Taskmarket enabled" : "Taskmarket disabled")} />
              <ToggleRow bordered title="Pause Earning" description="Stops new claims without cancelling active commitments or discarding unresolved payments." checked={cfg.paused} disabled={busy} onChange={(paused) => void act("update_config", { paused }, paused ? "Earning paused" : "Earning resumed")} />
              <div className="grid gap-3 border-t border-hairline pt-3 sm:grid-cols-3">
                <label className="space-y-1 text-[12px]"><span className="text-sec">Rolling fee allowance (USD)</span><input className="cloak-input w-full" value={feeCapUsd} onChange={(e) => setFeeCapUsd(e.target.value)} /></label>
                <label className="space-y-1 text-[12px]"><span className="text-sec">Allowance expiry (ISO, optional)</span><input className="cloak-input w-full" placeholder="2027-01-01T00:00:00Z" value={grantExpiry} onChange={(e) => setGrantExpiry(e.target.value)} /></label>
                <div className="flex items-end gap-2">
                  <div className="flex-1 text-[12px]"><span className="text-sec block">Active commitment cap</span><p className="mt-1 font-semibold">{cfg.grant.maxActiveCommitments} active max</p></div>
                  <button type="button" className="cloak-btn-secondary" disabled={busy} onClick={() => void act("update_grant", { rollingFeeAllowanceMicroUsd: parseUsdToMicro(feeCapUsd) ?? cfg.grant.rollingFeeAllowanceMicroUsd, expiresAt: grantExpiry.trim() || null, maxActiveCommitments: 1 }, "Grant updated")}>Save</button>
                </div>
              </div>
              <SubtlePanel className="space-y-2">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <span className="text-[12.5px] font-medium">Withdrawal destination pin (chain {cfg.chainId})</span>
                  {activePin ? <StatusPill tone="green">Pinned: {activePin.pinnedAddress.slice(0, 10)}…</StatusPill> : <StatusPill tone="amber">Unpinned</StatusPill>}
                </div>
                <div className="flex flex-wrap gap-2">
                  <input className="cloak-input flex-1 font-mono-cloak text-[12px]" placeholder="0x... withdrawal destination" value={pinAddr} onChange={(e) => setPinAddr(e.target.value)} />
                  <button type="button" className="cloak-btn-secondary" disabled={busy || !pinAddr.trim()} onClick={() => void act("pin_withdrawal", { chainId: cfg.chainId, address: pinAddr.trim() }, "Withdrawal address pinned")}>Pin</button>
                  <button type="button" className="cloak-btn-secondary" disabled={busy} onClick={async () => { const r = await act<{ verified: boolean; pinnedAddress?: string; reason?: string }>("verify_withdrawal", { chainId: cfg.chainId, serverReported: pinAddr.trim() || undefined }); if (r) setPinStatus(r.verified ? `Verified match: ${r.pinnedAddress}` : `Mismatch: ${r.reason}`); }}>Verify</button>
                </div>
                {pinStatus && <p className="text-[11.5px] text-sec">{pinStatus}</p>}
              </SubtlePanel>
              <div className="flex flex-wrap gap-1.5 border-t border-hairline pt-3">
                {([["Browse", caps.browse], ["Prepare", caps.prepare], ["Claim", caps.claim], ["Submit", caps.submit], ["Fund", caps.fund], ["Accept", caps.accept], ["Reject", caps.reject], ["Release", caps.release], ["Withdraw", caps.withdraw], ["Stake", caps.stake], ["Paid bids", caps.paidBid]] as Array<[string, TaskmarketActionPolicy]>).map(([k, v]) => <StatusPill key={k} tone={POLICY_TONE[v]}>{k}: {v}</StatusPill>)}
                <StatusPill tone="red">XMTP: Excluded (HTTP only)</StatusPill>
              </div>
            </SectionCard>
          )}

          <SectionCard title="Browse, Create & Local Artifact Pipeline" subtitle="Pure CSV/JSON/text file checks run locally before any approval or upload.">
            <div className="grid gap-3 sm:grid-cols-2">
              <SubtlePanel className="space-y-2">
                <p className="text-[12.5px] font-semibold">Browse tasks</p>
                <div className="flex gap-2">
                  <input className="cloak-input flex-1" placeholder="Search tasks…" value={browseQuery} onChange={(e) => setBrowseQuery(e.target.value)} />
                  <button type="button" className="cloak-btn-secondary" disabled={busy} onClick={async () => { const r = await act<{ tasks?: BrowseTaskRow[] }>("browse_tasks", { filter: { chainId: cfg?.chainId, q: browseQuery.trim() || undefined } }); if (r) setTasks(Array.isArray(r.tasks) ? r.tasks : []); }}>Browse</button>
                </div>
                {tasks.length === 0 ? <p className="text-[11.5px] text-sec">No fetched tasks yet.</p> : (
                  <div className="space-y-1.5 max-h-36 overflow-y-auto">{tasks.map((t, i) => {
                    const tid = t.taskId ?? t.id ?? `task-${i + 1}`;
                    return <div key={tid} className="flex items-center justify-between gap-2 rounded border border-hairline bg-card px-2.5 py-1.5 text-[12px]"><span className="truncate">{t.title ?? t.description ?? tid}</span><button type="button" className="cloak-btn-secondary py-0.5 text-[11px]" onClick={() => void prepareAndReview({ kind: "claimTask", taskId: tid, workerAddress: cfg?.wallet.walletAddress, body: { workerAddress: cfg?.wallet.walletAddress } })}>Claim</button></div>;
                  })}</div>
                )}
              </SubtlePanel>
              <SubtlePanel className="space-y-2">
                <p className="text-[12.5px] font-semibold">Create task / Accept submission</p>
                <input className="cloak-input w-full" placeholder="Task description" value={taskDesc} onChange={(e) => setTaskDesc(e.target.value)} />
                <div className="flex gap-2">
                  <input className="cloak-input w-24" placeholder="Escrow $" value={escrowUsd} onChange={(e) => setEscrowUsd(e.target.value)} />
                  <input className="cloak-input w-24" placeholder="Fee $" value={feeCeilUsd} onChange={(e) => setFeeCeilUsd(e.target.value)} />
                  <button type="button" className="cloak-btn-primary flex-1" disabled={busy} onClick={() => void prepareAndReview({ kind: "createTask", body: { description: taskDesc.trim() || "Structured local task" }, escrowMicroUsd: parseUsdToMicro(escrowUsd) ?? 0, feeCeilingMicroUsd: parseUsdToMicro(feeCeilUsd) ?? 0 }, "Prepared task")}>Prepare Task</button>
                </div>
                <div className="flex gap-2 border-t border-hairline pt-2">
                  <input className="cloak-input w-24" placeholder="Task ID" value={acceptTaskId} onChange={(e) => setAcceptTaskId(e.target.value)} />
                  <input className="cloak-input flex-1 font-mono-cloak text-[11.5px]" placeholder="Worker 0x…" value={acceptWorker} onChange={(e) => setAcceptWorker(e.target.value)} />
                  <button type="button" className="cloak-btn-secondary" disabled={busy || !acceptTaskId.trim()} onClick={() => void prepareAndReview({ kind: "acceptSubmission", taskId: acceptTaskId.trim(), workerAddress: acceptWorker.trim() || undefined, body: {}, escrowMicroUsd: parseUsdToMicro(escrowUsd) ?? 0, feeCeilingMicroUsd: parseUsdToMicro(feeCeilUsd) ?? 0 })}>Accept…</button>
                </div>
              </SubtlePanel>
            </div>
            <SubtlePanel className="space-y-2">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <p className="flex items-center gap-1.5 text-[12.5px] font-semibold"><FileCheck2 aria-hidden="true" className="h-4 w-4" />Stage local artifact & structured checks</p>
                <button type="button" className="cloak-btn-secondary py-0.5 text-[11.5px]" onClick={async () => { const p = await pickLocalFile("Select deliverable artifact"); if (p) setArtPath(p); }}>Pick File…</button>
              </div>
              <div className="grid gap-2 sm:grid-cols-3">
                <input className="cloak-input" placeholder="Task ID" value={artTaskId} onChange={(e) => setArtTaskId(e.target.value)} />
                <input className="cloak-input" placeholder="Local file path" value={artPath} onChange={(e) => setArtPath(e.target.value)} />
                <input className="cloak-input" placeholder="MIME type" value={artMime} onChange={(e) => setArtMime(e.target.value)} />
              </div>
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="flex flex-wrap gap-3 text-[12px]">
                  {Object.entries(artChecks).map(([k, v]) => <label key={k} className="inline-flex items-center gap-1 cursor-pointer"><input type="checkbox" checked={v} onChange={(e) => setArtChecks((p) => ({ ...p, [k]: e.target.checked }))} />{k}</label>)}
                </div>
                <button type="button" className="cloak-btn-secondary" disabled={busy} onClick={() => void handleStage()}>Stage & Check</button>
              </div>
              {snap && snap.artifacts.length > 0 && (
                <div className="space-y-1.5 pt-1">{snap.artifacts.slice(0, 4).map((a) => (
                  <div key={a.artifactId} className="flex flex-wrap items-center justify-between gap-2 rounded border border-hairline bg-card px-2.5 py-1.5 text-[12px]">
                    <div className="min-w-0">
                      <span className="font-medium">{a.fileName}</span> <span className="font-mono-cloak text-[11px] text-sec">sha256:{a.frozenSha256.slice(0, 12)}…</span>
                      <div className="mt-0.5 flex flex-wrap gap-1">
                        <StatusPill tone={a.checkReport.passed ? "green" : a.checkReport.hasUnsupported ? "amber" : "red"}>{a.checkReport.passed ? "Checks passed" : a.checkReport.hasUnsupported ? "Unsupported check" : "Checks failed"}</StatusPill>
                        <StatusPill tone="blue">{a.verificationLevel}</StatusPill>
                      </div>
                    </div>
                    <button type="button" className="cloak-btn-secondary py-0.5 text-[11px]" disabled={!a.checkReport.passed} onClick={() => void prepareAndReview({ kind: "submitWork", taskId: a.taskId, workerAddress: cfg?.wallet.walletAddress, artifactId: a.artifactId, body: {}, feeCeilingMicroUsd: parseUsdToMicro(feeCeilUsd) ?? 0 })}>Prepare Submit</button>
                  </div>
                ))}</div>
              )}
            </SubtlePanel>
          </SectionCard>

          <SectionCard title="Durable Operation Journal & Crash Recovery" subtitle="Every paid write persists its idempotency key and 4 independent outcome tracks before dispatch.">
            {!snap || snap.operations.length === 0 ? <p className="text-[12px] text-sec">No Taskmarket operations recorded yet.</p> : (
              <div className="space-y-2">{snap.operations.map((op) => (
                <SubtlePanel key={op.opId} className="space-y-2">
                  <div className="flex flex-wrap items-start justify-between gap-2">
                    <div className="min-w-0">
                      <p className="text-[13px] font-semibold">{op.approvalSummary}</p>
                      <p className="text-[11.5px] text-sec">{op.exactEffect} · idempotency: <span className="font-mono-cloak">{op.idempotencyKey.slice(0, 12)}…</span></p>
                    </div>
                    <div className="flex flex-wrap gap-1.5">
                      <StatusPill tone={op.phase === "completed" ? "green" : op.phase === "reconciling" ? "amber" : op.phase === "failed" ? "red" : "blue"}>{op.phase}</StatusPill>
                      {(op.phase === "prepared" || op.phase === "approved") && <button type="button" className="cloak-btn-primary py-0.5 text-[11.5px]" onClick={() => setReviewOp(op)}>Review / Approve</button>}
                      {op.phase === "reconciling" && <button type="button" className="cloak-btn-secondary py-0.5 text-[11.5px]" disabled={busy} onClick={() => void act("retry_op", { opId: op.opId }, "Reconciled operation with same idempotency key")}>Resume / Reconcile</button>}
                    </div>
                  </div>
                  {op.phase === "reconciling" && <AlertBanner tone="warn" icon={<AlertTriangle aria-hidden="true" className="h-4 w-4" />}>{op.userMessage || RECONCILE_MSG}</AlertBanner>}
                  <div className="flex flex-wrap gap-1.5">
                    <StatusPill tone={OUTCOME_TONE[op.paymentOutcome]}>Payment: {op.paymentOutcome}</StatusPill>
                    <StatusPill tone={OUTCOME_TONE[op.taskActionOutcome]}>Action: {op.taskActionOutcome}</StatusPill>
                    <StatusPill tone={OUTCOME_TONE[op.indexingOutcome]}>Indexing: {op.indexingOutcome}</StatusPill>
                    <StatusPill tone={OUTCOME_TONE[op.refundOutcome]}>Refund: {op.refundOutcome}</StatusPill>
                  </div>
                  {op.lastError && <p className="text-[11.5px] text-err">{op.lastError}</p>}
                </SubtlePanel>
              ))}</div>
            )}
          </SectionCard>

          <SectionCard title="HTTP Event Feed (Zero XMTP)" subtitle="Cursor-anchored polling over isolated Tor — no XMTP transport."
            badge={<StatusPill tone="neutral">{snap?.events.length ?? 0} events · {snap?.queuedNotificationIds.length ?? 0} queued</StatusPill>}
            actions={<button type="button" className="cloak-btn-secondary" disabled={busy} onClick={() => void act("poll_events", { trackedTaskIds: [] }, "Polled HTTP events")}>Poll Events</button>}>
            {!snap || snap.events.length === 0 ? <p className="text-[12px] text-sec">No events polled yet.</p> : (
              <div className="space-y-1.5 max-h-44 overflow-y-auto">{snap.events.slice(-15).reverse().map((ev) => (
                <div key={ev.id} className="flex items-center justify-between gap-2 rounded border border-hairline bg-subtle px-2.5 py-1.5 text-[12px]">
                  <span className="font-medium">{ev.kind}{ev.taskId ? ` · ${ev.taskId}` : ""}</span>
                  <span className="font-mono-cloak text-[11px] text-sec">{ev.id}</span>
                </div>
              ))}</div>
            )}
          </SectionCard>
        </div>
      )}

      <Modal open={Boolean(reviewOp)} title="Concrete Action Approval" subtitle={reviewOp?.approvalSummary} onClose={() => !busy && setReviewOp(null)}>
        {reviewOp && (
          <div className="space-y-3 text-[12.5px]">
            <AlertBanner tone="info" icon={reviewOp.approvedByHuman ? <CheckCircle2 className="h-4 w-4" /> : <ShieldAlert className="h-4 w-4" />} title={reviewOp.exactEffect}>
              <p>Confirm the exact worker, escrow, fee ceiling, and frozen deliverable digest before dispatching.</p>
            </AlertBanner>
            <SubtlePanel className="space-y-1">
              <p><strong>Worker:</strong> <span className="font-mono-cloak">{reviewOp.workerAddress ?? "—"}</span></p>
              <p><strong>Escrow:</strong> {formatMicroUsd(reviewOp.escrowMicroUsd)} · <strong>Fee ceiling:</strong> {formatMicroUsd(reviewOp.feeCeilingMicroUsd)} · <strong>Max total:</strong> {formatMicroUsd(reviewOp.approvedMaxMicroUsd)}</p>
              <p><strong>Frozen SHA-256:</strong> <span className="font-mono-cloak">{reviewOp.approvedArtifactSha256 ?? (reviewOp.artifactId ? "Frozen on approval" : "N/A")}</span></p>
              <p><strong>Idempotency key:</strong> <span className="font-mono-cloak">{reviewOp.idempotencyKey}</span></p>
            </SubtlePanel>
            <label className="block space-y-1 text-[12px]"><span className="text-sec">Dedicated signer private key (optional if matching vault wallet)</span>
              <input type="password" className="cloak-input w-full font-mono-cloak" placeholder="0x… (never stored in journal)" value={signerKey} onChange={(e) => setSignerKey(e.target.value)} />
            </label>
            <div className="flex justify-end gap-2">
              <button type="button" className="cloak-btn-secondary" disabled={busy} onClick={() => setReviewOp(null)}>Close</button>
              {!reviewOp.approvedByHuman && <button type="button" className="cloak-btn-secondary" disabled={busy} onClick={() => void handleApproveExec(false)}><ShieldCheck aria-hidden="true" className="mr-1 inline h-3.5 w-3.5" />Approve Only</button>}
              <button type="button" className="cloak-btn-primary" disabled={busy} onClick={() => void handleApproveExec(true)}>{reviewOp.approvedByHuman ? "Execute Now" : "Approve & Execute"}</button>
            </div>
          </div>
        )}
      </Modal>
    </div>
  );
}
