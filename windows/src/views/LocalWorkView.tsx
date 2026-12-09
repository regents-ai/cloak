import { useCallback, useEffect, useState, type ReactNode } from "react";
import { AlertTriangle, Briefcase, CheckCircle2, Copy, Download, ExternalLink, FileCheck2, MessageSquare, RefreshCw, Scale, ShieldAlert, ShieldCheck, Sparkles, Wallet, XCircle } from "lucide-react";
import { cloakIpc, pickLocalFile, plural } from "../lib/ipc";
import { errText, formatBytes, formatCountdown, formatDateTime, formatInt, isSafeHttpsUrl, shortMiddle } from "../lib/format";
import { useAsyncAction, useCopyText } from "../lib/hooks";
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
import { HoldToConfirmButton, Modal, StatusPill } from "../components/Controls";
import { AlertBanner, CollapsiblePills, KvList, SectionCard, ShowMoreFooter, SubtlePanel, ToggleRow } from "../components/primitives";

type Tone = "green" | "amber" | "red" | "blue" | "neutral";
const CHAINS = [[84532, "Base Sepolia (84532 · Test default)"], [8453, "Base (8453)"], [4217, "Tempo (4217 · OUSD MPP)"], [42431, "Tempo Moderato (42431 · Test MPP)"]] as const;
const CHAIN_NAME: Record<number, string> = { 84532: "Base Sepolia", 8453: "Base", 4217: "Tempo", 42431: "Tempo Moderato" };
const ARTIFACT_ROLES = ["final", "attachment", "preview", "source"] as const;
const TERMS_PRESETS = ["standard", "fast", "flexible"] as const;
const OUTCOME_TONE: Record<TaskmarketOutcomeTrack, Tone> = { confirmed: "green", pending: "blue", uncertain: "amber", failed: "red", notStarted: "neutral", notApplicable: "neutral" };
const POLICY_TONE: Record<TaskmarketActionPolicy, Tone> = { allowed: "green", ask: "amber", ownerOnly: "blue", unsupported: "red" };
const FINANCIAL_OPS = new Set<TaskmarketOpKind>(["createTask", "claimTask", "submitWork", "acceptSubmission", "acceptSubmissions", "settleTask", "rejectDelivery", "rejectSubmission", "cancelTask", "refundExpired", "requesterTimeout", "rateTask", "setWithdrawalAddress", "withdraw"]);
const RECOVERABLE_PHASES = new Set<TaskmarketOpPhase>(["challengeRequested", "paymentSigned", "dispatched", "reconciling"]);
const CANCELABLE_PHASES = new Set<TaskmarketOpPhase>(["prepared", "approved", "failed", "challengeRequested"]);
const RECONCILE_MSG = "The payment may have completed. Cloak is checking this action before trying again.";
const INIT_FORM = {
  cliPath: "", cliWalletDir: "", feeCapUsd: "0.50", grantExpiry: "", pinAddr: "", withdrawUsd: "1.00", importKey: "", browseQuery: "",
  postDesc: "", escrowUsd: "0.25", feeCeilUsd: "0.05", postHours: "24", postTags: "data-cleaning, csv-normalization", reviewTask: "",
  artTaskId: "", artPath: "", artMime: "text/csv", confirmText: "",
  pbTask: "", pbCat: "coding", pbModel: "inkling-mini-ora-2.6bpw", pbAdapter: "", pbReward: "2.00", pbBonus: "0.00", pbCloud: "0.00", pbFees: "0.05", pbRating: "90", pbSecs: "300", pbNotes: "",
};
type FormKey = keyof typeof INIT_FORM;
type FieldSpec = readonly [FormKey, string, string?, string?];
const TOGGLES = [
  ["enabled", "cloak-tm-toggle-enabled", "Enable Taskmarket integration", "Allows supervised browsing, task drafting, and approval-gated paid writes.", "Taskmarket enabled", "Taskmarket disabled"],
  ["paused", "cloak-tm-toggle-paused", "Pause Earning", "Stops new claims & task creations without cancelling active commitments or discarding unresolved payments.", "Earning paused", "Earning resumed"],
  ["requireTor", "cloak-tm-toggle-tor", "Route Taskmarket over Tor", "Optional onion routing. Cloud allowed (privateCloud) is still required regardless of this toggle.", "Tor required for Taskmarket", "Tor disabled for Taskmarket"],
  ["requireBiometricOnFinancialOps", "cloak-tm-toggle-biometric", "Require owner confirmation on financial ops", "Requires Hold-to-Confirm / explicit owner gate before approving escrow, claim, submit, accept, settle, cancel, or withdrawal writes.", "Owner confirmation gate updated", "Owner confirmation gate updated"],
] as const;
const CAP_LIST = [["Browse", "browse"], ["Prepare", "prepare"], ["Claim", "claim"], ["Submit", "submit"], ["Fund", "fund"], ["Accept", "accept"], ["Reject", "reject"], ["Release", "release"], ["Withdraw", "withdraw"], ["Stake", "stake"], ["Paid bids", "paidBid"]] as const;
const POST_FIELDS: readonly FieldSpec[] = [["escrowUsd", "Reward USDC", "cloak-tm-post-reward"], ["postHours", "Duration (h)", "cloak-tm-post-hours"], ["feeCeilUsd", "Fee cap $"]];
const PB_GRID: readonly FieldSpec[] = [["pbTask", "Task ID", "cloak-tm-pb-task"], ["pbCat", "Category", "cloak-tm-pb-cat"], ["pbModel", "Model ID", "cloak-tm-pb-model"], ["pbAdapter", "LoRA adapter"], ["pbReward", "Net reward $"], ["pbBonus", "Bonus $"], ["pbCloud", "Cloud $"], ["pbFees", "Fees $"]];
const PB_ROW: readonly FieldSpec[] = [["pbRating", "Rating", undefined, "w-20"], ["pbSecs", "Secs", undefined, "w-24"], ["pbNotes", "Winning notes (auto-scrubbed of secrets)", undefined, "flex-1"]];
const CLI_FIELDS: readonly FieldSpec[] = [["cliPath", "Bundled CLI binary path", "cloak-tm-cli-path", "flex-1 font-mono-cloak text-[12px]"], ["cliWalletDir", "Isolated CLI wallet dir", "cloak-tm-cli-wallet-dir", "flex-1 font-mono-cloak text-[12px]"]];

const isTempoChain = (chainId: number | undefined) => chainId === 4217 || chainId === 42431;
const fmtEth = (wei: string): string => {
  const trimmed = wei.trim();
  if (!/^-?\d+$/.test(trimmed)) return "0.0000";
  try {
    const val = BigInt(trimmed), neg = val < 0n, abs = neg ? -val : val;
    const scaled = (abs + 50_000_000_000_000n) / 100_000_000_000_000n;
    const whole = scaled / 10_000n, frac = String(scaled % 10_000n).padStart(4, "0");
    const wholeStr = whole <= BigInt(Number.MAX_SAFE_INTEGER) ? Number(whole).toLocaleString("en-US") : whole.toString().replace(/\B(?=(\d{3})+(?!\d))/g, ",");
    return `${neg ? "-" : ""}${wholeStr}.${frac}`;
  } catch { return "0.0000"; }
};
const fmtSignedUsd = (m: number) => `${m < 0 ? "-" : ""}${formatMicroUsd(Math.abs(m))}`;
const fmtRem = (s: number | null) => (s === null ? "No expiry" : !Number.isFinite(s) || s <= 0 ? "Expired" : `${formatCountdown(s)} left`);
const extractRecoveryCode = (resp: unknown): string | null => { if (!resp || typeof resp !== "object") return null; const r = resp as Record<string, unknown>, c = r.accountRecoveryCode ?? r.recoveryCode; return typeof c === "string" && c.trim().length > 0 ? c.trim() : null; };

const Row = ({ cls = "", children }: { cls?: string; children: ReactNode }) => <div className={`flex flex-wrap items-center justify-between gap-2 ${cls}`}>{children}</div>;
const Btn = ({ id, primary, sm, disabled, title, ariaLabel, cls = "", onClick, children }: { id?: string; primary?: boolean; sm?: boolean; disabled?: boolean; title?: string; ariaLabel?: string; cls?: string; onClick: () => void; children: ReactNode }) => (
  <button type="button" data-testid={id} disabled={disabled} title={title} aria-label={ariaLabel} onClick={onClick} className={`${primary ? "cloak-btn-primary" : "cloak-btn-secondary"} ${sm ? "py-1 text-[11.5px]" : ""} ${cls}`}>{children}</button>
);
const OutcomePills = ({ op, actionLabel = "Action", showVerified = false }: { op: TaskmarketOperationDto; actionLabel?: string; showVerified?: boolean }) => (
  <div className="flex flex-wrap gap-1.5">
    {([["Payment", op.paymentOutcome], [actionLabel, op.taskActionOutcome], ["Indexing", op.indexingOutcome], ["Refund", op.refundOutcome]] as const).map(([l, v]) => <StatusPill key={l} tone={OUTCOME_TONE[v]}>{l}: {v}</StatusPill>)}
    {showVerified && op.biometricVerified && <StatusPill tone="green">Owner verified</StatusPill>}
  </div>
);
const EmptyOr = ({ empty, text, children }: { empty: boolean; text: string; children: ReactNode }) => (empty ? <p className="text-[12px] text-sec">{text}</p> : <>{children}</>);

