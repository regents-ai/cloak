import { useCallback, useEffect, useRef, useState } from "react";
import { AlertTriangle, Briefcase, CheckCircle2, Copy, Download, ExternalLink, FileCheck2, MessageSquare, RefreshCw, ShieldAlert, ShieldCheck, Sparkles, Wallet } from "lucide-react";
import { cloakIpc, pickLocalFile } from "../lib/ipc";
import { errText } from "../lib/format";
import { platformLabel } from "../lib/platform";
import type { LocalWorkTab } from "../lib/navigation";
import {
  formatMicroUsd, parseUsdToMicro, type AppStateSnapshot, type Phase3RuntimeStatusDto, type TaskmarketActionPolicy,
  type TaskmarketIsolatedWorkspaceDto, type TaskmarketModelRecommendationDto, type TaskmarketOpKind,
  type TaskmarketOperationDto, type TaskmarketOutcomeTrack, type TaskmarketPlaybookEntryDto,
  type TaskmarketRichTaskDetailDto, type TaskmarketRichTaskSummaryDto, type TaskmarketSnapshotDto,
  type TaskmarketWalletBalanceDto,
} from "../types/cloak";
import { Modal, StatusPill } from "../components/Controls";
import { AlertBanner, SectionCard, SubtlePanel, ToggleRow } from "../components/primitives";

const CHAINS = [[84532, "Base Sepolia (84532 · Test default)"], [8453, "Base (8453)"], [4217, "Tempo (4217)"]] as const;
const CHAIN_NAME: Record<number, string> = { 84532: "Base Sepolia", 8453: "Base", 4217: "Tempo" };
const OUTCOME_TONE: Record<TaskmarketOutcomeTrack, "green" | "amber" | "red" | "blue" | "neutral"> = { confirmed: "green", pending: "blue", uncertain: "amber", failed: "red", notStarted: "neutral", notApplicable: "neutral" };
const POLICY_TONE: Record<TaskmarketActionPolicy, "green" | "amber" | "red" | "blue" | "neutral"> = { allowed: "green", ask: "amber", ownerOnly: "blue", unsupported: "red" };
const FINANCIAL_OPS = new Set<TaskmarketOpKind>(["createTask", "submitWork", "acceptSubmission", "setWithdrawalAddress", "withdraw"]);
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