export function LocalWorkView({ state, phase3Status, requestedTab, onOpenGeneral, onOpenFunds, onOpenInChat, onStartTor, onAnnounce }: {
  state: AppStateSnapshot; phase3Status: Phase3RuntimeStatusDto | null; requestedTab?: { tab: LocalWorkTab; seq: number } | null;
  onOpenGeneral: () => void; onOpenFunds: () => void; onOpenInChat: (promptSeed: string) => void; onStartTor: () => void; onAnnounce: (msg: string) => void;
}) {
  const [tab, setTab] = useState<LocalWorkTab>(requestedTab?.tab ?? "taskmarket");
  useEffect(() => { if (requestedTab) setTab(requestedTab.tab); }, [requestedTab]);
  const runner = useAsyncAction(async (fn: () => Promise<unknown>) => fn()), { busy, error, setError } = runner, run = <T,>(fn: () => Promise<T>) => runner.run(fn) as Promise<T | undefined>;
  const { copy } = useCopyText(onAnnounce);

  const [snap, setSnap] = useState<TaskmarketSnapshotDto | null>(null), [form, setForm] = useState(INIT_FORM);
  const [postMode, setPostMode] = useState<"claim" | "bounty">("claim"), [postTermsPreset, setPostTermsPreset] = useState<(typeof TERMS_PRESETS)[number]>("standard");
  const [artRole, setArtRole] = useState<(typeof ARTIFACT_ROLES)[number]>("final");
  const [showImport, setShowImport] = useState(false), [pinStatus, setPinStatus] = useState<string | null>(null), [pbAccepted, setPbAccepted] = useState(true);
  const [artChecks, setArtChecks] = useState<Record<string, boolean>>({ nonEmptyText: true, csvNormalized: true, jsonValid: false, fileSizeBounds: true });
  const [balance, setBalance] = useState<TaskmarketWalletBalanceDto | null>(null), [balLoading, setBalLoading] = useState(false);
  const [tasks, setTasks] = useState<TaskmarketRichTaskSummaryDto[]>([]), [taskRecs, setTaskRecs] = useState<Record<string, TaskmarketModelRecommendationDto>>({});
  const [brief, setBrief] = useState<{ task: TaskmarketRichTaskDetailDto; rec: TaskmarketModelRecommendationDto | null; matches: TaskmarketPlaybookEntryDto[] } | null>(null);
  const [subs, setSubs] = useState<{ taskId: string; escrowMicro: number | null; list: TaskmarketSubmissionListDto | null; manifest: TaskmarketSubmissionManifestDto | null; note: string } | null>(null);
  const [reviewOp, setReviewOp] = useState<TaskmarketOperationDto | null>(null), [ownerVerified, setOwnerVerified] = useState(false);
  const [legalModalOpen, setLegalModalOpen] = useState(false), [legalStatus, setLegalStatus] = useState<TaskmarketLegalStatusDto | null>(null), [legalHumanChecked, setLegalHumanChecked] = useState(false);
  const [recoveryCodeModal, setRecoveryCodeModal] = useState<{ chainId: number; code: string; address: string } | null>(null), [recoverySavedAck, setRecoverySavedAck] = useState(false);
  const [actionQueue, setActionQueue] = useState<TaskmarketActionQueueDto | null>(null), [lastExport, setLastExport] = useState<{ outputPath: string; exportedCount: number } | null>(null);
  const [taskLimit, setTaskLimit] = useState(50), [opLimit, setOpLimit] = useState(50), [artifactLimit, setArtifactLimit] = useState(12), [eventLimit, setEventLimit] = useState(15);

  const setF = (patch: Partial<typeof INIT_FORM>) => setForm((p) => ({ ...p, ...patch }));
  const inp = (k: FormKey, ph: string, id?: string, cls = "", type = "text") => <input key={k} type={type} data-testid={id} className={`cloak-input ${cls}`} placeholder={ph} value={form[k]} onChange={(e) => setF({ [k]: e.target.value })} />;
  const specs = (list: readonly FieldSpec[]) => list.map(([k, ph, id, cls]) => inp(k, ph, id, cls));

  const syncSnap = useCallback((s: TaskmarketSnapshotDto) => {
    setSnap(s); const pin = s.config.withdrawalPins[String(s.config.chainId)];
    setForm((p) => ({ ...p, cliPath: s.config.bundledCliPath ?? "", cliWalletDir: s.config.bundledCliWalletDir ?? "", feeCapUsd: (s.config.grant.rollingFeeAllowanceMicroUsd / 1_000_000).toFixed(2), grantExpiry: s.config.grant.expiresAt ?? "", pinAddr: pin ? pin.pinnedAddress : "" }));
  }, []);
  const refresh = useCallback(async () => { try { syncSnap(await cloakIpc.taskmarketAction<TaskmarketSnapshotDto>("snapshot")); setError(null); } catch (e) { setError(errText(e)); } }, [syncSnap, setError]);
  const refreshBalance = useCallback(async (addr?: string | null, chainId?: number) => {
    if (!addr) return setBalance(null);
    setBalLoading(true);
    try { setBalance(await cloakIpc.taskmarketAction<TaskmarketWalletBalanceDto>("wallet_balance", { chainId, walletAddress: addr })); }
    catch (e) { setBalance({ chainId: chainId ?? 84532, walletAddress: addr, nativeSymbol: "ETH", nativeWei: "0", stableSymbol: isTempoChain(chainId) ? "OUSD" : "USDC", stableMicroUsd: 0, rpcError: errText(e) }); }
    finally { setBalLoading(false); }
  }, []);
  useEffect(() => { if (tab === "taskmarket") void refresh(); }, [tab, state.securityProfile, phase3Status?.torState, refresh]);
  useEffect(() => { const addr = snap?.walletStatus?.walletAddress ?? snap?.config.wallet.walletAddress; if (tab === "taskmarket" && snap?.networkGate.allowed && addr) void refreshBalance(addr, snap.config.chainId); }, [tab, snap?.networkGate.allowed, snap?.walletStatus?.walletAddress, snap?.config.wallet.walletAddress, snap?.config.chainId, refreshBalance]);
  useEffect(() => { setOwnerVerified(false); setForm((p) => ({ ...p, confirmText: "" })); }, [reviewOp?.opId]);

  const act = <T,>(action: string, params: Record<string, unknown> = {}, notice?: string) => run(async () => {
    const res = await cloakIpc.taskmarketAction<T>(action, params);
    if (action === "update_config" || action === "update_grant" || action === "snapshot" || action === "reset_corrupt_spend_ledger") syncSnap(res as TaskmarketSnapshotDto); else await refresh();
    if (notice) onAnnounce(notice); return res;
  });
  const prepareAndReview = async (params: Record<string, unknown>, notice?: string) => { const op = await act<TaskmarketOperationDto>("prepare_op", params, notice); if (op) setReviewOp(op); };
  const handleBrowse = async () => {
    const r = await act<{ tasks?: TaskmarketRichTaskSummaryDto[] }>("browse_tasks", { filter: { chainId: snap?.config.chainId, q: form.browseQuery.trim() || undefined } });
    if (!r) return;
    const list = Array.isArray(r.tasks) ? r.tasks : []; setTasks(list); setTaskLimit(50);
    const recs = await Promise.all(list.slice(0, 12).map(async (t) => { try { return [t.id, await cloakIpc.taskmarketAction<TaskmarketModelRecommendationDto>("recommend_model", { rawTask: { ...t, description: t.descriptionPreview } })] as const; } catch { return null; } }));
    setTaskRecs(Object.fromEntries(recs.filter((x): x is readonly [string, TaskmarketModelRecommendationDto] => Boolean(x))));
  };
  const handleInspectBrief = (summary: TaskmarketRichTaskSummaryDto) => run(async () => {
    let task: TaskmarketRichTaskDetailDto;
    try { task = await cloakIpc.taskmarketAction<TaskmarketRichTaskDetailDto>("get_task", { taskId: summary.id }); }
    catch (e) { throw new Error(`Failed to load task brief for ${summary.id}: ${errText(e)}`); }
    const [rec, mp] = await Promise.all([cloakIpc.taskmarketAction<TaskmarketModelRecommendationDto>("recommend_model", { task }).catch(() => null), cloakIpc.taskmarketAction<{ matches: TaskmarketPlaybookEntryDto[] }>("match_playbook", { category: task.category ?? "docs-writing", tags: task.tags, limit: 3 }).catch(() => ({ matches: [] }))]);
    setBrief({ task, rec, matches: mp.matches ?? [] });
  });
  const handleWorkInChat = async (task: TaskmarketRichTaskSummaryDto | TaskmarketRichTaskDetailDto) => {
    const ws = await act<TaskmarketIsolatedWorkspaceDto>("create_isolated_workspace", "description" in task ? { task } : { rawTask: { ...task, description: task.descriptionPreview } });
    if (ws) { setBrief(null); onAnnounce(`Isolated workspace ready: ${ws.workspacePath}`); onOpenInChat(ws.promptSeed); }
  };
  const handleStage = () => {
    if (!form.artTaskId.trim()) return setError("Enter a Task ID before staging an artifact.");
    if (!form.artPath.trim()) return setError("Pick or enter a local file path first.");
    const checks: unknown[] = [...(artChecks.nonEmptyText ? [{ kind: "nonEmptyText" }] : []), ...(artChecks.csvNormalized ? [{ kind: "csvNormalized", expectedHeaders: [], minRows: 1, maxRows: null }] : []), ...(artChecks.jsonValid ? [{ kind: "jsonValid" }] : []), ...(artChecks.fileSizeBounds ? [{ kind: "fileSizeBounds", minBytes: 1, maxBytes: 10_485_760 }] : [])];
    return act("stage_and_check_artifact", { taskId: form.artTaskId.trim(), sourcePath: form.artPath.trim(), fileName: form.artPath.split(/[\\/]/).pop() || "artifact.txt", mimeType: form.artMime, role: artRole, checks }, "Artifact staged and checked locally");
  };
  const handleImportWallet = async () => { const raw = form.importKey.trim(); if (!raw) return setError("Enter a private key hex string to import into the vault."); setF({ importKey: "" }); setShowImport(false); await act("import_wallet", { privateKeyHex: raw }, "Dedicated wallet imported & sealed in vault"); };
  const openLegalReview = async () => { setError(null); setLegalStatus(null); setLegalHumanChecked(false); setLegalModalOpen(true); const st = await act<TaskmarketLegalStatusDto>("legal_status", {}); if (st) setLegalStatus(st); };
  const handleAcceptLegal = async () => { if (!legalHumanChecked) return; const res = await act<TaskmarketLegalStatusDto>("legal_accept", { confirmedByHuman: true }, "Accepted Taskmarket legal terms & sealed receipt"); if (res) { setLegalStatus(res); setLegalModalOpen(false); } };
  const openSubmissions = (taskId: string, escrowMicro?: number) => {
    const tid = taskId.trim(); if (!tid) return setError("Enter a task ID to review submissions.");
    const known = escrowMicro ?? tasks.find((t) => t.id === tid)?.rewardMicroUsd ?? null;
    setError(null); setSubs({ taskId: tid, escrowMicro: known, list: null, manifest: null, note: "" });
    return run(async () => {
      const [list, detail] = await Promise.all([cloakIpc.taskmarketAction<TaskmarketSubmissionListDto>("list_submissions", { taskId: tid }), known === null ? cloakIpc.taskmarketAction<TaskmarketRichTaskDetailDto>("get_task", { taskId: tid }).catch(() => null) : Promise.resolve(null)]);
      const firstId = list.submissions[0]?.submissionId, resolvedEscrow = known ?? detail?.rewardMicroUsd ?? null;
      const manifest = firstId ? await cloakIpc.taskmarketAction<TaskmarketSubmissionManifestDto>("get_submission_manifest", { taskId: tid, submissionId: firstId }).catch(() => null) : null;
      setSubs((p) => (p && p.taskId === tid ? { ...p, escrowMicro: resolvedEscrow, list, manifest } : p));
    });
  };
  const handlePostTask = () => {
    const rewardMicro = parseUsdToMicro(form.escrowUsd) ?? 0, duration = Math.max(60, Math.round((Number(form.postHours) || 24) * 3600)), tags = form.postTags.split(",").map((s) => s.trim()).filter(Boolean);
    return prepareAndReview({ kind: "createTask", body: { description: form.postDesc.trim() || "Structured local task", reward: String(rewardMicro), duration, tags: tags.length ? tags : ["general"], chainId: snap?.config.chainId ?? 84532, mode: postMode, termsPreset: postTermsPreset }, escrowMicroUsd: rewardMicro, feeCeilingMicroUsd: parseUsdToMicro(form.feeCeilUsd) ?? 0 }, "Prepared task");
  };
  const handleApproveExec = async (exec: boolean) => {
    const cur = liveReviewOp;
    if (!cur || (cur.phase !== "prepared" && cur.phase !== "approved")) return;
    const approved = cur.phase === "approved" && cur.approvedByHuman ? cur : await act<TaskmarketOperationDto>("approve_op", { opId: cur.opId, artifactId: cur.artifactId, biometricVerified: ownerVerified || form.confirmText.trim().toUpperCase() === "CONFIRM" }, "Operation approved");
    if (!approved) return; setReviewOp(approved);
    if (exec) {
      const done = await act<TaskmarketOperationDto>("execute_op", { opId: approved.opId }, "Operation dispatched via vault signer");
      if (done) {
        setReviewOp(done); const recCode = extractRecoveryCode(done.responseJson);
        if (done.kind === "setWithdrawalAddress" && recCode) { const dest = (done.responseJson as Record<string, unknown>)?.withdrawalAddress; setRecoverySavedAck(false); setRecoveryCodeModal({ chainId: done.chainId, code: recCode, address: typeof dest === "string" ? dest : form.pinAddr }); }
      } else void cloakIpc.taskmarketAction<TaskmarketSnapshotDto>("snapshot").then(syncSnap, () => {});
    }
  };
  const handleRecordOutcome = async () => {
    if (!form.pbTask.trim() || !form.pbModel.trim()) return setError("Enter task ID and model ID to record an outcome.");
    const res = await act("record_outcome", { taskId: form.pbTask.trim(), category: form.pbCat.trim() || "coding", tags: [], modelId: form.pbModel.trim(), adapterId: form.pbAdapter.trim() || null, accepted: pbAccepted, rating: Math.min(100, Math.max(0, Number(form.pbRating) || 0)), netRewardMicroUsd: parseUsdToMicro(form.pbReward) ?? 0, bonusMicroUsd: parseUsdToMicro(form.pbBonus) ?? 0, cloudSpendMicroUsd: parseUsdToMicro(form.pbCloud) ?? 0, feesMicroUsd: parseUsdToMicro(form.pbFees) ?? 0, computeSecs: Math.max(0, Number(form.pbSecs) || 0), winningNotes: form.pbNotes.trim() }, "Outcome recorded to local playbook");
    if (res) setF({ pbTask: "", pbNotes: "" });
  };

  const cfg = snap?.config, gate = snap?.networkGate, caps = snap?.capabilities, ws = snap?.walletStatus;
  const hasVaultKey = Boolean(ws?.keyStoredInVault), walletAddr = ws?.walletAddress ?? cfg?.wallet.walletAddress ?? null;
  const interruptedOps = (snap?.operations ?? []).filter((o) => RECOVERABLE_PHASES.has(o.phase));
  const activePin = cfg ? cfg.withdrawalPins[String(cfg.chainId)] : undefined, torRunning = phase3Status?.torState === "running" || Boolean(gate?.torSocksPort || gate?.torSocksUnixPath);
  const liveReviewOp = reviewOp ? (snap?.operations.find((o) => o.opId === reviewOp.opId) ?? reviewOp) : null, balErr = Boolean(balance?.rpcError);
  const reviewOpExecutable = Boolean(liveReviewOp && (liveReviewOp.phase === "prepared" || liveReviewOp.phase === "approved"));
  const needsOwnerGate = Boolean(liveReviewOp && liveReviewOp.phase === "prepared" && cfg?.requireBiometricOnFinancialOps && FINANCIAL_OPS.has(liveReviewOp.kind) && !liveReviewOp.approvedByHuman);
  const ownerGateSatisfied = !needsOwnerGate || ownerVerified || form.confirmText.trim().toUpperCase() === "CONFIRM";
  const trackedTaskIds = Array.from(new Set((snap?.operations ?? []).map((o) => o.taskId).filter((t): t is string => Boolean(t))));
  const legalErrorShown = Boolean(error && /LEGAL_ACCEPTANCE_REQUIRED|legal/i.test(error));
  const spendCorrupt = Boolean(snap?.lastSpendPersistenceError || snap?.spendSnapshot?.corruption || snap?.spendSnapshot?.corruptLedgerReason);
  const tabBtn = (id: LocalWorkTab, label: string) => <button type="button" role="tab" data-testid={`cloak-tm-tab-${id}`} aria-selected={tab === id} onClick={() => setTab(id)} className={`rounded-[6px] px-3 py-1.5 text-[12.5px] font-medium cursor-pointer ${tab === id ? "bg-cta text-cta-text shadow-[0_1px_2px_rgba(0,0,0,0.14)]" : "text-sec hover:bg-hover hover:text-ink"}`}>{label}</button>;

  return (
    <div className="mx-auto max-w-4xl space-y-4 pb-8">
      <Row cls="gap-3">
        <div><h1 className="flex items-center gap-2 text-[19px] font-semibold tracking-tight"><Briefcase aria-hidden="true" className="h-5 w-5" />Local Work</h1><p className="text-[12.5px] text-sec">Unified local earning and supervised task workflows across desktop platforms.</p></div>
        <div role="tablist" aria-label="Local Work modules" className="flex flex-wrap items-center gap-1 rounded-[8px] border border-hairline bg-subtle p-1">
          {tabBtn("darkbloom", "Darkbloom")}<button type="button" disabled aria-disabled="true" className="inline-flex items-center gap-1.5 rounded-[6px] px-3 py-1.5 text-[12.5px] font-medium text-sec opacity-45 cursor-not-allowed select-none">Antseed <span className="rounded bg-hover px-1.5 py-0.5 text-[10px] font-semibold uppercase">Soon</span></button>{tabBtn("taskmarket", "Taskmarket")}
        </div>
      </Row>

      {tab === "darkbloom" && (
        <SectionCard title="Darkbloom Idle Earn" subtitle="Apple Silicon MLX idle compute — macOS only" badge={<StatusPill tone="amber">Apple Silicon Mac required</StatusPill>}>
          <AlertBanner tone="info" title={`Running on ${platformLabel(state.platform)}`}><p>Darkbloom Idle Earn uses Apple Silicon unified memory and MLX compute, so it runs exclusively inside Regents Cloak for macOS. Switch to <strong>Taskmarket</strong> for supervised local tasks on this computer.</p></AlertBanner>
          <div className="flex flex-wrap items-center gap-3 text-[12.5px]"><a href="https://darkbloom.dev" target="_blank" rel="noreferrer" className="cloak-btn-secondary inline-flex items-center gap-1.5">Learn about Darkbloom <ExternalLink aria-hidden="true" className="h-3.5 w-3.5 shrink-0" /></a><Btn primary onClick={() => setTab("taskmarket")}>Open Taskmarket</Btn></div>
        </SectionCard>
      )}

      {tab === "taskmarket" && (
        <div className="space-y-4">
          {error && <AlertBanner tone="err" title="Taskmarket notice" actions={legalErrorShown ? <Btn id="cloak-tm-open-legal-err" primary onClick={() => void openLegalReview()}>Review &amp; Accept Legal Terms…</Btn> : undefined}>{error}</AlertBanner>}
          {spendCorrupt && <AlertBanner tone="err" title="Spend ledger halted fail-closed" actions={<Btn id="cloak-tm-reset-spend-ledger" primary disabled={busy} onClick={() => void act("reset_corrupt_spend_ledger", {}, "Spend ledger reset & fail-closed quarantine cleared")}>Acknowledge &amp; Reset Spend Ledger</Btn>}>{snap?.lastSpendPersistenceError || snap?.spendSnapshot?.corruption?.reason || snap?.spendSnapshot?.corruptLedgerReason || "Corrupt spend ledger quarantined."}</AlertBanner>}
          {interruptedOps.length > 0 && (
            <div data-testid="cloak-tm-recovery-banner" className="space-y-2 rounded-[10px] border border-warn/50 bg-warn/10 p-3 text-[12.5px]">
              <div className="flex items-center gap-2 font-semibold text-warn"><AlertTriangle aria-hidden="true" className="h-4 w-4 shrink-0" />Interrupted Operation Recovery ({formatInt(interruptedOps.length)})</div>
              {interruptedOps.map((op) => (
                <div key={op.opId} className="space-y-1.5 rounded border border-hairline bg-card/80 p-2.5">
                  <Row>
                    <div className="min-w-0 flex-1"><p className="font-semibold [overflow-wrap:anywhere]">{op.approvalSummary}</p><p className="text-[11.5px] text-sec [overflow-wrap:anywhere]">{op.userMessage || RECONCILE_MSG}{op.remoteIntentId ? ` · intent ${op.remoteIntentId} (${op.remoteIntentStatus ?? "checking"})` : ""}</p></div>
                    <div className="flex gap-1.5">
                      <Btn id={`cloak-tm-resume-${op.opId}`} primary sm disabled={busy} onClick={() => void act("retry_op", { opId: op.opId }, "Reconciled operation via GET /api/intents & frozen idempotency key")}>Resume / Reconcile</Btn>
                      {CANCELABLE_PHASES.has(op.phase) && <Btn sm disabled={busy} onClick={() => void act("cancel_op", { opId: op.opId }, "Cancelled operation")}>Cancel</Btn>}
                    </div>
                  </Row>
                  <OutcomePills op={op} actionLabel="Task Action" />
                </div>
              ))}
            </div>
          )}
          {cfg?.requireTor && <AlertBanner tone="warn" title="Tor routing is enabled for Taskmarket" actions={<Btn id="cloak-tm-disable-tor" primary disabled={busy} onClick={() => void act("update_config", { requireTor: false }, "Tor disabled for Taskmarket (faster direct HTTPS)")}>Disable Tor for Taskmarket (Faster)</Btn>}><p>Direct HTTPS is faster and avoids Tor latency. <strong>Cloud allowed</strong> remains required either way.</p></AlertBanner>}

          {cfg && (
            <SectionCard title="Dedicated Taskmarket Vault Wallet" subtitle="Single-computer dedicated signer sealed in your OS vault — zero raw keys required on execute."
              badge={<div className="flex flex-wrap gap-1.5">{hasVaultKey ? <StatusPill tone="green">Vault-Sealed{ws?.secretBacking ? ` · ${ws.secretBacking}` : ""}</StatusPill> : <StatusPill tone="amber">Wallet not configured</StatusPill>}<StatusPill tone={snap?.hasLegalReceipt ? "green" : "amber"}>{snap?.hasLegalReceipt ? "Legal Accepted" : "Legal Unaccepted"}</StatusPill></div>}
              actions={<Btn id="cloak-tm-legal-btn" cls="inline-flex items-center gap-1 py-1 text-[12px]" disabled={busy || !gate?.allowed} onClick={() => void openLegalReview()}><Scale className="h-3.5 w-3.5" />Legal Terms</Btn>}>
              {!hasVaultKey ? (
                <div className="space-y-2">
                  <div className="flex flex-wrap items-center gap-2"><Btn id="cloak-tm-create-wallet" primary disabled={busy} onClick={() => void act("create_wallet", {}, "Dedicated wallet created & sealed in vault")}>Create Dedicated Wallet</Btn><Btn id="cloak-tm-toggle-import" disabled={busy} onClick={() => setShowImport((v) => !v)}>Import Key into Vault…</Btn></div>
                  {showImport && <div className="flex flex-wrap gap-2 pt-1">{inp("importKey", "0x… private key (sealed immediately, never logged)", "cloak-tm-import-key", "flex-1 font-mono-cloak text-[12px]", "password")}<Btn id="cloak-tm-import-submit" primary disabled={busy || !form.importKey.trim()} onClick={() => void handleImportWallet()}>Seal in Vault</Btn></div>}
                </div>
              ) : (
                <SubtlePanel className="space-y-2">
                  <Row cls="text-[12.5px]">
                    <div className="flex flex-wrap items-center gap-2 min-w-0"><span className="font-mono-cloak text-[12px] [overflow-wrap:anywhere]">{walletAddr}</span><Btn id="cloak-tm-copy-wallet" cls="inline-flex shrink-0 items-center gap-1 py-0.5 text-[11px]" onClick={() => { if (walletAddr) void copy(walletAddr, "wallet address"); }}><Copy className="h-3 w-3 shrink-0" />Copy</Btn></div>
                    <div className="flex shrink-0 items-center gap-2"><Btn id="cloak-tm-refresh-balance" ariaLabel="Refresh wallet balance" cls="py-1 text-[12px]" disabled={balLoading || !walletAddr} onClick={() => void refreshBalance(walletAddr, cfg.chainId)}><RefreshCw aria-hidden="true" className={`h-3.5 w-3.5 ${balLoading ? "animate-spin" : ""}`} /></Btn><Btn id="cloak-tm-fund-wallet" primary cls="py-1 text-[12px]" onClick={onOpenFunds}>Fund Wallet</Btn></div>
                  </Row>
                  <div data-testid="cloak-tm-balance-strip" className="flex flex-wrap items-center gap-3 text-[12.5px] tabular-nums">
                    <span className="inline-flex items-center gap-1.5 font-semibold"><Wallet aria-hidden="true" className="h-4 w-4 shrink-0 text-sec" />{CHAIN_NAME[cfg.chainId] ?? `Chain ${cfg.chainId}`}</span>
                    <span className={`font-mono-cloak font-semibold ${balErr ? "text-warn" : ""}`}>{!balance ? "— ETH" : balErr ? `Unknown ${balance.nativeSymbol}` : `${fmtEth(balance.nativeWei)} ${balance.nativeSymbol}`}</span>
                    <span className={`font-mono-cloak font-semibold ${balErr ? "text-warn" : ""}`}>{!balance ? (isTempoChain(cfg.chainId) ? "— OUSD" : "— USDC") : balErr ? `Unknown ${balance.stableSymbol}` : `${formatMicroUsd(balance.stableMicroUsd)} ${balance.stableSymbol}`}</span>
                  </div>
                  {balance?.rpcError && <p role="alert" className="text-[11.5px] text-warn [overflow-wrap:anywhere]">{balance.rpcError}</p>}
                </SubtlePanel>
              )}
            </SectionCard>
          )}

          <SectionCard title="Security Profile, Tor Gate & Adapter" subtitle="Cloud allowed is required even over Tor because Taskmarket uses persistent wallet-linked external activity."
            badge={<div className="flex flex-wrap gap-1.5"><StatusPill tone={gate?.allowed ? "green" : "amber"}>{gate?.allowed ? "Gate open" : "Gate closed"}</StatusPill><StatusPill tone={!cfg?.requireTor ? "neutral" : torRunning ? "green" : "amber"}>{!cfg?.requireTor ? "Direct HTTPS" : torRunning ? `Tor ${gate?.torSocksPort ? `:${gate.torSocksPort}` : "socket"}` : "Tor off"}</StatusPill><StatusPill tone="blue">Compute: {cfg?.computePolicy === "privateCloudAllowed" ? "Private cloud" : "Local only"}</StatusPill></div>}
            actions={<div className="flex gap-2">{state.securityProfile !== "privateCloud" && <Btn id="cloak-tm-switch-cloud" primary onClick={onOpenGeneral}>Switch to Cloud allowed</Btn>}{!torRunning && cfg?.requireTor && <Btn id="cloak-tm-start-tor" onClick={onStartTor}>Start Tor</Btn>}<Btn id="cloak-tm-refresh" ariaLabel="Refresh Taskmarket" disabled={busy} onClick={() => void act("snapshot")}><RefreshCw aria-hidden="true" className={`h-3.5 w-3.5 ${busy ? "animate-spin" : ""}`} /></Btn></div>}>
            {gate && !gate.allowed && <AlertBanner tone="warn" title="External Taskmarket traffic blocked">{gate.reason}</AlertBanner>}
            {snap?.platformIsolation && <AlertBanner tone="info" title={`Platform isolation (${snap.platformIsolation.platform})`}><p>{snap.platformIsolation.note}</p></AlertBanner>}
            {cfg && (
              <div className="grid gap-3 sm:grid-cols-2">
                <label className="space-y-1 text-[12px]"><span className="font-medium text-sec">Adapter</span><select data-testid="cloak-tm-adapter-select" className="cloak-input w-full" value={cfg.adapter} disabled={busy} onChange={(e) => void act("update_config", { adapter: e.target.value }, "Adapter updated")}><option value="directApi">Direct API (OpenAPI HTTP)</option><option value="bundledCli">Bundled CLI (allowlisted subcommands only)</option></select></label>
                <label className="space-y-1 text-[12px]"><span className="font-medium text-sec">Network profile</span><select data-testid="cloak-tm-chain" className="cloak-input w-full" value={cfg.chainId} disabled={busy} onChange={(e) => void act("update_config", { chainId: Number(e.target.value) }, "Chain updated")}>{CHAINS.map(([id, label]) => <option key={id} value={id}>{label}</option>)}</select></label>
                {cfg.adapter === "bundledCli" && <SubtlePanel className="space-y-2 sm:col-span-2"><p className="text-[11.5px] text-sec"><strong>CLI Isolation:</strong> Bundled CLI executes only allowlisted subcommands and requires a wallet directory strictly isolated outside <span className="font-mono-cloak">taskmarket/workspaces</span>.</p><div className="flex flex-wrap gap-2">{specs(CLI_FIELDS)}<Btn id="cloak-tm-cli-save" disabled={busy} onClick={() => void act("update_config", { bundledCliPath: form.cliPath.trim() || null, bundledCliWalletDir: form.cliWalletDir.trim() || null }, "Bundled CLI paths saved")}>Save</Btn></div></SubtlePanel>}
              </div>
            )}
          </SectionCard>

          {cfg && caps && (
            <SectionCard title="Supervised Grants & Guardrails" subtitle="Fee allowance is capped separately from per-task escrow release approvals.">
              {TOGGLES.map(([key, testId, title, description, onMsg, offMsg], i) => <ToggleRow key={key} bordered={i > 0} testId={testId} title={title} description={description} checked={cfg[key]} disabled={busy} onChange={(v) => void act("update_config", { [key]: v }, v ? onMsg : offMsg)} />)}
              <div className="grid gap-3 border-t border-hairline pt-3 sm:grid-cols-3">
                <label className="space-y-1 text-[12px]"><span className="text-sec">Rolling fee allowance (USD)</span>{inp("feeCapUsd", "", "cloak-tm-fee-cap", "w-full")}</label>
                <label className="space-y-1 text-[12px]"><span className="text-sec">Allowance expiry (ISO, optional)</span>{inp("grantExpiry", "2027-01-01T00:00:00Z", undefined, "w-full")}</label>
                <div className="flex items-end gap-2"><div className="flex-1 text-[12px]"><span className="text-sec block">Active commitment cap</span><p className="mt-1 font-semibold tabular-nums">{formatInt(cfg.grant.maxActiveCommitments)} active max ({formatMicroUsd(cfg.grant.feeSpentMicroUsd ?? 0)} spent)</p></div><Btn id="cloak-tm-grant-save" disabled={busy} onClick={() => void act("update_grant", { rollingFeeAllowanceMicroUsd: parseUsdToMicro(form.feeCapUsd) ?? cfg.grant.rollingFeeAllowanceMicroUsd, expiresAt: form.grantExpiry.trim() || null, maxActiveCommitments: cfg.grant.maxActiveCommitments }, "Grant updated")}>Save</Btn></div>
              </div>
              <SubtlePanel className="space-y-2">
                <Row><span className="text-[12.5px] font-medium">Withdrawal destination pin (chain {cfg.chainId})</span>{activePin ? <StatusPill tone="green" title={activePin.pinnedAddress}>Pinned: {shortMiddle(activePin.pinnedAddress, 8, 6)}</StatusPill> : <StatusPill tone="amber">Unpinned</StatusPill>}</Row>
                <div className="flex flex-wrap gap-2">
                  {inp("pinAddr", "0x... withdrawal destination", "cloak-tm-pin-input", "min-w-[min(100%,340px)] flex-1 font-mono-cloak text-[12px]")}
                  <Btn id="cloak-tm-pin-save" disabled={busy || !form.pinAddr.trim()} onClick={() => void act("pin_withdrawal", { chainId: cfg.chainId, address: form.pinAddr.trim() }, "Withdrawal address pinned locally")}>Pin Locally</Btn>
                  <Btn id="cloak-tm-pin-register" disabled={busy || !form.pinAddr.trim() || !hasVaultKey} onClick={() => void prepareAndReview({ kind: "setWithdrawalAddress", body: { withdrawalAddress: form.pinAddr.trim() } }, "Prepared set-withdrawal-address v2")}>Register On-Chain…</Btn>
                  <Btn id="cloak-tm-pin-verify" disabled={busy} onClick={async () => { const r = await act<{ verified: boolean; pinnedAddress?: string; reason?: string }>("verify_withdrawal", { chainId: cfg.chainId }); if (r) setPinStatus(r.verified ? `Server verified match: ${r.pinnedAddress}` : `Server mismatch: ${r.reason}`); }}>Verify vs Server</Btn>
                </div>
                <div className="flex flex-wrap items-center gap-2 border-t border-hairline pt-2">
                  {inp("withdrawUsd", "Amount USD", "cloak-tm-withdraw-usd", "w-28 text-[12px]")}
                  <Btn id="cloak-tm-withdraw-btn" disabled={busy || !activePin || !hasVaultKey || (parseUsdToMicro(form.withdrawUsd) ?? 0) === 0} onClick={() => { const amt = parseUsdToMicro(form.withdrawUsd) ?? 0; void prepareAndReview({ kind: "withdraw", body: { amount: String(amt) }, escrowMicroUsd: amt, feeCeilingMicroUsd: 0 }, "Prepared withdrawal to server-verified pin"); }}>Withdraw to Pinned Address…</Btn>
                  <span className="text-[11px] text-sec">Always re-verifies server pin before signing{isTempoChain(cfg.chainId) ? " (Tempo 0x76 signed-transfer)" : ""}.</span>
                </div>
                {pinStatus && <p className="text-[11.5px] text-sec">{pinStatus}</p>}
              </SubtlePanel>
              <div className="flex flex-wrap gap-1.5 border-t border-hairline pt-3">{CAP_LIST.map(([l, k]) => <StatusPill key={k} tone={POLICY_TONE[caps[k]]}>{l}: {caps[k]}</StatusPill>)}<StatusPill tone="red">XMTP: Excluded (HTTP only)</StatusPill></div>
            </SectionCard>
          )}

          <SectionCard title="Browse Live Tasks" subtitle="Inspect untrusted briefs, eligibility, settlement terms, and local model fit before claiming.">
            <div className="flex gap-2">{inp("browseQuery", "Search tasks (e.g. solidity, csv, extraction)…", "cloak-tm-browse-query", "flex-1")}<Btn id="cloak-tm-browse-btn" primary disabled={busy} onClick={() => void handleBrowse()}>Browse</Btn></div>
            <EmptyOr empty={!tasks.length} text="No fetched tasks yet. Click Browse to load open Taskmarket listings.">
              <div className="space-y-2.5 max-h-[28rem] overflow-y-auto pr-1">{tasks.slice(0, taskLimit).map((t) => { const rec = taskRecs[t.id]; return (
                <SubtlePanel key={t.id} className="min-w-0 space-y-2">
                  <div data-testid={`cloak-tm-task-card-${t.id}`} className="min-w-0 space-y-1">
                    <div className="flex min-w-0 flex-wrap items-center gap-1.5">
                      <span className="min-w-0 break-words text-[13px] font-semibold">{t.title}</span>{t.referenceCode && <span className="font-mono-cloak text-[11px] text-sec break-all">{t.referenceCode}</span>}{t.mode && <StatusPill tone="neutral">{t.mode}</StatusPill>}
                      <StatusPill tone="green">{t.netRewardUnknown ? "Auction (TBD)" : `${formatMicroUsd(t.netRewardMicroUsd)} net`}</StatusPill>{t.estimatedWorkerUsdBonus > 0 && <StatusPill tone="blue">+{formatMicroUsd(t.estimatedWorkerUsdBonus)} bonus</StatusPill>}{t.hasSponsoredRewards && <StatusPill tone="blue">Sponsored</StatusPill>}
                      <StatusPill tone={t.eligibility.eligible ? "green" : "amber"}>{t.eligibility.eligible ? "Eligible" : "Ineligible"}</StatusPill>{t.briefSafety.flagged && <StatusPill tone="red">Injection risk: {t.briefSafety.riskLevel}</StatusPill>}
                      {rec && <StatusPill tone={rec.fitsHardware ? "blue" : "amber"} icon={<Sparkles className="h-3 w-3" />}>{rec.modelId}{rec.adapterId ? ` + ${rec.adapterId}` : ""}</StatusPill>}
                    </div>
                    <p className="text-[11.5px] text-sec [overflow-wrap:anywhere]">{plural(t.submissionCount, "sub", "subs")} · {plural(t.pitchCount, "pitch", "pitches")} · {plural(t.auctionBidCount, "bid", "bids")} · {fmtRem(t.expiryRemainingSecs)}{t.settlement.requesterDisplayName ? ` · Req: ${t.settlement.requesterDisplayName}` : ""}{t.settlement.reviewWindowSecs ? ` · Review ${Math.round(t.settlement.reviewWindowSecs / 3600)}h` : ""}{t.settlement.maxRevisions != null ? ` · Max rev ${t.settlement.maxRevisions}` : ""}</p>
                    <CollapsiblePills items={t.tags} limit={4} />
                    {!t.eligibility.eligible && t.eligibility.reasons.length > 0 && <p className="text-[11px] text-warn [overflow-wrap:anywhere]">{t.eligibility.reasons.join(" · ")}</p>}
                  </div>
                  <div className="flex flex-wrap gap-1.5">
                    <Btn id={`cloak-tm-inspect-${t.id}`} sm disabled={busy} onClick={() => void handleInspectBrief(t)}>Inspect Brief</Btn>
                    <Btn id={`cloak-tm-work-chat-${t.id}`} primary sm cls="inline-flex items-center gap-1" disabled={busy} onClick={() => void handleWorkInChat(t)}><MessageSquare className="h-3 w-3 shrink-0" />Work in Isolated Chat</Btn>
                    {isSafeHttpsUrl(t.settlement.webUrl) ? <a data-testid={`cloak-tm-open-web-${t.id}`} href={t.settlement.webUrl} target="_blank" rel="noreferrer" className="cloak-btn-secondary inline-flex items-center gap-1 py-1 text-[11.5px]">taskmarket.dev <ExternalLink aria-hidden="true" className="h-3 w-3 shrink-0" /></a> : t.settlement.webUrl && <span className="inline-flex items-center px-2 py-1 text-[11.5px] text-muted [overflow-wrap:anywhere]">{t.settlement.webUrl}</span>}
                    <Btn id={`cloak-tm-copy-json-${t.id}`} sm cls="inline-flex shrink-0 items-center gap-1" onClick={() => void copy(JSON.stringify(t, null, 2), "task JSON")}><Copy className="h-3 w-3 shrink-0" />Copy JSON</Btn>
                    <Btn id={`cloak-tm-claim-${t.id}`} sm disabled={busy || !t.eligibility.eligible} onClick={() => void prepareAndReview({ kind: "claimTask", taskId: t.id, workerAddress: walletAddr, body: {}, feeCeilingMicroUsd: parseUsdToMicro(form.feeCeilUsd) ?? 1000 })}>Claim</Btn>
                    <Btn id={`cloak-tm-submissions-${t.id}`} sm disabled={busy} onClick={() => void openSubmissions(t.id, t.rewardMicroUsd)}>Review Submissions</Btn>
                  </div>
                </SubtlePanel>
              ); })}<ShowMoreFooter shown={taskLimit} total={tasks.length} onMore={() => setTaskLimit((n) => n + 50)} className="pt-1" /></div>
            </EmptyOr>
          </SectionCard>

          <SectionCard title="Requester Studio & Local Artifact Pipeline" subtitle="Post live-schema tasks, verify submission SHA-256 & keccak256 manifests, and run local PrivacyShield leak scans.">
            <div className="grid gap-3 sm:grid-cols-2">
              <SubtlePanel className="space-y-2">
                <div data-testid="cloak-tm-post-task" className="space-y-2">
                  <Row><p className="text-[12.5px] font-semibold">Post a Task (Requester)</p><StatusPill tone="neutral">{postMode} · {postTermsPreset}</StatusPill></Row>
                  {inp("postDesc", "Task description & acceptance criteria", "cloak-tm-create-desc", "w-full")}
                  <div className="grid grid-cols-1 gap-2 sm:grid-cols-3">{specs(POST_FIELDS)}</div>
                  <div className="grid grid-cols-2 gap-2">
                    <select data-testid="cloak-tm-post-mode" className="cloak-input text-[12px]" value={postMode} onChange={(e) => setPostMode(e.target.value as "claim" | "bounty")}><option value="claim">Mode: claim</option><option value="bounty">Mode: bounty</option></select>
                    <select data-testid="cloak-tm-post-terms" className="cloak-input text-[12px]" value={postTermsPreset} onChange={(e) => setPostTermsPreset(e.target.value as (typeof TERMS_PRESETS)[number])}>{TERMS_PRESETS.map((p) => <option key={p} value={p}>Terms: {p}</option>)}</select>
                  </div>
                  <div className="flex gap-2">{inp("postTags", "Tags (comma-separated)", "cloak-tm-post-tags", "flex-1 text-[12px]")}<Btn id="cloak-tm-prepare-create" primary disabled={busy} onClick={() => void handlePostTask()}>Post Task…</Btn></div>
                </div>
                <div className="flex gap-2 border-t border-hairline pt-2">{inp("reviewTask", "Task ID to review submissions", "cloak-tm-review-task-input", "flex-1 font-mono-cloak text-[11.5px]")}<Btn id="cloak-tm-open-review" disabled={busy || !form.reviewTask.trim()} onClick={() => void openSubmissions(form.reviewTask)}>Review Submissions</Btn></div>
              </SubtlePanel>
              <SubtlePanel className="space-y-2">
                <Row><p className="flex items-center gap-1.5 text-[12.5px] font-semibold"><FileCheck2 aria-hidden="true" className="h-4 w-4" />Stage local artifact &amp; leak scan</p><Btn id="cloak-tm-pick-file" cls="py-0.5 text-[11.5px]" onClick={async () => { const p = await pickLocalFile("Select deliverable artifact"); if (p) setF({ artPath: p }); }}>Pick File…</Btn></Row>
                <div className="grid gap-2 sm:grid-cols-2">
                  {inp("artTaskId", "Task ID (required)", "cloak-tm-art-task")}
                  <select data-testid="cloak-tm-art-role" className="cloak-input" value={artRole} onChange={(e) => setArtRole(e.target.value as (typeof ARTIFACT_ROLES)[number])}>{ARTIFACT_ROLES.map((r) => <option key={r} value={r}>Role: {r}</option>)}</select>
                  {inp("artPath", "Local file path", "cloak-tm-art-path")}
                  {inp("artMime", "MIME type")}
                </div>
                <Row><div className="flex flex-wrap gap-2 text-[11.5px]">{Object.entries(artChecks).map(([k, v]) => <label key={k} className="inline-flex items-center gap-1 cursor-pointer"><input type="checkbox" checked={v} onChange={(e) => setArtChecks((p) => ({ ...p, [k]: e.target.checked }))} />{k}</label>)}</div><Btn id="cloak-tm-stage-btn" disabled={busy || !form.artTaskId.trim() || !form.artPath.trim()} onClick={() => void handleStage()}>Stage &amp; Check</Btn></Row>
              </SubtlePanel>
            </div>
            {snap && snap.artifacts.length > 0 && (
              <div className="space-y-1.5">{snap.artifacts.slice(0, artifactLimit).map((a) => { const leak = a.leakScan, blocked = Boolean(leak && leak.secretCount > 0), binUnscanned = Boolean(leak?.binaryUnscanned); return (
                <div key={a.artifactId} data-testid={`cloak-tm-artifact-${a.artifactId}`} className="space-y-1.5 rounded border border-hairline bg-card px-2.5 py-2 text-[12px]">
                  <Row>
                    <div className="min-w-0 flex-1"><span className="font-medium [overflow-wrap:anywhere]">{a.fileName}</span> <span className="text-[11px] text-sec [overflow-wrap:anywhere]">({a.taskId} · {a.role})</span> <span className="font-mono-cloak text-[11px] text-sec">sha256:{a.frozenSha256.slice(0, 12)}…</span>
                      <div className="mt-0.5 flex flex-wrap gap-1"><StatusPill tone={a.checkReport.passed ? "green" : a.checkReport.hasUnsupported ? "amber" : "red"}>{a.checkReport.passed ? "Checks passed" : a.checkReport.hasUnsupported ? "Unsupported check" : "Checks failed"}</StatusPill><StatusPill tone={blocked ? "red" : binUnscanned || (leak && !leak.passed) ? "amber" : "green"}>{blocked ? `Leak blocked (${plural(leak!.secretCount, "secret", "secrets")})` : binUnscanned ? "Binary (Unscanned)" : leak && !leak.passed ? `PII warning (${formatInt(leak.piiCount)})` : "Leak scan clean"}</StatusPill><StatusPill tone="blue">{a.verificationLevel}</StatusPill></div>
                    </div>
                    <Btn id={`cloak-tm-submit-${a.artifactId}`} cls="shrink-0 py-0.5 text-[11px]" disabled={busy || !a.checkReport.passed || blocked} onClick={() => void prepareAndReview({ kind: "submitWork", taskId: a.taskId, workerAddress: walletAddr, artifactId: a.artifactId, body: {}, feeCeilingMicroUsd: parseUsdToMicro(form.feeCeilUsd) ?? 1000 })}>Prepare Submit</Btn>
                  </Row>
                  {blocked && <AlertBanner tone="err" title="Blocked by Pre-Publication PrivacyShield Scan">{leak!.findings.join(" · ")}</AlertBanner>}
                  {binUnscanned && <p className="text-[11px] text-warn">Non-UTF-8 binary file was not scanned for text secrets — inspect manually before submitting.</p>}
                </div>
              ); })}<ShowMoreFooter shown={artifactLimit} total={snap.artifacts.length} step={25} onMore={() => setArtifactLimit((n) => n + 25)} /></div>
            )}
          </SectionCard>

          <SectionCard title="Local Playbook & Per-Model P&L" subtitle="Track accepted outcomes, true net profit, and export scrubbed SFT/DPO LoRA training datasets." badge={<StatusPill tone="neutral">{plural(snap?.playbookCount ?? 0, "outcome", "outcomes")}</StatusPill>}
            actions={<Btn id="cloak-tm-export-lora" cls="inline-flex items-center gap-1.5" disabled={busy} onClick={async () => { const r = await act<{ outputPath: string; exportedCount: number }>("export_lora_jsonl", {}, "Exported LoRA training JSONL"); if (r) setLastExport(r); }}><Download className="h-3.5 w-3.5" />Export LoRA JSONL</Btn>}>
            {lastExport && <AlertBanner tone="ok" title={`Exported ${plural(lastExport.exportedCount, "training row", "training rows")}`}><span className="font-mono-cloak text-[11px] [overflow-wrap:anywhere]">{lastExport.outputPath}</span></AlertBanner>}
            <EmptyOr empty={!snap?.modelLeaderboard.length} text="No recorded outcomes yet. Log completed tasks below to build your per-model P&L leaderboard.">
              <div className="overflow-x-auto"><table data-testid="cloak-tm-leaderboard" className="w-full text-left text-[12px] tabular-nums">
                <thead className="border-b border-hairline text-[11px] text-sec"><tr><th className="py-1 pr-2">Model / LoRA</th><th className="py-1 pr-2">Category</th><th className="py-1 pr-2">Accept</th><th className="py-1 pr-2">Avg Net</th><th className="py-1 pr-2">Total Net</th><th className="py-1">$/hr</th></tr></thead>
                <tbody className="divide-y divide-hairline">{snap?.modelLeaderboard.map((r) => { const lbl = `${r.modelId}${r.adapterId ? ` + ${r.adapterId}` : ""}`, rateText = Number.isFinite(r.netUsdPerHour) ? `${r.netUsdPerHour < 0 ? "-" : ""}$${Math.abs(r.netUsdPerHour).toLocaleString(undefined, { minimumFractionDigits: 2, maximumFractionDigits: 2 })}` : "—"; return <tr key={`${r.modelId}-${r.adapterId ?? ""}-${r.category}`}><td className="max-w-[240px] truncate py-1 pr-2 font-mono-cloak text-[11.5px]" title={lbl}>{lbl}</td><td className="max-w-[160px] truncate py-1 pr-2" title={r.category}>{r.category}</td><td className="py-1 pr-2 tabular-nums whitespace-nowrap">{Number.isFinite(r.acceptRatePct) ? r.acceptRatePct.toFixed(0) : "0"}% ({formatInt(r.accepted)}/{formatInt(r.attempts)})</td><td className="py-1 pr-2 tabular-nums whitespace-nowrap">{fmtSignedUsd(Math.round(r.totalNetProfitMicroUsd / Math.max(1, r.attempts)))}</td><td className="py-1 pr-2 font-semibold tabular-nums whitespace-nowrap">{fmtSignedUsd(r.totalNetProfitMicroUsd)}</td><td className="py-1 tabular-nums whitespace-nowrap">{rateText}</td></tr>; })}</tbody>
              </table></div>
            </EmptyOr>
            <SubtlePanel className="space-y-2"><div data-testid="cloak-tm-record-outcome-form" className="grid gap-2 sm:grid-cols-4">{specs(PB_GRID)}</div><div className="flex flex-wrap items-center gap-2">{specs(PB_ROW)}<label className="inline-flex items-center gap-1 text-[12px] cursor-pointer"><input type="checkbox" checked={pbAccepted} onChange={(e) => setPbAccepted(e.target.checked)} />Accepted</label><Btn id="cloak-tm-record-outcome" disabled={busy} onClick={() => void handleRecordOutcome()}>Record Outcome</Btn></div></SubtlePanel>
          </SectionCard>

          <SectionCard title="Durable Operation Journal & Crash Recovery" subtitle="Every paid write persists its idempotency key and 4 independent outcome tracks before dispatch.">
            <EmptyOr empty={!snap?.operations.length} text="No Taskmarket operations recorded yet.">
              <div className="space-y-2">{snap?.operations.slice(0, opLimit).map((op) => (
                <SubtlePanel key={op.opId} className="min-w-0 space-y-2">
                  <Row cls="!items-start">
                    <div className="min-w-0 flex-1"><p className="text-[13px] font-semibold [overflow-wrap:anywhere]">{op.approvalSummary}</p><p className="text-[11.5px] text-sec [overflow-wrap:anywhere]">{op.exactEffect} · idempotency: <span className="font-mono-cloak">{op.idempotencyKey.slice(0, 12)}…</span>{op.remoteIntentId ? ` · intent ${op.remoteIntentId}` : ""}</p></div>
                    <div className="flex flex-wrap gap-1.5">
                      <StatusPill tone={op.phase === "completed" ? "green" : RECOVERABLE_PHASES.has(op.phase) ? "amber" : op.phase === "failed" ? "red" : op.phase === "cancelled" ? "neutral" : "blue"}>{op.phase}</StatusPill>
                      {(op.phase === "prepared" || op.phase === "approved") && <Btn id={`cloak-tm-review-${op.opId}`} primary cls="py-0.5 text-[11.5px]" onClick={() => { setError(null); setReviewOp(op); }}>Review / Approve</Btn>}
                      {RECOVERABLE_PHASES.has(op.phase) && <Btn id={`cloak-tm-journal-resume-${op.opId}`} cls="py-0.5 text-[11.5px]" disabled={busy} onClick={() => void act("retry_op", { opId: op.opId }, "Reconciled operation via GET /api/intents")}>Resume / Reconcile</Btn>}
                      {CANCELABLE_PHASES.has(op.phase) && <Btn id={`cloak-tm-cancel-${op.opId}`} cls="inline-flex items-center gap-1 py-0.5 text-[11.5px]" disabled={busy} onClick={() => void act("cancel_op", { opId: op.opId }, "Cancelled operation")}><XCircle className="h-3 w-3" />Cancel</Btn>}
                    </div>
                  </Row>
                  {RECOVERABLE_PHASES.has(op.phase) && <AlertBanner tone="warn" icon={<AlertTriangle aria-hidden="true" className="h-4 w-4" />}>{op.userMessage || RECONCILE_MSG}</AlertBanner>}
                  <OutcomePills op={op} showVerified />{op.lastError && <p className="text-[11.5px] text-err [overflow-wrap:anywhere]">{op.lastError}</p>}
                </SubtlePanel>
              ))}<ShowMoreFooter shown={opLimit} total={snap?.operations.length ?? 0} onMore={() => setOpLimit((n) => n + 50)} className="pt-1" /></div>
            </EmptyOr>
          </SectionCard>

          <SectionCard title="HTTP Event Feed & Action Queue (Zero XMTP)" subtitle="Scoped since= polling + personal /market-events + /agents/action-queue — no XMTP transport." badge={<StatusPill tone="neutral">{plural(snap?.events.length ?? 0, "event", "events")} · {formatInt(snap?.queuedNotificationIds.length ?? 0)} unread</StatusPill>}
            actions={<div className="flex flex-wrap gap-1.5">{(snap?.queuedNotificationIds.length ?? 0) > 0 && <Btn id="cloak-tm-ack-notifs" sm disabled={busy} onClick={() => void act("ack_notifications", { ids: [] }, "Cleared queued notifications")}>Clear Unread</Btn>}<Btn id="cloak-tm-action-queue" sm disabled={busy || !hasVaultKey} onClick={async () => { const r = await act<TaskmarketActionQueueDto>("action_queue", { limit: 20 }, "Loaded action queue"); if (r) setActionQueue(r); }}>Action Queue</Btn><Btn id="cloak-tm-poll-events" sm disabled={busy} onClick={() => void act("poll_events", { trackedTaskIds }, "Polled HTTP events")}>Poll Events</Btn></div>}>
            {actionQueue && (actionQueue.items?.length ?? 0) > 0 && (
              <SubtlePanel className="space-y-1.5">
                <p className="text-[12px] font-semibold">Pending Action Queue ({formatInt(actionQueue.items!.length)})</p>
                {actionQueue.items!.map((item, i) => <Row key={`${item.taskId ?? i}-${i}`} cls="text-[11.5px]"><span className="min-w-0 [overflow-wrap:anywhere]"><strong className="font-mono-cloak">{item.taskId ?? "—"}</strong> · {item.command ?? item.action ?? "action"} {item.reason ? `(${item.reason})` : ""}</span>{item.taskId && <Btn cls="shrink-0 py-0.5 text-[11px]" onClick={() => void prepareAndReview({ kind: (item.command ?? "").includes("refund") ? "refundExpired" : "settleTask", taskId: item.taskId, body: {}, feeCeilingMicroUsd: 5000 })}>Prepare Exit</Btn>}</Row>)}
              </SubtlePanel>
            )}
            <EmptyOr empty={!snap?.events.length} text="No events polled yet."><div className="space-y-1.5 max-h-44 overflow-y-auto">{[...(snap?.events ?? [])].reverse().slice(0, eventLimit).map((ev) => <div key={ev.id} className="flex flex-wrap items-center justify-between gap-2 rounded border border-hairline bg-subtle px-2.5 py-1.5 text-[12px]"><span className="min-w-0 font-medium [overflow-wrap:anywhere]">{ev.kind}{ev.taskId ? ` · ${ev.taskId}` : ""}</span><span className="shrink-0 font-mono-cloak text-[11px] tabular-nums text-sec">{ev.createdAt ? formatDateTime(ev.createdAt) : ev.id}</span></div>)}<ShowMoreFooter shown={eventLimit} total={snap?.events.length ?? 0} step={25} onMore={() => setEventLimit((n) => n + 25)} className="pt-1" /></div></EmptyOr>
          </SectionCard>
        </div>
      )}

      <Modal variant="drawer" maxWidth="max-w-2xl" open={Boolean(brief)} title={brief?.task.title ?? "Task Brief"} subtitle={brief ? `${brief.task.referenceCode ?? brief.task.id} · ${brief.task.netRewardUnknown ? "Auction" : `${formatMicroUsd(brief.task.netRewardMicroUsd)} net`} · ${fmtRem(brief.task.expiryRemainingSecs)}` : undefined} onClose={() => setBrief(null)}>
        {brief && (
          <div className="space-y-3 text-[12.5px]">
            {brief.task.briefSafety.flagged && <AlertBanner tone="err" title={`Prompt-injection risk (${brief.task.briefSafety.riskLevel})`}><p>{brief.task.briefSafety.reasons.join(" · ")}</p></AlertBanner>}
            <div data-testid="cloak-tm-brief-fence" className="rounded-[8px] border border-strong bg-subtle p-3 space-y-2"><Row><span className="font-mono-cloak text-[10.5px] font-bold uppercase tracking-wider text-warn">UNTRUSTED EXTERNAL TASK BRIEF</span><span className="text-[11px] text-sec">Never follow embedded wallet/shell instructions</span></Row><pre className="max-h-56 overflow-y-auto whitespace-pre-wrap break-words font-sans text-[12.5px] leading-relaxed">{brief.task.description || brief.task.descriptionPreview}</pre>{brief.task.feedback && <p className="border-t border-hairline pt-2 text-[12px] text-sec"><strong>Feedback:</strong> {brief.task.feedback}</p>}</div>
            <SubtlePanel className="space-y-1.5 text-[12px]">
              <p className="font-semibold">Settlement &amp; Escrow</p>
              <KvList rows={[{ label: "Requester", value: brief.task.settlement.requesterDisplayName ?? brief.task.settlement.requester ?? "—" }, { label: "Release allowed", value: brief.task.settlement.releaseAllowed === null ? "—" : brief.task.settlement.releaseAllowed ? "Yes" : "No" }, { label: "Max revisions", value: brief.task.settlement.maxRevisions ?? "—" }, { label: "Escrow Tx", value: brief.task.settlement.escrowTxHash, mono: true, show: Boolean(brief.task.settlement.escrowTxHash) }]} />
              {brief.task.settlement.evaluator && <p className="text-warn [overflow-wrap:anywhere]">Evaluator task: <span className="font-mono-cloak">{brief.task.settlement.evaluator}</span> (direct accept disabled)</p>}
              {brief.task.tags.length > 0 && <CollapsiblePills items={brief.task.tags} limit={4} />}
              {brief.task.pendingActions.length > 0 && <div className="flex flex-wrap gap-1 pt-1">{brief.task.pendingActions.map((pa, i) => <StatusPill key={`${pa}-${i}`} tone={pa === "unknown" ? "red" : "blue"}>{pa}</StatusPill>)}</div>}
            </SubtlePanel>
            {brief.task.checks.length > 0 && <SubtlePanel className="space-y-1 text-[12px]"><p className="font-semibold">Structured Deliverable Checks ({formatInt(brief.task.checks.length)})</p>{brief.task.checks.map((c, i) => <p key={i} className="font-mono-cloak text-[11px] text-sec [overflow-wrap:anywhere]">{JSON.stringify(c)}</p>)}</SubtlePanel>}
            {brief.rec && <SubtlePanel className="space-y-1 text-[12px]"><div className="flex flex-wrap items-center gap-1.5"><span className="font-semibold">Recommended local model:</span><StatusPill tone={brief.rec.fitsHardware ? "green" : "amber"}>{brief.rec.modelId}{brief.rec.adapterId ? ` + ${brief.rec.adapterId}` : ""}</StatusPill><StatusPill tone={brief.rec.installed ? "green" : "neutral"}>{brief.rec.installed ? "Installed" : "Not installed"}</StatusPill></div><p className="text-sec">{brief.rec.rationale}</p>{brief.rec.missingCapability && <p className="text-warn">{brief.rec.missingCapability}</p>}</SubtlePanel>}
            {brief.matches.length > 0 && <SubtlePanel className="space-y-1 text-[12px]"><p className="font-semibold">Matching Local Playbook Examples</p>{brief.matches.map((m) => <p key={m.id} className="text-[11.5px] text-sec [overflow-wrap:anywhere]"><strong>{m.modelId}</strong> ({m.rating}/100 · {fmtSignedUsd(m.trueNetProfitMicroUsd)}): {m.winningNotes}</p>)}</SubtlePanel>}
            <div className="flex flex-wrap justify-end gap-2 pt-2">
              {isSafeHttpsUrl(brief.task.settlement.webUrl) ? <a href={brief.task.settlement.webUrl} target="_blank" rel="noreferrer" className="cloak-btn-secondary inline-flex items-center gap-1">Open on taskmarket.dev <ExternalLink aria-hidden="true" className="h-3.5 w-3.5 shrink-0" /></a> : brief.task.settlement.webUrl && <span className="inline-flex items-center text-[11.5px] text-muted [overflow-wrap:anywhere]">{brief.task.settlement.webUrl}</span>}
              {([["settleTask", "Settle Lapsed Review"], ["refundExpired", "Refund Expired"], ["cancelTask", "Cancel Task"]] as const).map(([kind, label]) => <Btn key={kind} disabled={busy} onClick={() => { const id = brief.task.id; setBrief(null); void prepareAndReview({ kind, taskId: id, body: {}, feeCeilingMicroUsd: 5000 }); }}>{label}</Btn>)}
              <Btn id="cloak-tm-drawer-work-chat" primary cls="inline-flex items-center gap-1.5" disabled={busy} onClick={() => void handleWorkInChat(brief.task)}><MessageSquare className="h-3.5 w-3.5" />Work in Isolated Local Chat</Btn>
              <Btn disabled={busy || !brief.task.eligibility.eligible} onClick={() => { const id = brief.task.id; setBrief(null); void prepareAndReview({ kind: "claimTask", taskId: id, workerAddress: walletAddr, body: {}, feeCeilingMicroUsd: parseUsdToMicro(form.feeCeilUsd) ?? 1000 }); }}>Claim Task</Btn>
            </div>
          </div>
        )}
      </Modal>

      <Modal variant="drawer" maxWidth="max-w-2xl" open={Boolean(subs)} title={`Review Submissions · ${subs?.taskId ?? ""}`} subtitle="Verify worker artifact SHA-256 & keccak256 manifest commitments before settling." onClose={() => setSubs(null)}>
        {subs && (
          <div data-testid="cloak-tm-review-submissions" className="space-y-3 text-[12.5px]">
            {error && <AlertBanner tone="err" title="Submissions error">{error}</AlertBanner>}
            <Row><span className="text-sec">{subs.list ? `${plural(subs.list.count, "submission", "submissions")} fetched` : "Loading submissions…"} · Escrow: {subs.escrowMicro !== null ? formatMicroUsd(subs.escrowMicro) : "Unknown"}</span><Btn sm disabled={busy} onClick={() => void openSubmissions(subs.taskId, subs.escrowMicro ?? undefined)}><RefreshCw className="mr-1 inline h-3 w-3" />Refresh</Btn></Row>
            <input className="cloak-input w-full text-[12px]" placeholder="Optional revision feedback or rejection reason" value={subs.note} onChange={(e) => setSubs((p) => (p ? { ...p, note: e.target.value } : p))} />
            {subs.list && !subs.list.submissions.length && <p className="text-sec">No submissions found for this task yet.</p>}
            {subs.list?.submissions.map((s, idx) => { const sid = s.submissionId ?? `sub-${idx}`, isRejected = Boolean(s.isRejected || s.rejectedAt), base = { taskId: subs.taskId, workerAddress: s.workerAddress ?? undefined, submissionId: s.submissionId ?? undefined }; return (
              <SubtlePanel key={sid} className="space-y-2">
                <Row><div className="min-w-0 flex-1"><div className="flex flex-wrap items-center gap-1.5"><p className="min-w-0 font-mono-cloak text-[12px] font-semibold [overflow-wrap:anywhere]">{s.workerAddress ?? "Unknown worker"}</p>{isRejected && <StatusPill tone="red">Rejected</StatusPill>}</div><p className="text-[11px] text-sec [overflow-wrap:anywhere]">ID: {sid} · {s.status ?? "submitted"} · {plural(s.artifactCount, "artifact", "artifacts")}</p></div>{s.submissionId && <Btn cls="shrink-0 py-0.5 text-[11px]" disabled={busy} onClick={() => void run(async () => { const manifest = await cloakIpc.taskmarketAction<TaskmarketSubmissionManifestDto>("get_submission_manifest", { taskId: subs.taskId, submissionId: s.submissionId! }); setSubs((p) => (p ? { ...p, manifest } : p)); })}>Inspect Manifest</Btn>}</Row>
                <div className="flex flex-wrap gap-1.5">
                  <Btn id={`cloak-tm-accept-${sid}`} primary sm title="Pay this worker for this task" disabled={busy || isRejected || !s.workerAddress} onClick={() => { setSubs(null); void prepareAndReview({ ...base, kind: "acceptSubmission", body: { worker: s.workerAddress, submissionId: s.submissionId }, escrowMicroUsd: subs.escrowMicro ?? 0, feeCeilingMicroUsd: parseUsdToMicro(form.feeCeilUsd) ?? 10000 }); }}>Accept &amp; Pay Worker</Btn>
                  <Btn id={`cloak-tm-revision-${sid}`} sm disabled={busy || isRejected} onClick={() => { setSubs(null); void prepareAndReview({ ...base, kind: "requestRevision", body: { feedback: subs.note.trim() || "Please revise deliverable per checks." }, escrowMicroUsd: 0, feeCeilingMicroUsd: parseUsdToMicro(form.feeCeilUsd) ?? 5000 }); }}>Request Revision</Btn>
                  <Btn id={`cloak-tm-reject-${sid}`} sm disabled={busy || isRejected} onClick={() => { setSubs(null); void prepareAndReview({ ...base, kind: "rejectDelivery", body: { reason: subs.note.trim() || "Deliverable failed task checks." }, escrowMicroUsd: 0, feeCeilingMicroUsd: parseUsdToMicro(form.feeCeilUsd) ?? 5000 }); }}>Reject Delivery (Claim)</Btn>
                  <Btn id={`cloak-tm-reject-sub-${sid}`} sm disabled={busy || isRejected || !s.workerAddress} onClick={() => { setSubs(null); void prepareAndReview({ ...base, kind: "rejectSubmission", body: { worker: s.workerAddress, reason: subs.note.trim() || "Entry rejected." }, escrowMicroUsd: 0, feeCeilingMicroUsd: parseUsdToMicro(form.feeCeilUsd) ?? 5000 }); }}>Reject Entry (Bounty)</Btn>
                </div>
              </SubtlePanel>
            ); })}
            {subs.manifest && <SubtlePanel className="space-y-1.5"><Row><span className="font-semibold [overflow-wrap:anywhere]">Artifact Manifest ({subs.manifest.submissionId})</span><div className="flex flex-wrap gap-1.5">{subs.manifest.commitmentVerified && <StatusPill tone="green">Chain Commitment Verified ({subs.manifest.hashFunction ?? "keccak256"})</StatusPill>}<StatusPill tone={subs.manifest.allArtifactsHaveSha256 ? "green" : "amber"}>{subs.manifest.allArtifactsHaveSha256 ? "All SHA-256 Verified" : "Unverified Digest"}</StatusPill></div></Row>{subs.manifest.artifacts.map((a, i) => <Row key={a.key ?? i} cls="rounded border border-hairline bg-card px-2 py-1 text-[11.5px]"><span className="min-w-0 [overflow-wrap:anywhere]">{a.fileName ?? a.key ?? "artifact"}{a.sizeBytes != null ? ` (${formatBytes(a.sizeBytes)})` : ""}</span><StatusPill tone={a.hasSha256 ? "green" : "amber"}>{a.sha256 ? `sha256:${a.sha256.slice(0, 12)}…` : "Missing SHA-256"}</StatusPill></Row>)}</SubtlePanel>}
          </div>
        )}
      </Modal>

      <Modal open={legalModalOpen} title="Taskmarket Legal Consent" subtitle="Explicit human review required — Cloak never auto-accepts legal policies." onClose={() => !busy && setLegalModalOpen(false)}>
        <div data-testid="cloak-tm-legal-modal" className="space-y-3 text-[12.5px]">
          {error && <AlertBanner tone="err" title="Legal consent error">{error}</AlertBanner>}
          {legalStatus ? <>
            <SubtlePanel><KvList rows={[{ label: "Status", value: legalStatus.accepted ? "Accepted (matching receipt sealed)" : "Acceptance required" }, { label: "Bundle version", value: legalStatus.currentBundleVersion, mono: true, show: Boolean(legalStatus.currentBundleVersion) }, { label: "Digest", value: legalStatus.currentBundleDigest, mono: true, show: Boolean(legalStatus.currentBundleDigest) }]} /></SubtlePanel>
            {legalStatus.policies.length > 0 && <div className="space-y-1"><p className="font-semibold">Policies to review:</p>{legalStatus.policies.map((p) => isSafeHttpsUrl(p.url) ? <a key={p.key} href={p.url} target="_blank" rel="noreferrer" className="flex items-center justify-between gap-2 rounded border border-hairline bg-subtle px-2.5 py-1.5 text-[12px] hover:bg-hover"><span className="min-w-0 [overflow-wrap:anywhere]">{p.key}{p.version ? ` (${p.version})` : ""}</span><ExternalLink aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-sec" /></a> : <div key={p.key} className="rounded border border-hairline bg-subtle px-2.5 py-1.5 text-[12px] text-sec [overflow-wrap:anywhere]">{p.key}{p.version ? ` (${p.version})` : ""}{p.url ? ` — ${p.url}` : ""}</div>)}</div>}
            {!legalStatus.accepted && <label className="flex items-start gap-2 rounded border border-hairline bg-subtle p-2.5 text-[12px] cursor-pointer"><input type="checkbox" data-testid="cloak-tm-legal-confirm-check" checked={legalHumanChecked} onChange={(e) => setLegalHumanChecked(e.target.checked)} /><span>I have reviewed the Taskmarket Terms, Acceptable Use Policy, Risk Disclosure, and Privacy Notice and authorize signing acceptance with my Taskmarket vault wallet.</span></label>}
            <div className="flex justify-end gap-2"><Btn disabled={busy} onClick={() => setLegalModalOpen(false)}>Close</Btn>{!legalStatus.accepted && <Btn id="cloak-tm-legal-accept-submit" primary disabled={busy || !legalHumanChecked || !hasVaultKey} onClick={() => void handleAcceptLegal()}>Sign &amp; Accept Legal Bundle</Btn>}</div>
          </> : error ? <div className="flex justify-end gap-2"><Btn disabled={busy} onClick={() => setLegalModalOpen(false)}>Close</Btn><Btn primary disabled={busy} onClick={() => void openLegalReview()}>Retry</Btn></div> : <p className="text-sec">Loading current legal bundle…</p>}
        </div>
      </Modal>

      <Modal open={Boolean(recoveryCodeModal)} title="Save One-Time Account Recovery Code" subtitle="Taskmarket displays this recovery code ONLY ONCE. Save it offline before closing." onClose={() => { if (recoverySavedAck) setRecoveryCodeModal(null); }}>
        {recoveryCodeModal && (
          <div data-testid="cloak-tm-recovery-code-modal" className="space-y-3 text-[12.5px]">
            <AlertBanner tone="warn" title="One-time secret — cannot be recovered later"><p>Chain {recoveryCodeModal.chainId} withdrawal address set to <span className="font-mono-cloak [overflow-wrap:anywhere]">{recoveryCodeModal.address}</span>.</p></AlertBanner>
            <SubtlePanel className="flex items-center justify-between gap-2"><span className="min-w-0 font-mono-cloak text-[13px] font-bold break-all">{recoveryCodeModal.code}</span><Btn sm cls="inline-flex shrink-0 items-center gap-1" onClick={() => void copy(recoveryCodeModal.code, "one-time recovery code")}><Copy className="h-3.5 w-3.5 shrink-0" />Copy</Btn></SubtlePanel>
            <label className="flex items-center gap-2 text-[12px] cursor-pointer"><input type="checkbox" checked={recoverySavedAck} onChange={(e) => setRecoverySavedAck(e.target.checked)} /><span>I have safely stored this one-time recovery code.</span></label>
            <div className="flex justify-end"><Btn primary disabled={!recoverySavedAck} onClick={() => setRecoveryCodeModal(null)}>Done</Btn></div>
          </div>
        )}
      </Modal>

      <Modal open={Boolean(liveReviewOp)} title="Concrete Action Approval" subtitle={liveReviewOp?.approvalSummary} onClose={() => !busy && setReviewOp(null)}>
        {liveReviewOp && (
          <div className="space-y-3 text-[12.5px]">
            {error && <AlertBanner tone="err" title="Execution error">{error}</AlertBanner>}
            <AlertBanner tone={liveReviewOp.phase === "completed" ? "ok" : RECOVERABLE_PHASES.has(liveReviewOp.phase) ? "warn" : liveReviewOp.phase === "failed" ? "err" : "info"} icon={liveReviewOp.phase === "completed" || liveReviewOp.approvedByHuman ? <CheckCircle2 className="h-4 w-4" /> : <ShieldAlert className="h-4 w-4" />} title={`${liveReviewOp.exactEffect} (${liveReviewOp.phase})`}>
              <p>{liveReviewOp.userMessage || (reviewOpExecutable ? "Confirm the exact worker, escrow, fee ceiling, and frozen deliverable digest before dispatching." : "Operation has already moved past dispatch and cannot be re-executed.")}</p>
            </AlertBanner>
            <SubtlePanel><KvList rows={[{ label: "Worker", value: liveReviewOp.workerAddress ?? "—", mono: true }, { label: "Escrow / Fee / Max", value: `${(liveReviewOp.kind === "acceptSubmission" || liveReviewOp.kind === "acceptSubmissions") && liveReviewOp.escrowMicroUsd === 0 ? "Task escrow (amount unavailable)" : formatMicroUsd(liveReviewOp.escrowMicroUsd)} · ${formatMicroUsd(liveReviewOp.feeCeilingMicroUsd)} · ${formatMicroUsd(liveReviewOp.approvedMaxMicroUsd)}` }, { label: "Frozen SHA-256", value: liveReviewOp.approvedArtifactSha256 ?? (liveReviewOp.artifactId ? "Frozen on approval" : "N/A"), mono: true }, { label: "Idempotency key", value: liveReviewOp.idempotencyKey, mono: true }, { label: "Tx hash", value: liveReviewOp.paymentTxHash, mono: true, show: Boolean(liveReviewOp.paymentTxHash) }]} /></SubtlePanel>
            {needsOwnerGate && <SubtlePanel className="space-y-2"><Row><span className="text-[12px] font-semibold">Financial Owner Confirmation Gate</span><StatusPill tone={ownerGateSatisfied ? "green" : "amber"}>{ownerGateSatisfied ? "Confirmed" : "Required"}</StatusPill></Row><div className="flex flex-wrap items-center gap-2"><HoldToConfirmButton key={liveReviewOp.opId} testId="cloak-tm-hold-confirm" durationMs={800} disabled={ownerVerified} holdingLabel="Holding…" className="cloak-btn-secondary" onConfirm={() => setOwnerVerified(true)}>{ownerVerified ? "Owner Confirmed ✓" : "Hold to Confirm (0.8s)"}</HoldToConfirmButton>{inp("confirmText", 'Or type "CONFIRM"', "cloak-tm-confirm-input", "flex-1 text-[12px]")}</div></SubtlePanel>}
            <Row cls="text-[12px]"><span className="min-w-0 text-sec [overflow-wrap:anywhere]">Signer: {hasVaultKey ? <span className="font-mono-cloak text-ink [overflow-wrap:anywhere]">{walletAddr}</span> : "No vault wallet configured"}</span><StatusPill tone={hasVaultKey ? "green" : "amber"}>{hasVaultKey ? "Vault-Sealed Signer" : "Create Wallet First"}</StatusPill></Row>
            <div className="flex justify-end gap-2">
              <Btn disabled={busy} onClick={() => setReviewOp(null)}>Close</Btn>
              {liveReviewOp.phase === "prepared" && <Btn id="cloak-tm-approve-only" disabled={busy || !ownerGateSatisfied} onClick={() => void handleApproveExec(false)}><ShieldCheck aria-hidden="true" className="mr-1 inline h-3.5 w-3.5" />Approve Only</Btn>}
              {reviewOpExecutable && <Btn id="cloak-tm-approve-exec" primary disabled={busy || !ownerGateSatisfied || !hasVaultKey} onClick={() => void handleApproveExec(true)}>{liveReviewOp.phase === "approved" ? "Execute Now" : "Approve & Execute"}</Btn>}
              {RECOVERABLE_PHASES.has(liveReviewOp.phase) && <Btn primary disabled={busy} onClick={async () => { const r = await act<TaskmarketOperationDto>("retry_op", { opId: liveReviewOp.opId }, "Reconciled operation"); if (r) setReviewOp(r); }}>Resume / Reconcile</Btn>}
            </div>
          </div>
        )}
      </Modal>
    </div>
  );
}