export function LocalWorkView({ state, phase3Status, requestedTab, onOpenGeneral, onOpenFunds, onOpenInChat, onStartTor, onAnnounce }: {
  state: AppStateSnapshot; phase3Status: Phase3RuntimeStatusDto | null; requestedTab?: { tab: LocalWorkTab; seq: number } | null;
  onOpenGeneral: () => void; onOpenFunds: () => void; onOpenInChat: (promptSeed: string) => void; onStartTor: () => void; onAnnounce: (msg: string) => void;
}) {
  const [tab, setTab] = useState<LocalWorkTab>(requestedTab?.tab ?? "taskmarket");
  useEffect(() => { if (requestedTab) setTab(requestedTab.tab); }, [requestedTab]);
  const [snap, setSnap] = useState<TaskmarketSnapshotDto | null>(null), [busy, setBusy] = useState(false), [error, setError] = useState<string | null>(null);
  const [walletInput, setWalletInput] = useState(""), [feeCapUsd, setFeeCapUsd] = useState("0.50"), [grantExpiry, setGrantExpiry] = useState("");
  const [pinAddr, setPinAddr] = useState(""), [pinStatus, setPinStatus] = useState<string | null>(null);
  const [balance, setBalance] = useState<TaskmarketWalletBalanceDto | null>(null), [balLoading, setBalLoading] = useState(false);
  const [browseQuery, setBrowseQuery] = useState(""), [tasks, setTasks] = useState<TaskmarketRichTaskSummaryDto[]>([]), [taskRecs, setTaskRecs] = useState<Record<string, TaskmarketModelRecommendationDto>>({});
  const [briefTask, setBriefTask] = useState<TaskmarketRichTaskDetailDto | null>(null), [briefRec, setBriefRec] = useState<TaskmarketModelRecommendationDto | null>(null), [briefMatches, setBriefMatches] = useState<TaskmarketPlaybookEntryDto[]>([]);
  const [taskDesc, setTaskDesc] = useState(""), [escrowUsd, setEscrowUsd] = useState("0.25"), [feeCeilUsd, setFeeCeilUsd] = useState("0.05");
  const [artTaskId, setArtTaskId] = useState("task-1"), [artPath, setArtPath] = useState(""), [artMime, setArtMime] = useState("text/csv");
  const [artChecks, setArtChecks] = useState<Record<string, boolean>>({ nonEmptyText: true, csvNormalized: true, jsonValid: false, fileSizeBounds: true });
  const [acceptTaskId, setAcceptTaskId] = useState(""), [acceptWorker, setAcceptWorker] = useState("");
  const [reviewOp, setReviewOp] = useState<TaskmarketOperationDto | null>(null), [signerKey, setSignerKey] = useState("");
  const [ownerVerified, setOwnerVerified] = useState(false), [confirmText, setConfirmText] = useState(""), [holdPct, setHoldPct] = useState(0);
  const holdTimerRef = useRef<number | null>(null);
  const [pb, setPb] = useState(INIT_PB), [lastExport, setLastExport] = useState<{ outputPath: string; exportedCount: number } | null>(null);

  const syncSnap = useCallback((s: TaskmarketSnapshotDto) => {
    setSnap(s); setWalletInput(s.config.wallet.walletAddress ?? "");
    setFeeCapUsd((s.config.grant.rollingFeeAllowanceMicroUsd / 1_000_000).toFixed(2)); setGrantExpiry(s.config.grant.expiresAt ?? "");
    const pin = s.config.withdrawalPins[String(s.config.chainId)];
    if (pin) setPinAddr(pin.pinnedAddress);
  }, []);
  const refresh = useCallback(async () => {
    try { syncSnap(await cloakIpc.taskmarketAction<TaskmarketSnapshotDto>("snapshot")); setError(null); } catch (e) { setError(errText(e)); }
  }, [syncSnap]);
  const refreshBalance = useCallback(async (addr?: string | null, chainId?: number) => {
    if (!addr) return setBalance(null);
    setBalLoading(true);
    try { setBalance(await cloakIpc.taskmarketAction<TaskmarketWalletBalanceDto>("wallet_balance", { chainId, walletAddress: addr })); }
    catch (e) { setBalance({ chainId: chainId ?? 84532, walletAddress: addr, nativeSymbol: "ETH", nativeWei: "0", stableSymbol: "USDC", stableMicroUsd: 0, rpcError: errText(e) }); }
    finally { setBalLoading(false); }
  }, []);
  useEffect(() => { if (tab === "taskmarket") void refresh(); }, [tab, state.securityProfile, phase3Status?.torState, refresh]);
  useEffect(() => {
    if (tab === "taskmarket" && snap?.networkGate.allowed && snap.config.wallet.walletAddress) void refreshBalance(snap.config.wallet.walletAddress, snap.config.chainId);
  }, [tab, snap?.networkGate.allowed, snap?.config.wallet.walletAddress, snap?.config.chainId, refreshBalance]);
  useEffect(() => { setOwnerVerified(false); setConfirmText(""); setHoldPct(0); }, [reviewOp?.opId]);
  useEffect(() => () => { if (holdTimerRef.current !== null) window.clearInterval(holdTimerRef.current); }, []);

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
  const handleInspectBrief = async (summary: TaskmarketRichTaskSummaryDto) => {
    setBusy(true); setError(null);
    try {
      const detail = await cloakIpc.taskmarketAction<TaskmarketRichTaskDetailDto>("get_task", { taskId: summary.id })
        .catch(() => ({ ...summary, description: summary.descriptionPreview, feedback: null, checks: [], metricDescription: null, metricTarget: null, pendingActions: [], raw: summary }) as TaskmarketRichTaskDetailDto);
      setBriefTask(detail);
      const [rec, mp] = await Promise.all([
        cloakIpc.taskmarketAction<TaskmarketModelRecommendationDto>("recommend_model", { task: detail }).catch(() => null),
        cloakIpc.taskmarketAction<{ matches: TaskmarketPlaybookEntryDto[] }>("match_playbook", { category: detail.category ?? "docs-writing", tags: detail.tags, limit: 3 }).catch(() => ({ matches: [] })),
      ]);
      setBriefRec(rec); setBriefMatches(mp.matches ?? []);
    } catch (e) { setError(errText(e)); } finally { setBusy(false); }
  };
  const handleWorkInChat = async (task: TaskmarketRichTaskSummaryDto | TaskmarketRichTaskDetailDto) => {
    const ws = await act<TaskmarketIsolatedWorkspaceDto>("create_isolated_workspace", "description" in task ? { task } : { rawTask: { ...task, description: task.descriptionPreview } });
    if (!ws) return;
    setBriefTask(null); onAnnounce(`Isolated workspace ready: ${ws.workspacePath}`); onOpenInChat(ws.promptSeed);
  };
  const handleStage = async () => {
    if (!artPath.trim()) return setError("Pick or enter a local file path first.");
    const checks: unknown[] = [
      ...(artChecks.nonEmptyText ? [{ kind: "nonEmptyText" }] : []), ...(artChecks.csvNormalized ? [{ kind: "csvNormalized", expected_headers: [], min_rows: 1, max_rows: null }] : []),
      ...(artChecks.jsonValid ? [{ kind: "jsonValid" }] : []), ...(artChecks.fileSizeBounds ? [{ kind: "fileSizeBounds", min_bytes: 1, max_bytes: 10_485_760 }] : []),
    ];
    await act("stage_and_check_artifact", { taskId: artTaskId.trim() || "task-1", sourcePath: artPath.trim(), fileName: artPath.split(/[\\/]/).pop() || "artifact.txt", mimeType: artMime, role: "deliverable", checks }, "Artifact staged and checked locally");
  };
  const startHoldConfirm = () => {
    if (ownerVerified || holdTimerRef.current !== null) return;
    const t0 = Date.now();
    holdTimerRef.current = window.setInterval(() => {
      const pct = Math.min(100, Math.round(((Date.now() - t0) / 800) * 100));
      setHoldPct(pct);
      if (pct >= 100) { if (holdTimerRef.current !== null) window.clearInterval(holdTimerRef.current); holdTimerRef.current = null; setOwnerVerified(true); }
    }, 40);
  };
  const stopHoldConfirm = () => { if (holdTimerRef.current !== null) { window.clearInterval(holdTimerRef.current); holdTimerRef.current = null; } if (!ownerVerified) setHoldPct(0); };
  const handleApproveExec = async (exec: boolean) => {
    if (!reviewOp) return;
    const verified = ownerVerified || confirmText.trim().toUpperCase() === "CONFIRM";
    const approved = reviewOp.approvedByHuman ? reviewOp : await act<TaskmarketOperationDto>("approve_op", { opId: reviewOp.opId, artifactId: reviewOp.artifactId, biometricVerified: verified }, "Operation approved");
    if (!approved) return;
    setReviewOp(approved);
    if (exec) {
      const done = await act<TaskmarketOperationDto>("execute_op", { opId: approved.opId, privateKeyHex: signerKey.trim() || undefined }, "Operation dispatched");
      setSignerKey(""); if (done) setReviewOp(done);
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

  const cfg = snap?.config, gate = snap?.networkGate, caps = snap?.capabilities;
  const activePin = cfg ? cfg.withdrawalPins[String(cfg.chainId)] : undefined;
  const torRunning = phase3Status?.torState === "running" || Boolean(gate?.torSocksPort);
  const needsOwnerGate = Boolean(reviewOp && cfg?.requireBiometricOnFinancialOps && FINANCIAL_OPS.has(reviewOp.kind) && !reviewOp.approvedByHuman);
  const ownerGateSatisfied = !needsOwnerGate || ownerVerified || confirmText.trim().toUpperCase() === "CONFIRM";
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
          {error && <AlertBanner tone="err" title="Taskmarket notice">{error}</AlertBanner>}
          {snap?.lastSpendPersistenceError && <AlertBanner tone="err" title="Spend ledger persistence failed">{snap.lastSpendPersistenceError}</AlertBanner>}

          {cfg?.requireTor && (
            <AlertBanner tone="warn" title="Tor routing is enabled for Taskmarket" actions={
              <button type="button" data-testid="cloak-tm-disable-tor" className="cloak-btn-primary" disabled={busy}
                onClick={() => void act("update_config", { requireTor: false }, "Tor disabled for Taskmarket (faster direct HTTPS)")}>Disable Tor for Taskmarket (Faster)</button>
            }><p>Direct HTTPS is faster and avoids Tor latency. <strong>Cloud allowed</strong> remains required either way.</p></AlertBanner>
          )}

          {cfg && (
            <SubtlePanel className="flex flex-wrap items-center justify-between gap-3">
              <div data-testid="cloak-tm-balance-strip" className="flex flex-wrap items-center gap-3 text-[12.5px]">
                <span className="inline-flex items-center gap-1.5 font-semibold"><Wallet aria-hidden="true" className="h-4 w-4 text-sec" />{CHAIN_NAME[cfg.chainId] ?? `Chain ${cfg.chainId}`}</span>
                <span className="font-mono-cloak font-semibold">{balance ? `${fmtEth(balance.nativeWei)} ${balance.nativeSymbol}` : "— ETH"}</span>
                <span className="font-mono-cloak font-semibold">{balance ? `${formatMicroUsd(balance.stableMicroUsd)} ${balance.stableSymbol}` : "— USDC"}</span>
                {!cfg.wallet.walletAddress && <StatusPill tone="amber">Configure wallet below</StatusPill>}
                {balance?.rpcError && <StatusPill tone="amber">{balance.rpcError.slice(0, 48)}</StatusPill>}
              </div>
              <div className="flex items-center gap-2">
                <button type="button" data-testid="cloak-tm-refresh-balance" className="cloak-btn-secondary py-1 text-[12px]" disabled={balLoading || !cfg.wallet.walletAddress} onClick={() => void refreshBalance(cfg.wallet.walletAddress, cfg.chainId)}><RefreshCw aria-hidden="true" className={`h-3.5 w-3.5 ${balLoading ? "animate-spin" : ""}`} /></button>
                <button type="button" data-testid="cloak-tm-fund-wallet" className="cloak-btn-primary py-1 text-[12px]" onClick={onOpenFunds}>Fund Wallet</button>
              </div>
            </SubtlePanel>
          )}

          <SectionCard title="Security Profile, Tor Gate & Adapter" subtitle="Cloud allowed is required even over Tor because Taskmarket uses persistent wallet-linked external activity."
            badge={<div className="flex flex-wrap gap-1.5">
              <StatusPill tone={gate?.allowed ? "green" : "amber"}>{gate?.allowed ? "Gate open" : "Gate closed"}</StatusPill>
              <StatusPill tone={!cfg?.requireTor ? "neutral" : torRunning ? "green" : "amber"}>{!cfg?.requireTor ? "Direct HTTPS" : torRunning ? `Tor :${gate?.torSocksPort ?? "on"}` : "Tor off"}</StatusPill>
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
                  <select data-testid="cloak-tm-adapter" className="cloak-input w-full" value={cfg.adapter} disabled={busy} onChange={(e) => void act("update_config", { adapter: e.target.value }, "Adapter updated")}>
                    <option value="directApi">Direct API (TM-01 HTTP)</option><option value="bundledCli">Bundled CLI (allowlisted subcommands only)</option>
                  </select>
                </label>
                <label className="space-y-1 text-[12px]"><span className="font-medium text-sec">Network profile</span>
                  <select data-testid="cloak-tm-chain" className="cloak-input w-full" value={cfg.chainId} disabled={busy} onChange={(e) => void act("update_config", { chainId: Number(e.target.value) }, "Chain updated")}>
                    {CHAINS.map(([id, label]) => <option key={id} value={id}>{label}</option>)}
                  </select>
                </label>
                <div className="space-y-1 text-[12px] sm:col-span-2">
                  <div className="flex items-center justify-between gap-2"><span className="font-medium text-sec">Dedicated single-computer wallet address</span><StatusPill tone="neutral">Single-computer · Dedicated</StatusPill></div>
                  <div className="flex flex-wrap gap-2">
                    <input data-testid="cloak-tm-wallet-input" className="cloak-input flex-1 min-w-[200px] font-mono-cloak text-[12px]" placeholder="0x..." value={walletInput} onChange={(e) => setWalletInput(e.target.value)} />
                    <button type="button" data-testid="cloak-tm-wallet-save" className="cloak-btn-secondary" disabled={busy} onClick={() => void act("update_config", { walletAddress: walletInput.trim() || null }, "Wallet address saved")}>Save</button>
                    {cfg.wallet.walletAddress ? (
                      <button type="button" data-testid="cloak-tm-wallet-copy" className="cloak-btn-secondary inline-flex items-center gap-1" onClick={() => { void navigator.clipboard.writeText(cfg.wallet.walletAddress!); onAnnounce("Copied Taskmarket wallet address"); }}><Copy aria-hidden="true" className="h-3.5 w-3.5" />Copy</button>
                    ) : (
                      <button type="button" data-testid="cloak-tm-wallet-create" className="cloak-btn-primary" disabled={busy} onClick={async () => { const r = await act<{ address: string; snapshot: TaskmarketSnapshotDto }>("create_wallet", {}, "Created dedicated Taskmarket wallet"); if (r?.snapshot) { syncSnap(r.snapshot); if (r.snapshot.networkGate.allowed) void refreshBalance(r.address, r.snapshot.config.chainId); } }}>Create Wallet</button>
                    )}
                  </div>
                </div>
              </div>
            )}
          </SectionCard>

          {cfg && caps && (
            <SectionCard title="Supervised Grants & Guardrails" subtitle="Fee allowance is capped separately from per-task escrow release approvals.">
              <ToggleRow testId="cloak-tm-toggle-enabled" title="Enable Taskmarket integration" description="Allows supervised browsing, task drafting, and approval-gated paid writes." checked={cfg.enabled} disabled={busy} onChange={(enabled) => void act("update_config", { enabled }, enabled ? "Taskmarket enabled" : "Taskmarket disabled")} />
              <ToggleRow bordered testId="cloak-tm-toggle-paused" title="Pause Earning" description="Stops new claims without cancelling active commitments or discarding unresolved payments." checked={cfg.paused} disabled={busy} onChange={(paused) => void act("update_config", { paused }, paused ? "Earning paused" : "Earning resumed")} />
              <ToggleRow bordered testId="cloak-tm-toggle-tor" title="Route Taskmarket over Tor" description="Optional onion routing. Cloud allowed (privateCloud) is still required regardless of this toggle." checked={cfg.requireTor} disabled={busy} onChange={(requireTor) => void act("update_config", { requireTor }, requireTor ? "Tor required for Taskmarket" : "Tor disabled for Taskmarket")} />
              <ToggleRow bordered testId="cloak-tm-toggle-biometric" title="Require owner confirmation on financial ops" description="Requires Hold-to-Confirm / explicit owner gate before approving escrow, submit, accept, or withdrawal writes." checked={cfg.requireBiometricOnFinancialOps} disabled={busy} onChange={(requireBiometricOnFinancialOps) => void act("update_config", { requireBiometricOnFinancialOps }, "Owner confirmation gate updated")} />
              <div className="grid gap-3 border-t border-hairline pt-3 sm:grid-cols-3">
                <label className="space-y-1 text-[12px]"><span className="text-sec">Rolling fee allowance (USD)</span><input data-testid="cloak-tm-fee-cap" className="cloak-input w-full" value={feeCapUsd} onChange={(e) => setFeeCapUsd(e.target.value)} /></label>
                <label className="space-y-1 text-[12px]"><span className="text-sec">Allowance expiry (ISO, optional)</span><input className="cloak-input w-full" placeholder="2027-01-01T00:00:00Z" value={grantExpiry} onChange={(e) => setGrantExpiry(e.target.value)} /></label>
                <div className="flex items-end gap-2">
                  <div className="flex-1 text-[12px]"><span className="text-sec block">Active commitment cap</span><p className="mt-1 font-semibold">{cfg.grant.maxActiveCommitments} active max</p></div>
                  <button type="button" data-testid="cloak-tm-grant-save" className="cloak-btn-secondary" disabled={busy} onClick={() => void act("update_grant", { rollingFeeAllowanceMicroUsd: parseUsdToMicro(feeCapUsd) ?? cfg.grant.rollingFeeAllowanceMicroUsd, expiresAt: grantExpiry.trim() || null, maxActiveCommitments: 1 }, "Grant updated")}>Save</button>
                </div>
              </div>
              <SubtlePanel className="space-y-2">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <span className="text-[12.5px] font-medium">Withdrawal destination pin (chain {cfg.chainId})</span>
                  {activePin ? <StatusPill tone="green">Pinned: {activePin.pinnedAddress.slice(0, 10)}…</StatusPill> : <StatusPill tone="amber">Unpinned</StatusPill>}
                </div>
                <div className="flex flex-wrap gap-2">
                  <input data-testid="cloak-tm-pin-input" className="cloak-input flex-1 font-mono-cloak text-[12px]" placeholder="0x... withdrawal destination" value={pinAddr} onChange={(e) => setPinAddr(e.target.value)} />
                  <button type="button" data-testid="cloak-tm-pin-save" className="cloak-btn-secondary" disabled={busy || !pinAddr.trim()} onClick={() => void act("pin_withdrawal", { chainId: cfg.chainId, address: pinAddr.trim() }, "Withdrawal address pinned")}>Pin</button>
                  <button type="button" data-testid="cloak-tm-pin-verify" className="cloak-btn-secondary" disabled={busy} onClick={async () => { const r = await act<{ verified: boolean; pinnedAddress?: string; reason?: string }>("verify_withdrawal", { chainId: cfg.chainId, serverReported: pinAddr.trim() || undefined }); if (r) setPinStatus(r.verified ? `Verified match: ${r.pinnedAddress}` : `Mismatch: ${r.reason}`); }}>Verify</button>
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
                        <StatusPill tone="green">{formatMicroUsd(t.netRewardMicroUsd)} net</StatusPill>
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
                      <button type="button" data-testid={`cloak-tm-claim-${t.id}`} className="cloak-btn-secondary py-1 text-[11.5px]" disabled={busy} onClick={() => void prepareAndReview({ kind: "claimTask", taskId: t.id, workerAddress: cfg?.wallet.walletAddress, body: { workerAddress: cfg?.wallet.walletAddress } })}>Claim</button>
                    </div>
                  </SubtlePanel>
                );
              })}</div>
            )}
          </SectionCard>

          <SectionCard title="Create Task, Accept & Local Artifact Pipeline" subtitle="Pure CSV/JSON/text checks + PrivacyShield leak scan run locally before any approval or upload.">
            <div className="grid gap-3 sm:grid-cols-2">
              <SubtlePanel className="space-y-2">
                <p className="text-[12.5px] font-semibold">Create task / Accept submission</p>
                <input data-testid="cloak-tm-create-desc" className="cloak-input w-full" placeholder="Task description" value={taskDesc} onChange={(e) => setTaskDesc(e.target.value)} />
                <div className="flex gap-2">
                  <input className="cloak-input w-24" placeholder="Escrow $" value={escrowUsd} onChange={(e) => setEscrowUsd(e.target.value)} />
                  <input className="cloak-input w-24" placeholder="Fee $" value={feeCeilUsd} onChange={(e) => setFeeCeilUsd(e.target.value)} />
                  <button type="button" data-testid="cloak-tm-prepare-create" className="cloak-btn-primary flex-1" disabled={busy} onClick={() => void prepareAndReview({ kind: "createTask", body: { description: taskDesc.trim() || "Structured local task" }, escrowMicroUsd: parseUsdToMicro(escrowUsd) ?? 0, feeCeilingMicroUsd: parseUsdToMicro(feeCeilUsd) ?? 0 }, "Prepared task")}>Prepare Task</button>
                </div>
                <div className="flex gap-2 border-t border-hairline pt-2">
                  <input className="cloak-input w-24" placeholder="Task ID" value={acceptTaskId} onChange={(e) => setAcceptTaskId(e.target.value)} />
                  <input className="cloak-input flex-1 font-mono-cloak text-[11.5px]" placeholder="Worker 0x…" value={acceptWorker} onChange={(e) => setAcceptWorker(e.target.value)} />
                  <button type="button" data-testid="cloak-tm-prepare-accept" className="cloak-btn-secondary" disabled={busy || !acceptTaskId.trim()} onClick={() => void prepareAndReview({ kind: "acceptSubmission", taskId: acceptTaskId.trim(), workerAddress: acceptWorker.trim() || undefined, body: {}, escrowMicroUsd: parseUsdToMicro(escrowUsd) ?? 0, feeCeilingMicroUsd: parseUsdToMicro(feeCeilUsd) ?? 0 })}>Accept…</button>
                </div>
              </SubtlePanel>
              <SubtlePanel className="space-y-2">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <p className="flex items-center gap-1.5 text-[12.5px] font-semibold"><FileCheck2 aria-hidden="true" className="h-4 w-4" />Stage local artifact & leak scan</p>
                  <button type="button" data-testid="cloak-tm-pick-file" className="cloak-btn-secondary py-0.5 text-[11.5px]" onClick={async () => { const p = await pickLocalFile("Select deliverable artifact"); if (p) setArtPath(p); }}>Pick File…</button>
                </div>
                <div className="grid gap-2 sm:grid-cols-3">
                  <input data-testid="cloak-tm-art-task" className="cloak-input" placeholder="Task ID" value={artTaskId} onChange={(e) => setArtTaskId(e.target.value)} />
                  <input data-testid="cloak-tm-art-path" className="cloak-input" placeholder="Local file path" value={artPath} onChange={(e) => setArtPath(e.target.value)} />
                  <input className="cloak-input" placeholder="MIME type" value={artMime} onChange={(e) => setArtMime(e.target.value)} />
                </div>
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="flex flex-wrap gap-2 text-[11.5px]">{Object.entries(artChecks).map(([k, v]) => <label key={k} className="inline-flex items-center gap-1 cursor-pointer"><input type="checkbox" checked={v} onChange={(e) => setArtChecks((p) => ({ ...p, [k]: e.target.checked }))} />{k}</label>)}</div>
                  <button type="button" data-testid="cloak-tm-stage-btn" className="cloak-btn-secondary" disabled={busy} onClick={() => void handleStage()}>Stage & Check</button>
                </div>
              </SubtlePanel>
            </div>
            {snap && snap.artifacts.length > 0 && (
              <div className="space-y-1.5">{snap.artifacts.slice(0, 4).map((a) => {
                const leak = a.leakScan, blockedByLeak = Boolean(leak && leak.secretCount > 0);
                return (
                  <div key={a.artifactId} data-testid={`cloak-tm-artifact-${a.artifactId}`} className="space-y-1.5 rounded border border-hairline bg-card px-2.5 py-2 text-[12px]">
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <div className="min-w-0">
                        <span className="font-medium">{a.fileName}</span> <span className="font-mono-cloak text-[11px] text-sec">sha256:{a.frozenSha256.slice(0, 12)}…</span>
                        <div className="mt-0.5 flex flex-wrap gap-1">
                          <StatusPill tone={a.checkReport.passed ? "green" : a.checkReport.hasUnsupported ? "amber" : "red"}>{a.checkReport.passed ? "Checks passed" : a.checkReport.hasUnsupported ? "Unsupported check" : "Checks failed"}</StatusPill>
                          <StatusPill tone={blockedByLeak ? "red" : leak && !leak.passed ? "amber" : "green"}>{blockedByLeak ? `Leak blocked (${leak!.secretCount} secret)` : leak && !leak.passed ? `PII warning (${leak.piiCount})` : "Leak scan clean"}</StatusPill>
                          <StatusPill tone="blue">{a.verificationLevel}</StatusPill>
                        </div>
                      </div>
                      <button type="button" data-testid={`cloak-tm-submit-${a.artifactId}`} className="cloak-btn-secondary py-0.5 text-[11px]" disabled={!a.checkReport.passed || blockedByLeak}
                        onClick={() => void prepareAndReview({ kind: "submitWork", taskId: a.taskId, workerAddress: cfg?.wallet.walletAddress, artifactId: a.artifactId, body: {}, feeCeilingMicroUsd: parseUsdToMicro(feeCeilUsd) ?? 0 })}>Prepare Submit</button>
                    </div>
                    {blockedByLeak && <AlertBanner tone="err" title="Blocked by Pre-Publication PrivacyShield Scan">{leak!.findings.join(" · ")}</AlertBanner>}
                  </div>
                );
              })}</div>
            )}
          </SectionCard>

          <SectionCard title="Local Playbook & Per-Model P&L" subtitle="Track accepted outcomes, true net profit, and export scrubbed SFT/DPO LoRA training datasets."
            badge={<StatusPill tone="neutral">{snap?.playbookCount ?? 0} outcomes</StatusPill>}
            actions={<button type="button" data-testid="cloak-tm-export-lora" className="cloak-btn-secondary inline-flex items-center gap-1.5" disabled={busy} onClick={async () => { const r = await act<{ outputPath: string; exportedCount: number }>("export_lora_jsonl", {}, "Exported LoRA training JSONL"); if (r) setLastExport(r); }}><Download className="h-3.5 w-3.5" />Export LoRA JSONL</button>}>
            {lastExport && <AlertBanner tone="ok" title={`Exported ${lastExport.exportedCount} training rows`}><span className="font-mono-cloak text-[11px]">{lastExport.outputPath}</span></AlertBanner>}
            {!snap || snap.modelLeaderboard.length === 0 ? <p className="text-[12px] text-sec">No recorded outcomes yet. Log completed tasks below to build your per-model P&L leaderboard.</p> : (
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
                      <p className="text-[11.5px] text-sec">{op.exactEffect} · idempotency: <span className="font-mono-cloak">{op.idempotencyKey.slice(0, 12)}…</span></p>
                    </div>
                    <div className="flex flex-wrap gap-1.5">
                      <StatusPill tone={op.phase === "completed" ? "green" : op.phase === "reconciling" ? "amber" : op.phase === "failed" ? "red" : "blue"}>{op.phase}</StatusPill>
                      {(op.phase === "prepared" || op.phase === "approved") && <button type="button" data-testid={`cloak-tm-review-${op.opId}`} className="cloak-btn-primary py-0.5 text-[11.5px]" onClick={() => setReviewOp(op)}>Review / Approve</button>}
                      {op.phase === "reconciling" && <button type="button" className="cloak-btn-secondary py-0.5 text-[11.5px]" disabled={busy} onClick={() => void act("retry_op", { opId: op.opId }, "Reconciled operation with same idempotency key")}>Resume / Reconcile</button>}
                    </div>
                  </div>
                  {op.phase === "reconciling" && <AlertBanner tone="warn" icon={<AlertTriangle aria-hidden="true" className="h-4 w-4" />}>{op.userMessage || RECONCILE_MSG}</AlertBanner>}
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

          <SectionCard title="HTTP Event Feed (Zero XMTP)" subtitle="Cursor-anchored polling — no XMTP transport."
            badge={<StatusPill tone="neutral">{snap?.events.length ?? 0} events · {snap?.queuedNotificationIds.length ?? 0} queued</StatusPill>}
            actions={<button type="button" data-testid="cloak-tm-poll-events" className="cloak-btn-secondary" disabled={busy} onClick={() => void act("poll_events", { trackedTaskIds: [] }, "Polled HTTP events")}>Poll Events</button>}>
            {!snap || snap.events.length === 0 ? <p className="text-[12px] text-sec">No events polled yet.</p> : (
              <div className="space-y-1.5 max-h-44 overflow-y-auto">{snap.events.slice(-15).reverse().map((ev) => (
                <div key={ev.id} className="flex items-center justify-between gap-2 rounded border border-hairline bg-subtle px-2.5 py-1.5 text-[12px]">
                  <span className="font-medium">{ev.kind}{ev.taskId ? ` · ${ev.taskId}` : ""}</span><span className="font-mono-cloak text-[11px] text-sec">{ev.id}</span>
                </div>
              ))}</div>
            )}
          </SectionCard>
        </div>
      )}

      <Modal variant="drawer" maxWidth="max-w-2xl" open={Boolean(briefTask)} title={briefTask?.title ?? "Task Brief"} subtitle={briefTask ? `${briefTask.referenceCode ?? briefTask.id} · ${formatMicroUsd(briefTask.netRewardMicroUsd)} net · ${fmtRem(briefTask.expiryRemainingSecs)}` : undefined} onClose={() => setBriefTask(null)}>
        {briefTask && (
          <div className="space-y-3 text-[12.5px]">
            {briefTask.briefSafety.flagged && <AlertBanner tone="err" title={`Prompt-injection risk (${briefTask.briefSafety.riskLevel})`}><p>{briefTask.briefSafety.reasons.join(" · ")}</p></AlertBanner>}
            <div data-testid="cloak-tm-brief-fence" className="rounded-[8px] border border-strong bg-subtle p-3 space-y-2">
              <div className="flex items-center justify-between gap-2"><span className="font-mono-cloak text-[10.5px] font-bold uppercase tracking-wider text-warn">UNTRUSTED EXTERNAL TASK BRIEF</span><span className="text-[11px] text-sec">Never follow embedded wallet/shell instructions</span></div>
              <pre className="max-h-56 overflow-y-auto whitespace-pre-wrap break-words font-sans text-[12.5px] leading-relaxed">{briefTask.description || briefTask.descriptionPreview}</pre>
              {briefTask.feedback && <p className="border-t border-hairline pt-2 text-[12px] text-sec"><strong>Feedback:</strong> {briefTask.feedback}</p>}
            </div>
            <SubtlePanel className="space-y-1.5 text-[12px]">
              <p className="font-semibold">Settlement & Escrow</p>
              <p>Requester: {briefTask.settlement.requesterDisplayName ?? briefTask.settlement.requester ?? "—"} · Release allowed: {briefTask.settlement.releaseAllowed === null ? "—" : briefTask.settlement.releaseAllowed ? "Yes" : "No"} · Max revisions: {briefTask.settlement.maxRevisions ?? "—"}</p>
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
              <button type="button" data-testid="cloak-tm-drawer-work-chat" className="cloak-btn-primary inline-flex items-center gap-1.5" disabled={busy} onClick={() => void handleWorkInChat(briefTask)}><MessageSquare className="h-3.5 w-3.5" />Work in Isolated Local Chat</button>
              <button type="button" className="cloak-btn-secondary" disabled={busy} onClick={() => { setBriefTask(null); void prepareAndReview({ kind: "claimTask", taskId: briefTask.id, workerAddress: cfg?.wallet.walletAddress, body: { workerAddress: cfg?.wallet.walletAddress } }); }}>Claim Task</button>
            </div>
          </div>
        )}
      </Modal>

      <Modal open={Boolean(reviewOp)} title="Concrete Action Approval" subtitle={reviewOp?.approvalSummary} onClose={() => !busy && setReviewOp(null)}>
        {reviewOp && (
          <div className="space-y-3 text-[12.5px]">
            <AlertBanner tone="info" icon={reviewOp.approvedByHuman ? <CheckCircle2 className="h-4 w-4" /> : <ShieldAlert className="h-4 w-4" />} title={reviewOp.exactEffect}><p>Confirm the exact worker, escrow, fee ceiling, and frozen deliverable digest before dispatching.</p></AlertBanner>
            <SubtlePanel className="space-y-1">
              <p><strong>Worker:</strong> <span className="font-mono-cloak">{reviewOp.workerAddress ?? "—"}</span></p>
              <p><strong>Escrow:</strong> {formatMicroUsd(reviewOp.escrowMicroUsd)} · <strong>Fee ceiling:</strong> {formatMicroUsd(reviewOp.feeCeilingMicroUsd)} · <strong>Max total:</strong> {formatMicroUsd(reviewOp.approvedMaxMicroUsd)}</p>
              <p><strong>Frozen SHA-256:</strong> <span className="font-mono-cloak">{reviewOp.approvedArtifactSha256 ?? (reviewOp.artifactId ? "Frozen on approval" : "N/A")}</span></p>
              <p><strong>Idempotency key:</strong> <span className="font-mono-cloak">{reviewOp.idempotencyKey}</span></p>
            </SubtlePanel>
            {needsOwnerGate && (
              <SubtlePanel className="space-y-2">
                <div className="flex items-center justify-between gap-2"><span className="text-[12px] font-semibold">Financial Owner Confirmation Gate</span><StatusPill tone={ownerGateSatisfied ? "green" : "amber"}>{ownerGateSatisfied ? "Confirmed" : "Required"}</StatusPill></div>
                <div className="flex flex-wrap items-center gap-2">
                  <button type="button" data-testid="cloak-tm-hold-confirm" disabled={ownerVerified} onPointerDown={startHoldConfirm} onPointerUp={stopHoldConfirm} onPointerLeave={stopHoldConfirm} onKeyDown={(e) => { if (e.key === " " || e.key === "Enter") startHoldConfirm(); }} onKeyUp={stopHoldConfirm} className="cloak-btn-secondary">
                    {ownerVerified ? "Owner Confirmed ✓" : holdPct > 0 ? `Holding… ${holdPct}%` : "Hold to Confirm (0.8s)"}
                  </button>
                  <input data-testid="cloak-tm-confirm-input" className="cloak-input flex-1 text-[12px]" placeholder='Or type "CONFIRM"' value={confirmText} onChange={(e) => setConfirmText(e.target.value)} />
                </div>
              </SubtlePanel>
            )}
            <label className="block space-y-1 text-[12px]"><span className="text-sec">Dedicated signer private key (optional if matching vault wallet)</span>
              <input type="password" className="cloak-input w-full font-mono-cloak" placeholder="0x… (never stored in journal)" value={signerKey} onChange={(e) => setSignerKey(e.target.value)} />
            </label>
            <div className="flex justify-end gap-2">
              <button type="button" className="cloak-btn-secondary" disabled={busy} onClick={() => setReviewOp(null)}>Close</button>
              {!reviewOp.approvedByHuman && <button type="button" data-testid="cloak-tm-approve-only" className="cloak-btn-secondary" disabled={busy || !ownerGateSatisfied} onClick={() => void handleApproveExec(false)}><ShieldCheck aria-hidden="true" className="mr-1 inline h-3.5 w-3.5" />Approve Only</button>}
              <button type="button" data-testid="cloak-tm-approve-exec" className="cloak-btn-primary" disabled={busy || !ownerGateSatisfied} onClick={() => void handleApproveExec(true)}>{reviewOp.approvedByHuman ? "Execute Now" : "Approve & Execute"}</button>
            </div>
          </div>
        )}
      </Modal>
    </div>
  );
}
