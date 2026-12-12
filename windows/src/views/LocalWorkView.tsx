import { useCallback, useEffect, useId, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { AlertTriangle, Briefcase, CheckCircle2, ChevronDown, ChevronRight, Copy, Cpu, Download, ExternalLink, FileCheck2, MessageSquare, RefreshCw, Scale, ShieldAlert, ShieldCheck, Sparkles, Wallet, XCircle } from "lucide-react";
import { cloakIpc, pickLocalFile, plural } from "../lib/ipc";
import { onSignal } from "../lib/rpc";
import { errText, formatBytes, formatCountdown, formatDateTime, shortMiddle } from "../lib/format";
import { useAsyncAction, useCopyText } from "../lib/hooks";
import { platformLabel } from "../lib/platform";
import { ArkhaiView } from "./ArkhaiView";
import type { LocalWorkTab } from "../lib/navigation";
import {
  formatCompactCount, formatCount, formatMicroUsd, formatSignedUsd, parseUsdToMicro,
  type AppStateSnapshot, type CloakBaseWalletDto, type DetectedCodingTool, type HarnessLaunchPlanDto, type Phase3RuntimeStatusDto, type TaskmarketActionPolicy,
  type TaskmarketActionQueueDto, type TaskmarketAdvisoryReviewDto, type TaskmarketCombinedLegalDocDto, type TaskmarketIsolatedWorkspaceDto, type TaskmarketLegalStatusDto,
  type TaskmarketModelRecommendationDto, type TaskmarketOpKind, type TaskmarketOpPhase,
  type TaskmarketOperationDto, type TaskmarketPlaybookEntryDto,
  type TaskmarketRichTaskDetailDto, type TaskmarketRichTaskSummaryDto, type TaskmarketSnapshotDto,
  type TaskmarketSubmissionListDto, type TaskmarketSubmissionManifestDto, type TaskmarketWalletBalanceDto,
  type TaskmarketCleanRoomAbstractResultDto, type TaskmarketCleanRoomDeabstractResultDto, type TaskmarketStagedApplyOutcomeDto,
  type TaskmarketQuarantinedReportDto, type TaskmarketDraftTaskResultDto,
  type TaskmarketLoraFlywheelPrepDto,
} from "../types/cloak";
import { HoldToConfirmButton, Modal, StatusPill } from "../components/Controls";
import { SendToPrivateModal } from "../components/SendToPrivateModal";
import { AlertBanner, CollapsiblePills, KvList, SectionCard, SubtlePanel, ToggleRow } from "../components/primitives";

type Tone = "green" | "amber" | "red" | "blue" | "neutral";
type GrantExpiryPreset = "24h" | "7d" | "30d" | "never" | "custom";
type TmSubTab = "earn" | "request" | "agents" | "settings";
type TaskList = { tasks: TaskmarketRichTaskSummaryDto[]; error?: string };
type Inspection = { taskId: string } | { link: string };
const CHAINS = [[8453, "Base Mainnet (8453 · Default)"], [4217, "Tempo Mainnet (4217 · OUSD MPP)"], [84532, "Base Sepolia (84532 · Testnet)"], [42431, "Tempo Moderato (42431 · Test MPP)"]] as const;
const CHAIN_NAME: Record<number, string> = { 8453: "Base Mainnet", 84532: "Base Sepolia", 4217: "Tempo", 42431: "Tempo Moderato" };
const TOUR_KEY = "cloak.taskmarket.tourCompleted.v1";
const MCP_AGENTS: ReadonlyArray<readonly [string, string]> = [["claude-code", "Claude Code"], ["codex", "Codex"], ["opencode", "OpenCode"], ["grok-build", "Cursor / Grok"], ["goose", "Goose"], ["zed", "Zed"], ["cline", "Cline"], ["continue", "Continue"], ["pi", "Pi"], ["prime-agent", "Prime Agent"], ["antigravity", "Antigravity"], ["hermes", "Hermes"]];
const ARTIFACT_ROLES = ["final", "attachment", "preview", "source"] as const;
const TERMS_PRESETS = ["standard", "fast", "flexible"] as const;
const GRANT_PRESETS: ReadonlyArray<readonly [GrantExpiryPreset, string]> = [["24h", "24h"], ["7d", "7d"], ["30d", "30d"], ["never", "Never"], ["custom", "Custom hrs"]];
const OUTCOME_TONE: Record<string, Tone> = { confirmed: "green", pending: "blue", uncertain: "amber", failed: "red", notStarted: "neutral", notApplicable: "neutral" };
const POLICY_TONE: Record<TaskmarketActionPolicy, Tone> = { allowed: "green", ask: "amber", ownerOnly: "blue", unsupported: "red" };
const FINANCIAL_OPS = new Set<TaskmarketOpKind>(["createTask", "claimTask", "submitWork", "acceptSubmission", "acceptSubmissions", "settleTask", "rejectDelivery", "rejectSubmission", "cancelTask", "refundExpired", "requesterTimeout", "rateTask", "setWithdrawalAddress", "withdraw"]);
const RECOVERABLE_PHASES = new Set<TaskmarketOpPhase>(["challengeRequested", "paymentSigned", "dispatched", "reconciling"]);
const CANCELABLE_PHASES = new Set<TaskmarketOpPhase>(["prepared", "approved", "failed", "challengeRequested"]);
const CHECK_LABELS: ReadonlyArray<readonly [string, string]> = [["nonEmptyText", "Non-empty UTF-8"], ["csvNormalized", "Normalized CSV"], ["jsonValid", "Valid JSON"], ["fileSizeBounds", "Size ≤ 10 MB"]];
const RECONCILE_MSG = "The payment may have completed. Cloak is checking this action before trying again.";
const INIT_FORM = {
  cliPath: "", cliWalletDir: "", torPort: "", feeCapUsd: "0.50", grantHours: "24", grantCategories: "data-cleaning, json-extraction, csv-normalization, text-summary", pinAddr: "", withdrawUsd: "1.00", importKey: "", browseQuery: "",
  postDesc: "", escrowUsd: "0.25", feeCeilUsd: "0.05", postHours: "24", postTags: "data-cleaning, csv-normalization", reviewTask: "",
  artTaskId: "", artPath: "", artMime: "text/csv", confirmText: "", disclosureRule: "",
  pbTask: "", pbCat: "coding", pbModel: "inkling-mini-ora-2.6bpw", pbAdapter: "", pbReward: "2.00", pbBonus: "0.00", pbCloud: "0.00", pbFees: "0.05", pbRating: "90", pbSecs: "300", pbNotes: "",
};
type FormKey = keyof typeof INIT_FORM;
type LabeledFieldSpec = readonly [FormKey, string, string, string?, string?];
const CAP_LIST = [["Browse", "browse"], ["Prepare", "prepare"], ["Claim", "claim"], ["Submit", "submit"], ["Fund", "fund"], ["Accept", "accept"], ["Reject", "reject"], ["Release", "release"], ["Withdraw", "withdraw"], ["Stake", "stake"], ["Paid bids", "paidBid"]] as const;
const POST_FIELDS: readonly LabeledFieldSpec[] = [["escrowUsd", "Reward (USD)", "0.25", "cloak-tm-post-reward"], ["postHours", "Duration (hrs)", "24", "cloak-tm-post-hours"], ["feeCeilUsd", "Fee cap (USD)", "0.05"]];
const PB_GRID: readonly LabeledFieldSpec[] = [
  ["pbTask", "Task ID", "e.g. TM-101", "cloak-tm-pb-task"], ["pbCat", "Category", "coding", "cloak-tm-pb-cat"],
  ["pbModel", "Model ID", "model-id", "cloak-tm-pb-model"], ["pbAdapter", "LoRA adapter", "optional"],
  ["pbReward", "Net reward ($)", "2.00"], ["pbBonus", "Bonus ($)", "0.00"], ["pbCloud", "Cloud spend ($)", "0.00"], ["pbFees", "Fees ($)", "0.05"],
];
const PB_ROW: readonly LabeledFieldSpec[] = [["pbRating", "Rating (0-100)", "90", undefined, "w-24"], ["pbSecs", "Compute (s)", "300", undefined, "w-24"], ["pbNotes", "Winning / post-mortem notes", "Auto-scrubbed of secrets", undefined, "min-w-[180px] flex-1"]];

const isTempoChain = (chainId: number | undefined) => chainId === 4217 || chainId === 42431;
const safeHttpsUrl = (raw: string | null | undefined): string | null => {
  if (!raw) return null;
  try { const u = new URL(raw.trim()); return u.protocol === "https:" && u.hostname ? u.toString() : null; } catch { return null; }
};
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
const fmtReviewWin = (secs: number | null | undefined): string | null => (secs == null || secs <= 0 ? null : secs < 3600 ? `${Math.max(1, Math.round(secs / 60))}m` : `${Math.round(secs / 3600)}h`);
const fmtCheckSummary = (c: Record<string, unknown>): string => {
  const k = String(c.kind ?? "check");
  if (k === "nonEmptyText") return "Non-empty UTF-8 text";
  if (k === "jsonValid") return "Valid JSON document";
  if (k === "jsonRequiredKeys") return `JSON required keys: ${Array.isArray(c.keys) ? c.keys.join(", ") : "—"}`;
  if (k === "csvNormalized") return `Normalized CSV${Array.isArray(c.expectedHeaders) && c.expectedHeaders.length ? ` (${c.expectedHeaders.join(", ")})` : ""}${c.minRows ? ` · min ${c.minRows} rows` : ""}`;
  if (k === "fileSizeBounds") return `File size: ${formatCount(Number(c.minBytes ?? 0))} – ${formatCount(Number(c.maxBytes ?? 0))} B`;
  if (k === "commandCheck") return `Command check (blocked — no host shell): ${String(c.command ?? "")}`;
  return `${k}: ${JSON.stringify(c)}`;
};
const inferGrantPreset = (expiresAt: string | null): { preset: GrantExpiryPreset; hours: string } => {
  if (!expiresAt) return { preset: "never", hours: "24" };
  const ms = Date.parse(expiresAt) - Date.now();
  if (!Number.isFinite(ms) || ms <= 0) return { preset: "custom", hours: "24" };
  const h = Math.max(1, Math.round(ms / 3_600_000));
  if (Math.abs(h - 24) <= 1) return { preset: "24h", hours: "24" };
  if (Math.abs(h - 168) <= 2) return { preset: "7d", hours: "168" };
  if (Math.abs(h - 720) <= 6) return { preset: "30d", hours: "720" };
  return { preset: "custom", hours: String(h) };
};
const computeGrantExpiryIso = (preset: GrantExpiryPreset, customHours: string): string | null => {
  if (preset === "never") return null;
  const hrs = preset === "24h" ? 24 : preset === "7d" ? 168 : preset === "30d" ? 720 : Number(customHours.trim());
  return Number.isFinite(hrs) && hrs > 0 ? new Date(Date.now() + Math.min(hrs, 87_600) * 3_600_000).toISOString() : null;
};
const fmtIsoShort = (iso: string | null | undefined) => {
  if (!iso) return "No expiry";
  const d = new Date(iso);
  return Number.isNaN(d.getTime()) ? iso : d.toLocaleString("en-US", { month: "short", day: "numeric", year: "numeric", hour: "2-digit", minute: "2-digit" });
};
const extractRecoveryCode = (resp: unknown): string | null => { if (!resp || typeof resp !== "object") return null; const r = resp as Record<string, unknown>, c = r.accountRecoveryCode ?? r.recoveryCode; return typeof c === "string" && c.trim().length > 0 ? c.trim() : null; };
const isOsManagedBacking = (ws: TaskmarketSnapshotDto["walletStatus"]): boolean => {
  if (!ws) return false;
  if (typeof ws.secretBackingOsManaged === "boolean") return ws.secretBackingOsManaged;
  return ws.secretBacking === "Windows DPAPI" || ws.secretBacking === "Linux Secret Service" || ws.secretBacking === "macOS Keychain";
};

const Row = ({ cls = "", children }: { cls?: string; children: ReactNode }) => <div className={`flex flex-wrap items-center justify-between gap-2 ${cls}`}>{children}</div>;
const Btn = ({ id, primary, sm, disabled, title, ariaLabel, cls = "", onClick, children }: { id?: string; primary?: boolean; sm?: boolean; disabled?: boolean; title?: string; ariaLabel?: string; cls?: string; onClick: () => void; children: ReactNode }) => (
  <button type="button" dir="auto" data-testid={id} disabled={disabled} title={title} aria-label={ariaLabel} onClick={onClick} className={`${primary ? "cloak-btn-primary" : "cloak-btn-secondary"} ${sm ? "py-1 text-[11.5px]" : ""} ${cls}`}>{children}</button>
);
const OutcomePills = ({ op, actionLabel = "Action", showVerified = false }: { op: TaskmarketOperationDto; actionLabel?: string; showVerified?: boolean }) => (
  <div className="flex flex-wrap gap-1.5">
    {([["Payment", op.paymentOutcome], [actionLabel, op.taskActionOutcome], ["Indexing", op.indexingOutcome], ["Refund", op.refundOutcome]] as const).map(([l, v]) => <StatusPill key={l} tone={OUTCOME_TONE[v] ?? "neutral"}>{l}: {v}</StatusPill>)}
    {op.financialCertainty && op.financialCertainty !== "noneSent" && <StatusPill tone={op.financialCertainty === "confirmed" || op.financialCertainty === "refunded" ? "green" : "amber"}>Certainty: {op.financialCertainty}</StatusPill>}
    {op.errorClass && <StatusPill tone="red">{op.errorClass}</StatusPill>}
    {showVerified && op.biometricVerified && <StatusPill tone="green">Owner verified</StatusPill>}
  </div>
);
const EmptyOr = ({ empty, text, children }: { empty: boolean; text: string; children: ReactNode }) => (empty ? <p dir="auto" className="text-[12px] text-sec">{text}</p> : <>{children}</>);
const LoadMoreBar = ({ shown, total, onMore }: { shown: number; total: number; onMore: () => void }) => (
  total > shown ? <div className="pt-1 text-center"><Btn onClick={onMore} cls="text-[12px]">Show {formatCount(Math.min(50, total - shown))} more ({formatCount(total - shown)} remaining)</Btn></div> : null
);
const LabeledInput = ({ label, value, placeholder, testId, cls = "", type = "text", onChange }: { label: string; value: string; placeholder: string; testId?: string; cls?: string; type?: string; onChange: (v: string) => void }) => {
  const id = useId();
  return (
    <label htmlFor={id} className={`flex min-w-0 flex-col gap-1 text-[11.5px] ${cls}`}>
      <span dir="auto" className="font-medium text-sec whitespace-normal break-words leading-snug">{label}</span>
      <input id={id} type={type} data-testid={testId} className="cloak-input w-full text-[12px]" placeholder={placeholder} value={value} onChange={(e) => onChange(e.target.value)} />
    </label>
  );
};

export function LocalWorkView({ state, phase3Status, requestedTab, setTab, chatAvailable, onOpenGeneral, onOpenFunds, onOpenInChat, onStartTor, onAnnounce }: {
  state: AppStateSnapshot; phase3Status: Phase3RuntimeStatusDto | null; requestedTab?: { tab: LocalWorkTab; seq: number } | null;
  setTab: (tab: LocalWorkTab) => void; chatAvailable: boolean;
  onOpenGeneral: () => void; onOpenFunds: () => void; onOpenInChat: (promptSeed: string) => void; onStartTor: () => void; onAnnounce: (msg: string) => void;
}) {
  const tab = requestedTab?.tab ?? "taskmarket";
  const [subTab, setSubTab] = useState<TmSubTab>("earn");
  const [showAdvanced, setShowAdvanced] = useState(false);
  const [showRecordOutcome, setShowRecordOutcome] = useState(false);
  const runner = useAsyncAction(async (fn: () => Promise<unknown>) => fn()), { busy, error, setError } = runner, run = <T,>(fn: () => Promise<T>) => runner.run(fn) as Promise<T | undefined>;
  const { copy } = useCopyText(onAnnounce);

  const [snap, setSnap] = useState<TaskmarketSnapshotDto | null>(null), [form, setForm] = useState(INIT_FORM);
  const [postMode, setPostMode] = useState<"claim" | "bounty">("claim"), [postTermsPreset, setPostTermsPreset] = useState<(typeof TERMS_PRESETS)[number]>("standard");
  const [grantPreset, setGrantPreset] = useState<GrantExpiryPreset>("24h"), [maxCommitDraft, setMaxCommitDraft] = useState(1);
  const [artRole, setArtRole] = useState<(typeof ARTIFACT_ROLES)[number]>("final");
  const [showImport, setShowImport] = useState(false), [pinStatus, setPinStatus] = useState<string | null>(null), [pbAccepted, setPbAccepted] = useState(true);
  const [artChecks, setArtChecks] = useState<Record<string, boolean>>({ nonEmptyText: true, csvNormalized: true, jsonValid: false, fileSizeBounds: true });
  const [scrubMetadata, setScrubMetadata] = useState(true);
  const [advisoryReview, setAdvisoryReview] = useState<TaskmarketAdvisoryReviewDto | null>(null);
  const [advisoryBusy, setAdvisoryBusy] = useState(false);
  const [balance, setBalance] = useState<TaskmarketWalletBalanceDto | null>(null), [balLoading, setBalLoading] = useState(false);
  const [filter, setFilter] = useState<{ mode: string; q: string } | null>(null);
  const [earnRefresh, setEarnRefresh] = useState(0);
  const [live, setLive] = useState<TaskList | null>(null), [highlights, setHighlights] = useState<TaskList | null>(null);
  const [highlightRetry, setHighlightRetry] = useState(0);
  const [taskRecs, setTaskRecs] = useState<Record<string, TaskmarketModelRecommendationDto>>({});
  const [inspection, setInspection] = useState<Inspection | null>(null), [briefError, setBriefError] = useState("");
  const [brief, setBrief] = useState<{ task: TaskmarketRichTaskDetailDto; rec: TaskmarketModelRecommendationDto | null; matches: TaskmarketPlaybookEntryDto[] } | null>(null);
  const [subs, setSubs] = useState<{ taskId: string; escrowMicro: number | null; list: TaskmarketSubmissionListDto | null; manifest: TaskmarketSubmissionManifestDto | null; quarantined?: TaskmarketQuarantinedReportDto | null; deabstract?: TaskmarketCleanRoomDeabstractResultDto | null; reintegration?: TaskmarketStagedApplyOutcomeDto | null; projectRoot?: string; note: string } | null>(null);
  const [showCleanRoom, setShowCleanRoom] = useState(false), [crAliasText, setCrAliasText] = useState(""), [crStripComments, setCrStripComments] = useState(true), [crOriginalBackup, setCrOriginalBackup] = useState<string | null>(null), [crResult, setCrResult] = useState<TaskmarketCleanRoomAbstractResultDto | null>(null);
  const [loraPrep, setLoraPrep] = useState<TaskmarketLoraFlywheelPrepDto | null>(null), [showPromoteLora, setShowPromoteLora] = useState(false), [showAddDeadEnd, setShowAddDeadEnd] = useState(false);
  const [proCat, setProCat] = useState(""), [proBase, setProBase] = useState(""), [proAdp, setProAdp] = useState(""), [proBasePass, setProBasePass] = useState("70"), [proAdpPass, setProAdpPass] = useState("88"), [proBaseTps, setProBaseTps] = useState("25"), [proAdpTps, setProAdpTps] = useState("24"), [proNote, setProNote] = useState<string | null>(null);
  const [deScope, setDeScope] = useState(""), [deTitle, setDeTitle] = useState(""), [deApproach, setDeApproach] = useState(""), [deSymptom, setDeSymptom] = useState(""), [deRule, setDeRule] = useState(""), [deTags, setDeTags] = useState("");
  const [showHoldouts, setShowHoldouts] = useState(false), [holdoutThreshold, setHoldoutThreshold] = useState("100");
  const [holdoutKind, setHoldoutKind] = useState<"jsonPointerEquals" | "jsonNumericRange" | "csvCellEquals" | "regexMatch" | "containsText" | "exactSha256">("jsonPointerEquals");
  const [holdoutLabel, setHoldoutLabel] = useState(""), [holdoutTarget, setHoldoutTarget] = useState("/metrics/score"), [holdoutExpected, setHoldoutExpected] = useState(""), [holdoutMax, setHoldoutMax] = useState(""), [holdoutGlob, setHoldoutGlob] = useState("");
  const [holdoutItems, setHoldoutItems] = useState<Array<{ id: string; label: string; kind: string; target: string; expected: string; maxVal: string; fileGlob: string }>>([]);
  const [reviewOp, setReviewOp] = useState<TaskmarketOperationDto | null>(null), [ownerVerified, setOwnerVerified] = useState(false), [overlapAck, setOverlapAck] = useState(false);
  const [legalModalOpen, setLegalModalOpen] = useState(false), [legalStatus, setLegalStatus] = useState<TaskmarketLegalStatusDto | null>(null), [legalDoc, setLegalDoc] = useState<TaskmarketCombinedLegalDocDto | null>(null), [legalSec, setLegalSec] = useState("__all__"), [legalHumanChecked, setLegalHumanChecked] = useState(false);
  const [cloakWallets, setCloakWallets] = useState<CloakBaseWalletDto[]>([]), [tourOpen, setTourOpen] = useState(false), [tourStep, setTourStep] = useState(0);
  const [sendPrivSource, setSendPrivSource] = useState<"taskmarket" | "darkbloom" | null>(null), [wiringAgent, setWiringAgent] = useState<string | null>(null), [wiredAgents, setWiredAgents] = useState<Record<string, string>>({});
  const [detectedTools, setDetectedTools] = useState<DetectedCodingTool[]>([]);
  const [recoveryCodeModal, setRecoveryCodeModal] = useState<{ chainId: number; code: string; address: string } | null>(null), [recoverySavedAck, setRecoverySavedAck] = useState(false);
  const [actionQueue, setActionQueue] = useState<TaskmarketActionQueueDto | null>(null), [lastExport, setLastExport] = useState<{ outputPath: string; exportedCount: number } | null>(null);
  const [showAllInterrupted, setShowAllInterrupted] = useState(false);
  const [taskLimit, setTaskLimit] = useState(50), [artLimit, setArtLimit] = useState(50), [lbLimit, setLbLimit] = useState(50), [opLimit, setOpLimit] = useState(50), [aqLimit, setAqLimit] = useState(50), [evLimit, setEvLimit] = useState(50), [subLimit, setSubLimit] = useState(50);

  const dirtyRef = useRef(new Set<FormKey | "grantPreset" | "maxCommit">()), lastChainRef = useRef<number | null>(null);
  const balSeqRef = useRef(0), snapshotSeq = useRef(0), subsSeqRef = useRef(0);
  const setF = (patch: Partial<typeof INIT_FORM>) => { (Object.keys(patch) as FormKey[]).forEach((k) => dirtyRef.current.add(k)); setForm((p) => ({ ...p, ...patch })); };
  const clearDirty = (...keys: Array<FormKey | "grantPreset" | "maxCommit">) => keys.forEach((k) => dirtyRef.current.delete(k));
  const inp = (k: FormKey, ph: string, id?: string, cls = "", type = "text", ariaLabel?: string) => (
    <input key={k} type={type} data-testid={id} aria-label={ariaLabel ?? ph} className={`cloak-input ${cls}`} placeholder={ph} value={form[k]} onChange={(e) => setF({ [k]: e.target.value })} />
  );

  const syncSnap = useCallback((s: TaskmarketSnapshotDto) => {
    snapshotSeq.current += 1;
    setSnap(s);
    const chainChanged = lastChainRef.current !== null && lastChainRef.current !== s.config.chainId;
    lastChainRef.current = s.config.chainId;
    if (chainChanged) dirtyRef.current.delete("pinAddr");
    const pin = s.config.withdrawalPins[String(s.config.chainId)], inferred = inferGrantPreset(s.config.grant.expiresAt);
    if (!dirtyRef.current.has("grantPreset")) setGrantPreset(inferred.preset);
    if (!dirtyRef.current.has("maxCommit")) setMaxCommitDraft(Math.max(1, Math.min(5, s.config.grant.maxActiveCommitments || 1)));
    const incoming: Partial<Record<FormKey, string>> = {
      cliPath: s.config.bundledCliPath ?? "", cliWalletDir: s.config.bundledCliWalletDir ?? "",
      torPort: s.config.torSocksPort ? String(s.config.torSocksPort) : "",
      feeCapUsd: (s.config.grant.rollingFeeAllowanceMicroUsd / 1_000_000).toFixed(2),
      grantHours: inferred.hours,
      grantCategories: (s.config.grant.allowedCategories ?? ["data-cleaning", "json-extraction", "csv-normalization", "text-summary"]).join(", "),
      pinAddr: pin ? pin.pinnedAddress : "",
      disclosureRule: s.config.disclosureReviewRule ?? "",
    };
    setForm((p) => {
      const next = { ...p }; let changed = false;
      for (const [k, v] of Object.entries(incoming) as Array<[FormKey, string]>) {
        if (!dirtyRef.current.has(k) && p[k] !== v) { next[k] = v; changed = true; }
      }
      return changed ? next : p;
    });
  }, []);
  const refresh = useCallback(async (reloadEarn = false) => {
    const seq = ++snapshotSeq.current;
    try {
      const next = await cloakIpc.taskmarketAction<TaskmarketSnapshotDto>("snapshot");
      if (seq === snapshotSeq.current) {
        syncSnap(next); setError(null);
        if (reloadEarn) setEarnRefresh((n) => n + 1);
      }
    } catch (e) { if (seq === snapshotSeq.current) setError(errText(e)); }
  }, [syncSnap, setError]);
  const refreshBalance = useCallback(async (addr?: string | null, chainId?: number) => {
    const seq = ++balSeqRef.current;
    if (!addr) { setBalLoading(false); return setBalance(null); }
    setBalLoading(true);
    try { const next = await cloakIpc.taskmarketAction<TaskmarketWalletBalanceDto>("wallet_balance", { chainId, walletAddress: addr }); if (balSeqRef.current === seq) setBalance(next); }
    catch (e) { if (balSeqRef.current === seq) setBalance({ chainId: chainId ?? 8453, walletAddress: addr, nativeSymbol: "ETH", nativeWei: "0", stableSymbol: isTempoChain(chainId) ? "OUSD" : "USDC", stableMicroUsd: 0, rpcError: errText(e) }); }
    finally { if (balSeqRef.current === seq) setBalLoading(false); }
  }, []);

  useEffect(() => { if (tab === "taskmarket") { void refresh(); void cloakIpc.taskmarketAction<{ wallets: CloakBaseWalletDto[] }>("cloak_base_wallets", {}).then((r) => setCloakWallets(r.wallets ?? []), () => {}); void cloakIpc.detectCodingTools().then(setDetectedTools, () => {}); } }, [tab, state.securityProfile, phase3Status?.torState, refresh]);
  useEffect(() => {
    if (tab !== "taskmarket" || !snap || snap.walletStatus?.keyStoredInVault) return;
    if (typeof localStorage !== "undefined" && localStorage.getItem(TOUR_KEY) !== "1") { setTourOpen(true); void cloakIpc.taskmarketAction<TaskmarketCombinedLegalDocDto>("legal_documents", {}).then(setLegalDoc, () => {}); }
  }, [tab, snap]);
  const cfg = snap?.config, gate = snap?.networkGate, caps = snap?.capabilities, ws = snap?.walletStatus;
  const hasVaultKey = Boolean(ws?.keyStoredInVault), osManagedVault = isOsManagedBacking(ws), walletAddr = ws?.walletAddress ?? cfg?.wallet.walletAddress ?? null;
  const chainId = cfg?.chainId;
  const canRead = tab === "taskmarket" && subTab === "earn" && state.securityProfile === "privateCloud" && gate?.allowed;
  useEffect(() => { setActionQueue(null); setPinStatus(null); }, [chainId, state.securityProfile, walletAddr]);
  useEffect(() => { const addr = snap?.walletStatus?.walletAddress ?? snap?.config.wallet.walletAddress; if (tab === "taskmarket" && snap?.networkGate.allowed && addr) void refreshBalance(addr, snap.config.chainId); }, [tab, snap?.networkGate.allowed, snap?.walletStatus?.walletAddress, snap?.config.wallet.walletAddress, snap?.config.chainId, refreshBalance]);
  useEffect(() => { setOwnerVerified(false); setOverlapAck(false); setAdvisoryReview(null); setForm((p) => ({ ...p, confirmText: "" })); }, [reviewOp?.opId]);
  useEffect(() => {
    let active = true; let unlisten: (() => void) | null = null;
    void onSignal("taskmarket-proposal", () => { if (!active) return; void refresh(); onAnnounce("Agent proposed a Taskmarket action awaiting your approval"); }).then((u) => { if (active) unlisten = u; else u(); });
    return () => { active = false; unlisten?.(); };
  }, [refresh, onAnnounce]);
  useEffect(() => {
    const onPresetReset = () => {
      subsSeqRef.current += 1; dirtyRef.current.clear();
      setFilter(null); setInspection(null); setActionQueue(null); setPinStatus(null); setBrief(null); setSubs(null); setReviewOp(null); setLastExport(null); setShowAllInterrupted(false);
      setTaskLimit(50); setArtLimit(50); setLbLimit(50); setOpLimit(50); setAqLimit(50); setEvLimit(50); setSubLimit(50);
    };
    window.addEventListener("cloak-break-ui-preset-changed", onPresetReset);
    return () => window.removeEventListener("cloak-break-ui-preset-changed", onPresetReset);
  }, []);

  const act = <T,>(action: string, params: Record<string, unknown> = {}, notice?: string) => run(async () => {
    const res = await cloakIpc.taskmarketAction<T>(action, params);
    if (action === "update_config" || action === "update_grant" || action === "reset_corrupt_spend_ledger") syncSnap(res as TaskmarketSnapshotDto); else await refresh();
    if (notice) onAnnounce(notice); return res;
  });
  const prepareAndReview = async (params: Record<string, unknown>, notice?: string) => { const op = await act<TaskmarketOperationDto>("prepare_op", params, notice); if (op) setReviewOp(op); };
  // Clear old rows before paint. The bridge can finish after a network or query change.
  useLayoutEffect(() => {
    setHighlights(null);
    if (!canRead) return;
    let current = true;
    void cloakIpc.taskmarketAction<TaskList>("highlighted_tasks").then(
      (result) => { if (current) setHighlights(result); },
      (e) => { if (current) setHighlights({ tasks: [], error: errText(e) }); },
    );
    return () => { current = false; };
  }, [canRead, chainId, walletAddr, earnRefresh, highlightRetry]);

  const browseEnabled = canRead && (cfg?.enabled || filter !== null);
  const submittedQuery = filter?.q ?? "";
  const tasks = live?.tasks ?? [];
  useLayoutEffect(() => {
    setLive(null); setTaskRecs({}); setTaskLimit(50);
    if (!browseEnabled) return;
    let current = true;
    const request = { chainId, status: "open", mode: filter?.mode || undefined, q: filter?.q || undefined, limit: 50 };
    void cloakIpc.taskmarketAction<TaskList>("browse_tasks", { filter: request }).then(async (result) => {
      if (!current) return;
      const rows = result.tasks.filter((t) => (t.chainId == null || t.chainId === chainId)
        && (t.status == null || t.status === "open") && (!filter?.mode || t.mode === filter.mode));
      setLive({ tasks: rows, error: result.error });
      const recs = await Promise.all(rows.slice(0, 12).map(async (t) => {
        try { return [t.id, await cloakIpc.taskmarketAction<TaskmarketModelRecommendationDto>("recommend_model", { rawTask: { ...t, description: t.descriptionPreview } })] as const; }
        catch { return null; }
      }));
      if (current) setTaskRecs(Object.fromEntries(recs.filter((x) => x !== null)));
    }, (e) => { if (current) setLive({ tasks: [], error: errText(e) }); });
    return () => { current = false; };
  }, [browseEnabled, chainId, walletAddr, filter, earnRefresh]);

  const closeBrief = () => { setInspection(null); setBrief(null); setBriefError(""); };
  const browse = (mode: string, q: string) => {
    closeBrief();
    setFilter({ mode, q });
  };
  const searchTasks = () => {
    const q = form.browseQuery.trim();
    if (q.includes("/tasks/")) {
      setTaskLimit(50);
      setInspection({ link: q });
    } else browse(filter?.mode ?? "", q);
  };
  // Never replay an old task ID against a newly selected network.
  useLayoutEffect(() => { setInspection(null); }, [canRead, chainId, walletAddr]);
  useLayoutEffect(() => {
    setBrief(null); setBriefError("");
    if (!canRead || !inspection) return;
    let current = true;
    setError(null);
    const action = "link" in inspection ? "get_task_link" : "get_task";
    void cloakIpc.taskmarketAction<TaskmarketRichTaskDetailDto>(action, inspection).then(async (task) => {
      if (!current) return;
      if (task?.id) {
        if ("link" in inspection) {
          setForm((p) => p.browseQuery.trim() === inspection.link ? { ...p, browseQuery: submittedQuery } : p);
        }
        setBrief({ task, rec: null, matches: [] });
        const [rec, mp] = await Promise.all([
          cloakIpc.taskmarketAction<TaskmarketModelRecommendationDto>("recommend_model", { task }).catch(() => null),
          cloakIpc.taskmarketAction<{ matches: TaskmarketPlaybookEntryDto[] }>("match_playbook", { category: task.category ?? "docs-writing", tags: task.tags, limit: 3 }).catch(() => ({ matches: [] })),
        ]);
        if (current) setBrief({ task, rec, matches: mp.matches ?? [] });
      } else setBriefError("No task was found.");
    }, (e) => { if (current) setBriefError(errText(e)); });
    return () => { current = false; };
  }, [canRead, inspection, submittedQuery, setError]);
  const registerBudgetIfReward = (task: TaskmarketRichTaskSummaryDto | TaskmarketRichTaskDetailDto, harnessId: string) => {
    if (task.netRewardMicroUsd > 0) void cloakIpc.taskmarketAction("register_margin_budget", { taskId: task.id, rewardMicroUsd: task.netRewardMicroUsd, harnessId }).catch(() => {});
  };
  const handleWorkInChat = async (task: TaskmarketRichTaskSummaryDto | TaskmarketRichTaskDetailDto) => {
    const ws = await act<TaskmarketIsolatedWorkspaceDto>("create_isolated_workspace", "description" in task ? { task } : { rawTask: { ...task, description: task.descriptionPreview } });
    if (ws) { registerBudgetIfReward(task, "cloak-chat"); closeBrief(); onAnnounce(`Isolated workspace ready: ${ws.workspacePath}`); onOpenInChat(ws.promptSeed); }
  };
  const handleLaunchInAgent = async (tool: DetectedCodingTool, task: TaskmarketRichTaskSummaryDto | TaskmarketRichTaskDetailDto) => {
    const ws = await act<TaskmarketIsolatedWorkspaceDto>("create_isolated_workspace", "description" in task ? { task } : { rawTask: { ...task, description: task.descriptionPreview } });
    if (!ws) return;
    registerBudgetIfReward(task, tool.id);
    const plan = await run(() => cloakIpc.taskmarketAction<HarnessLaunchPlanDto>("build_harness_launch_plan", { toolId: tool.id, toolName: tool.name, toolPath: tool.path, workspacePath: ws.workspacePath, promptSeed: ws.promptSeed, taskId: ws.taskId }));
    if (plan) { closeBrief(); await copy(plan.shellCommand, `${tool.name} launch command (isolated workspace + CLOAK_TASK_ID)`); }
  };
  const handleStage = () => {
    if (!form.artTaskId.trim()) return setError("Enter a Task ID before staging an artifact.");
    if (!form.artPath.trim()) return setError("Pick or enter a local file path first.");
    const checks: unknown[] = [...(artChecks.nonEmptyText ? [{ kind: "nonEmptyText" }] : []), ...(artChecks.csvNormalized ? [{ kind: "csvNormalized", expectedHeaders: [], minRows: 1, maxRows: null }] : []), ...(artChecks.jsonValid ? [{ kind: "jsonValid" }] : []), ...(artChecks.fileSizeBounds ? [{ kind: "fileSizeBounds", minBytes: 1, maxBytes: 10_485_760 }] : [])];
    return act("stage_and_check_artifact", { taskId: form.artTaskId.trim(), sourcePath: form.artPath.trim(), fileName: form.artPath.split(/[\\/]/).pop() || "artifact.txt", mimeType: form.artMime, role: artRole, checks, scrubMetadata }, "Artifact staged and checked locally");
  };
  const handleRunAdvisoryReview = async (op: TaskmarketOperationDto) => {
    let draftText = op.exactEffect;
    if (op.kind === "createTask" && op.requestBodyJson) {
      try { const j = JSON.parse(op.requestBodyJson) as { description?: string }; if (typeof j.description === "string" && j.description.trim()) draftText = j.description; } catch { /* ignore */ }
    }
    setAdvisoryBusy(true); setError(null);
    try {
      const res = await cloakIpc.taskmarketAction<TaskmarketAdvisoryReviewDto>("run_local_disclosure_review", { draftText, userRule: form.disclosureRule.trim() || undefined });
      setAdvisoryReview(res);
    } catch (e) { setError(errText(e)); } finally { setAdvisoryBusy(false); }
  };
  const handleImportWallet = async () => { const raw = form.importKey.trim(); if (!raw) return setError("Enter a private key hex string to import into the vault."); setF({ importKey: "" }); setShowImport(false); await act("import_wallet", { privateKeyHex: raw }, "Dedicated wallet imported & sealed in vault"); };
  const openLegalReview = async () => { setError(null); setLegalStatus(null); setLegalDoc(null); setLegalSec("__all__"); setLegalHumanChecked(false); setLegalModalOpen(true); const [st, doc] = await Promise.all([act<TaskmarketLegalStatusDto>("legal_status", {}), cloakIpc.taskmarketAction<TaskmarketCombinedLegalDocDto>("legal_documents", {}).catch(() => null)]); if (st) setLegalStatus(st); if (doc) setLegalDoc(doc); };
  const handleAcceptLegal = async () => { if (legalStatus?.acceptanceAvailable === false && legalStatus?.enforcementEnabled === false) { setLegalModalOpen(false); return; } if (!legalHumanChecked) return; const res = await act<TaskmarketLegalStatusDto>("legal_accept", { confirmedByHuman: true }, "Accepted Taskmarket legal terms & sealed receipt"); if (res) { setLegalStatus(res); setLegalModalOpen(false); } };
  const finishTour = () => { if (typeof localStorage !== "undefined") localStorage.setItem(TOUR_KEY, "1"); setTourOpen(false); };
  const handleWireAgentMcp = async (toolId: string, label: string) => {
    setWiringAgent(toolId); setError(null);
    try {
      const r = await cloakIpc.taskmarketAction<{ configPath: string }>("wire_agent_mcp", { toolId });
      setWiredAgents((p) => ({ ...p, [toolId]: r.configPath })); onAnnounce(`Connected ${label} to Taskmarket MCP (${r.configPath})`);
    } catch (e) { setError(errText(e)); } finally { setWiringAgent(null); }
  };
  // Provider changes can leave Work mounted, including its review drawer.
  useEffect(() => {
    subsSeqRef.current += 1;
    setSubs(null);
  }, [tab, chainId, state.securityProfile, gate?.allowed]);
  const openSubmissions = (taskId: string, escrowMicro?: number) => {
    const tid = taskId.trim(); if (!tid) return setError("Enter a task ID to review submissions.");
    const seq = ++subsSeqRef.current, known = escrowMicro ?? tasks.find((t) => t.id === tid)?.rewardMicroUsd ?? null;
    setError(null); setSubLimit(50); setSubs({ taskId: tid, escrowMicro: known, list: null, manifest: null, note: "" });
    return run(async () => {
      const [list, detail] = await Promise.all([cloakIpc.taskmarketAction<TaskmarketSubmissionListDto>("list_submissions", { taskId: tid }), known === null ? cloakIpc.taskmarketAction<TaskmarketRichTaskDetailDto>("get_task", { taskId: tid }).catch(() => null) : Promise.resolve(null)]);
      if (subsSeqRef.current !== seq) return;
      if (list.taskId !== tid) throw new Error("The submission list belongs to another task. Refresh to retry.");
      const firstId = list.submissions[0]?.submissionId, resolvedEscrow = known ?? detail?.rewardMicroUsd ?? null;
      setSubs((p) => p && { ...p, escrowMicro: resolvedEscrow, list });
      if (firstId) await inspectManifest(tid, firstId, seq);
    });
  };
  const inspectManifest = async (taskId: string, submissionId: string, seq: number) => {
    const manifest = await cloakIpc.taskmarketAction<TaskmarketSubmissionManifestDto>("get_submission_manifest", { taskId, submissionId });
    if (seq !== subsSeqRef.current) return;
    if (manifest.taskId !== taskId || manifest.submissionId !== submissionId) throw new Error("The manifest does not match this submission.");
    setSubs((p) => p && { ...p, manifest });
  };
  const inspectSubmission = (submissionId: string, kind: "manifest" | "quarantine") => {
    if (!subs) return;
    const { taskId } = subs, seq = ++subsSeqRef.current;
    setSubs((p) => p && {
      ...p,
      manifest: kind === "quarantine" && p.manifest?.submissionId === submissionId ? p.manifest : null,
      quarantined: kind === "manifest" && p.quarantined?.submissionId === submissionId ? p.quarantined : null,
      deabstract: null, reintegration: null,
    });
    return run(async () => {
      if (kind === "manifest") return inspectManifest(taskId, submissionId, seq);
      const quarantined = await cloakIpc.taskmarketAction<TaskmarketQuarantinedReportDto>("inspect_submission_quarantined", { taskId, submissionId });
      if (seq !== subsSeqRef.current) return;
      if (quarantined.taskId !== taskId || quarantined.submissionId !== submissionId) throw new Error("The inspection does not match this submission.");
      setSubs((p) => p && { ...p, quarantined });
    });
  };
  const stageDiff = () => {
    if (!subs?.quarantined) return;
    const { taskId, quarantined, projectRoot } = subs, seq = ++subsSeqRef.current;
    setSubs((p) => p && { ...p, deabstract: null, reintegration: null });
    return run(async () => {
      const deabstract = await cloakIpc.taskmarketAction<TaskmarketCleanRoomDeabstractResultDto>("deabstract_submission", {
        cleanRoomOrTaskId: taskId, taskId, submissionId: quarantined.submissionId, projectRoot: projectRoot?.trim() || null,
      });
      if (seq === subsSeqRef.current) setSubs((p) => p && { ...p, deabstract });
    });
  };
  const applyStagedDiff = () => {
    const sessionId = subs?.deabstract?.stagedSessionId, approvedManifestSha256 = subs?.deabstract?.stagedDiffManifest?.manifestSha256;
    if (!sessionId || !approvedManifestSha256) return;
    const seq = ++subsSeqRef.current;
    return run(async () => {
      const out = await cloakIpc.taskmarketAction<TaskmarketStagedApplyOutcomeDto>("apply_reintegration", { sessionId, approvedManifestSha256 });
      if (seq !== subsSeqRef.current) return;
      setSubs((p) => p && { ...p, reintegration: out });
      onAnnounce(`Applied de-abstracted diff to ${out.appliedPaths.length} file(s)`);
    });
  };
  const parsedPostReward = parseUsdToMicro(form.escrowUsd), parsedPostHours = Number(form.postHours.trim());
  const postValidationError = !form.postDesc.trim() ? "Enter a task description & acceptance criteria." : !parsedPostReward || parsedPostReward <= 0 ? "Enter a positive reward amount (e.g. 1.00)." : !Number.isFinite(parsedPostHours) || parsedPostHours <= 0 || parsedPostHours > 87_600 ? "Enter a positive duration in hours (e.g. 24)." : null;
  const handleCompileCleanRoom = async () => {
    const brief = form.postDesc.trim();
    if (!brief) return setError("Enter a task description before running the Clean-Room Abstraction Compiler.");
    const customAliases: Array<{ original: string; alias: string; category: string }> = [], autoTerms: string[] = [];
    for (const raw of crAliasText.split(/\r?\n/)) {
      const line = raw.trim(); if (!line) continue;
      const m = line.split(/=>|->/);
      if (m.length >= 2 && m[0].trim() && m[1].trim()) customAliases.push({ original: m[0].trim(), alias: m[1].trim(), category: "custom" });
      else autoTerms.push(line);
    }
    const res = await act<TaskmarketCleanRoomAbstractResultDto>("abstract_task", { brief, customAliases, autoTerms, stripComments: crStripComments, includeConfigPrivateTerms: true });
    if (res) {
      if (crOriginalBackup === null) setCrOriginalBackup(form.postDesc);
      setCrResult(res); setF({ postDesc: res.abstractedBrief });
      onAnnounce(`Clean-room compiled (${res.aliasCount} aliases sealed locally, ${res.replacementsApplied} replaced)`);
    }
  };
  const handleAddHoldout = () => {
    if (!holdoutExpected.trim() && !(holdoutKind === "jsonNumericRange" && holdoutMax.trim())) return setError("Enter an expected value or range bound for the private holdout check.");
    const idx = holdoutItems.length + 1;
    setHoldoutItems((p) => [...p, { id: `h${idx}`, label: holdoutLabel.trim() || `Private holdout #${idx} (${holdoutKind})`, kind: holdoutKind, target: holdoutTarget.trim(), expected: holdoutExpected.trim(), maxVal: holdoutMax.trim(), fileGlob: holdoutGlob.trim() }]);
    setHoldoutLabel(""); setHoldoutExpected(""); setHoldoutMax(""); setError(null);
  };
  const toWireHoldout = (item: { id: string; label: string; kind: string; target: string; expected: string; maxVal: string; fileGlob: string }) => {
    let spec: Record<string, unknown>;
    if (item.kind === "jsonPointerEquals") {
      let exp: unknown = item.expected; try { exp = JSON.parse(item.expected); } catch { /* keep string */ }
      spec = { kind: "jsonPointerEquals", pointer: item.target, expected: exp };
    } else if (item.kind === "jsonNumericRange") {
      spec = { kind: "jsonNumericRange", pointer: item.target, ...(item.expected ? { min: Number(item.expected) } : {}), ...(item.maxVal ? { max: Number(item.maxVal) } : {}) };
    } else if (item.kind === "csvCellEquals") {
      const [r, c] = item.target.split(":");
      spec = { kind: "csvCellEquals", row: Math.max(1, Number(r) || 1), column: c ?? "0", expected: item.expected };
    } else if (item.kind === "regexMatch") {
      spec = { kind: "regexMatch", pattern: item.expected, mustMatch: true };
    } else if (item.kind === "exactSha256") {
      spec = { kind: "exactSha256", expectedSha256: item.expected };
    } else {
      spec = { kind: "containsText", needle: item.expected, caseSensitive: false, mustContain: true };
    }
    return { id: item.id, label: item.label, weight: 1, ...(item.fileGlob ? { fileGlob: item.fileGlob } : {}), spec };
  };
  const handlePostTask = async () => {
    if (postValidationError || !parsedPostReward) return setError(postValidationError ?? "Invalid task fields.");
    const duration = Math.max(60, Math.round(parsedPostHours * 3600)), tags = form.postTags.split(",").map((s) => s.trim()).filter(Boolean), effTags = tags.length ? tags : ["general"];
    const feeMicro = parseUsdToMicro(form.feeCeilUsd) ?? 0;
    if (crResult || holdoutItems.length > 0) {
      const desc = form.postDesc.trim();
      const firstLine = desc.split(/\r?\n/)[0]?.replace(/^#+\s*/, "").trim().slice(0, 120) || "Taskmarket Request";
      const thr = Math.max(1, Math.min(100, Number(holdoutThreshold) || 100));
      const draft = await run(() => cloakIpc.taskmarketAction<TaskmarketDraftTaskResultDto>("draft_task_request", {
        title: firstLine, description: desc, tags: effTags, rewardMicroUsd: parsedPostReward, durationSecs: duration,
        chainId: snap?.config.chainId ?? 8453, mode: postMode, termsPreset: postTermsPreset,
        cleanRoomId: crResult?.cleanRoomId ?? null, privateHoldoutChecks: holdoutItems.map(toWireHoldout), holdoutPassThresholdPct: thr,
      }));
      if (!draft) return;
      if (!draft.readyToPropose) return setError(`Draft blocked by Disclosure Firewall: ${draft.disclosureScan.findings.join("; ")}`);
      const op = await act<TaskmarketOperationDto>("prepare_create_task_from_draft", { draftId: draft.draftId, feeCeilingMicroUsd: feeMicro }, "Prepared task with sealed local protections");
      if (op) setReviewOp(op);
      return;
    }
    return prepareAndReview({ kind: "createTask", body: { description: form.postDesc.trim(), reward: String(parsedPostReward), duration, tags: effTags, chainId: snap?.config.chainId ?? 8453, mode: postMode, termsPreset: postTermsPreset }, escrowMicroUsd: parsedPostReward, feeCeilingMicroUsd: feeMicro }, "Prepared task");
  };
  const handleCopyRecoveryCode = async (code: string) => { try { await cloakIpc.copyPrivateKey(code); onAnnounce("Copied one-time recovery code (auto-clears in 60s)"); } catch { onAnnounce("Couldn't copy recovery code — select and copy manually."); } };
  const handleApproveExec = async (exec: boolean) => {
    const cur = liveReviewOp;
    if (!cur || (cur.phase !== "prepared" && cur.phase !== "approved")) return;
    const fallbackConfirmed = ownerVerified || form.confirmText.trim().toUpperCase() === "CONFIRM";
    const approved = cur.phase === "approved" && cur.approvedByHuman ? cur : await act<TaskmarketOperationDto>("approve_op", { opId: cur.opId, artifactId: cur.artifactId, biometricVerified: fallbackConfirmed }, "Operation approved");
    if (!approved) return; setReviewOp(approved);
    if (exec) {
      const done = await act<TaskmarketOperationDto>("execute_op", { opId: approved.opId }, "Operation dispatched via vault signer");
      if (done) {
        const recCode = extractRecoveryCode(done.responseJson);
        if (done.kind === "setWithdrawalAddress" && recCode) {
          const dest = (done.responseJson as Record<string, unknown>)?.withdrawalAddress;
          setReviewOp(null); setRecoverySavedAck(false);
          setRecoveryCodeModal({ chainId: done.chainId, code: recCode, address: typeof dest === "string" ? dest : form.pinAddr });
        } else { setReviewOp(done); }
      } else void cloakIpc.taskmarketAction<TaskmarketSnapshotDto>("snapshot").then(syncSnap, () => {});
    }
  };
  const handleRecordOutcome = async () => {
    if (!form.pbTask.trim() || !form.pbModel.trim()) return setError("Enter task ID and model ID to record an outcome.");
    const res = await act("record_outcome", { taskId: form.pbTask.trim(), category: form.pbCat.trim() || "coding", tags: [], modelId: form.pbModel.trim(), adapterId: form.pbAdapter.trim() || null, accepted: pbAccepted, rating: Math.min(100, Math.max(0, Number(form.pbRating) || 0)), netRewardMicroUsd: parseUsdToMicro(form.pbReward) ?? 0, bonusMicroUsd: parseUsdToMicro(form.pbBonus) ?? 0, cloudSpendMicroUsd: parseUsdToMicro(form.pbCloud) ?? 0, feesMicroUsd: parseUsdToMicro(form.pbFees) ?? 0, computeSecs: Math.max(0, Number(form.pbSecs) || 0), winningNotes: form.pbNotes.trim() }, "Outcome recorded to local playbook");
    if (res) setF({ pbTask: "", pbNotes: "" });
  };
  const handlePrepareLoraFlywheel = async (category: string, baseModelId?: string) => {
    const res = await act<TaskmarketLoraFlywheelPrepDto>("prepare_lora_flywheel", { category, baseModelId: baseModelId || null }, `Prepared scrubbed LoRA dataset & RAM plan for ${category}`);
    if (res) { setLoraPrep(res); setProCat(res.category); setProBase(res.baseModelId); if (!proAdp) setProAdp(`${res.category}-lora-v1`); }
  };
  const handlePromoteAdapter = async () => {
    if (!proCat.trim() || !proBase.trim() || !proAdp.trim()) return setError("Category, base model ID, and LoRA adapter ID are required.");
    const res = await act<{ decision: { promoteRecommended: boolean; qualityDeltaPct: number; summary: string } }>("promote_specialist_adapter", {
      category: proCat.trim(), baseModelId: proBase.trim(), adapterId: proAdp.trim(),
      datasetSha256: loraPrep?.category === proCat.trim() ? loraPrep.dataset.datasetSha256 : null,
      basePassPct: Number(proBasePass) || 70, adapterPassPct: Number(proAdpPass) || 85,
      baseTps: Number(proBaseTps) || 25, adapterTps: Number(proAdpTps) || 24,
    });
    if (res) {
      setProNote(res.decision.summary);
      onAnnounce(res.decision.promoteRecommended ? `Promoted specialist LoRA ${proAdp.trim()} (+${res.decision.qualityDeltaPct.toFixed(1)}%)` : `Promotion blocked: ${res.decision.summary}`);
    }
  };
  const handleRecordDeadEnd = async () => {
    if (!deScope.trim() || !deTitle.trim() || !deRule.trim()) return setError("Scope, title, and avoidance rule are required to record a dead-end.");
    const tags = deTags.split(",").map((s) => s.trim()).filter(Boolean);
    const res = await act("record_dead_end", { scope: deScope.trim(), title: deTitle.trim(), attemptedApproach: deApproach.trim(), failureSymptom: deSymptom.trim(), avoidanceRule: deRule.trim(), tags }, "Recorded cross-harness dead-end (secrets scrubbed)");
    if (res) { setDeTitle(""); setDeApproach(""); setDeSymptom(""); setDeRule(""); setDeTags(""); }
  };
  const handleSaveGrant = () => {
    const feeMicro = parseUsdToMicro(form.feeCapUsd);
    if (feeMicro === null) return setError("Enter a valid rolling 24h fee cap in USD (e.g. 0.50).");
    if (grantPreset === "custom") { const h = Number(form.grantHours.trim()); if (!Number.isFinite(h) || h <= 0 || h > 87_600) return setError("Enter custom grant expiry hours between 1 and 87,600."); }
    const categories = form.grantCategories.split(",").map((s) => s.trim()).filter(Boolean);
    clearDirty("feeCapUsd", "grantHours", "grantCategories", "grantPreset", "maxCommit");
    return act("update_grant", { allowedCategories: categories.length ? categories : undefined, rollingFeeAllowanceMicroUsd: feeMicro, expiresAt: computeGrantExpiryIso(grantPreset, form.grantHours), maxActiveCommitments: maxCommitDraft }, "Grant updated");
  };

  const interruptedOps = (snap?.operations ?? []).filter((o) => RECOVERABLE_PHASES.has(o.phase)), visibleInterrupted = showAllInterrupted ? interruptedOps : interruptedOps.slice(0, 3);
  const pendingApprovals = (snap?.operations ?? []).filter((o) => o.phase === "prepared");
  const activeCommitments = Array.from(new Map((snap?.operations ?? []).filter((o) => o.taskId && (o.kind === "claimTask" || o.kind === "submitWork") && o.phase !== "cancelled" && o.phase !== "failed").map((o) => [o.taskId!, o])).values());
  const legalUpdateNotice = (legalStatus?.enforcementActivated || legalDoc?.enforcementActivatedSinceCache) ? `Taskmarket activated legal signing for ${legalStatus?.currentBundleVersion ?? legalDoc?.bundleVersion ?? "latest"}.` : (legalStatus?.versionChanged || legalDoc?.versionChangedSinceCache) ? `Taskmarket updated its legal terms to ${legalStatus?.currentBundleVersion ?? legalDoc?.bundleVersion ?? "a new version"}.` : null;
  const activePin = cfg ? cfg.withdrawalPins[String(cfg.chainId)] : undefined, torRunning = phase3Status?.torState === "running" || Boolean(gate?.torSocksPort || gate?.torSocksUnixPath);
  const liveReviewOp = reviewOp ? (snap?.operations.find((o) => o.opId === reviewOp.opId) ?? reviewOp) : null, balErr = Boolean(balance?.rpcError);
  const netProfitMicroUsd = (snap?.modelLeaderboard ?? []).reduce((sum, r) => sum + r.totalNetProfitMicroUsd, 0);
  const preferredHarness = cfg?.defaultAgentHarness ? (detectedTools.find((d) => d.id === cfg.defaultAgentHarness) ?? null) : null;
  const handleWorkInPreferred = (task: TaskmarketRichTaskSummaryDto | TaskmarketRichTaskDetailDto) => (preferredHarness ? handleLaunchInAgent(preferredHarness, task) : handleWorkInChat(task));
  const reviewArt = liveReviewOp?.artifactId ? (snap?.artifacts.find((a) => a.artifactId === liveReviewOp.artifactId) ?? null) : null;
  const reviewHasOverlap = Boolean(reviewArt?.leakScan?.corpusOverlapHits && reviewArt.leakScan.corpusOverlapHits.length > 0);
  const reviewNeedsOverlapAck = reviewHasOverlap && !overlapAck;
  const reviewBudget = liveReviewOp?.taskId ? (snap?.taskBudgets?.[liveReviewOp.taskId] ?? null) : null;
  const reviewOpExecutable = Boolean(liveReviewOp && (liveReviewOp.phase === "prepared" || liveReviewOp.phase === "approved"));
  const osAuthLabel = state.platform === "linux" ? "Linux Polkit" : "Windows Hello";
  const hasNativeOsAuth = snap?.platformIsolation?.ownerAuthMode === "windowsHello" || snap?.platformIsolation?.ownerAuthMode === "linuxPolkit" || state.platform === "windows" || state.platform === "linux";
  const needsOwnerGate = Boolean(liveReviewOp && liveReviewOp.phase === "prepared" && cfg?.requireBiometricOnFinancialOps && FINANCIAL_OPS.has(liveReviewOp.kind) && !liveReviewOp.approvedByHuman);
  const fallbackConfirmed = ownerVerified || form.confirmText.trim().toUpperCase() === "CONFIRM", ownerGateSatisfied = !needsOwnerGate || hasNativeOsAuth || fallbackConfirmed;
  const cliWalletUnsafe = form.cliWalletDir.toLowerCase().includes("workspaces");
  const trackedTaskIds = Array.from(new Set((snap?.operations ?? []).map((o) => o.taskId).filter((t): t is string => Boolean(t))));
  const legalErrorShown = Boolean((snap?.operations ?? []).some((o) => o.errorClass === "legalAcceptanceRequired") || (error && /LEGAL_ACCEPTANCE_REQUIRED|legal_acceptance_required/i.test(error)));
  const spendCorrupt = Boolean(snap?.lastSpendPersistenceError || snap?.spendSnapshot?.corruption || snap?.spendSnapshot?.corruptLedgerReason);
  const mcpUrl = `http://127.0.0.1:${state.doorPort || 8742}/v1/context/mcp`;
  const mcpSnippet = JSON.stringify({ mcpServers: { "cloak-taskmarket": { type: "http", url: mcpUrl, headers: { Authorization: "Bearer <YOUR_CLOAK_APP_KEY>" } } } }, null, 2);
  const cliQuickstart = "cloak taskmarket snapshot --json\ncloak taskmarket browse --status open --json\ncloak taskmarket workspace <TASK_ID> --json\ncloak taskmarket stage --task-id <TASK_ID> --file ./out.csv --json\ncloak taskmarket propose --kind submitWork --task-id <TASK_ID> --artifact-id <ARTIFACT_ID> --json";
  const toggles = [
    ["enabled", "cloak-tm-toggle-enabled", "Enable Taskmarket integration", "Allows supervised browsing, task drafting, and approval-gated paid writes.", "Taskmarket enabled", "Taskmarket disabled"],
    ["paused", "cloak-tm-toggle-paused", "Pause Earning", "Stops new claims & task creations without cancelling active commitments or discarding unresolved payments.", "Earning paused", "Earning resumed"],
    ["requireBiometricOnFinancialOps", "cloak-tm-toggle-biometric", `Require ${osAuthLabel} on financial ops`, `Prompts ${osAuthLabel} before approving escrow, claim, submit, accept, settle, cancel, or withdrawal writes (with Hold-to-Confirm fallback only if ${osAuthLabel} is unavailable).`, "Owner confirmation gate updated", "Owner confirmation gate updated"],
  ] as const;
  const taskLabels = (t: TaskmarketRichTaskSummaryDto) => (
    <>
      {t.chainId !== chainId && <StatusPill tone="blue">{t.chainId == null ? "Network unknown" : CHAIN_NAME[t.chainId] ?? `Network ${t.chainId}`}</StatusPill>}
      {t.mode && <StatusPill tone="neutral">{t.mode}</StatusPill>}
      {t.status && t.status !== "open" && <StatusPill tone="amber">{t.status}</StatusPill>}
    </>
  );
  const taskActions = (t: TaskmarketRichTaskSummaryDto, location: "live" | "highlight" | "drawer") => {
    const drawer = location === "drawer", sameNetwork = t.chainId === chainId;
    const network = t.chainId == null ? undefined : CHAIN_NAME[t.chainId];
    const claimable = t.mode === "claim" && t.status === "open" && (t.expiryRemainingSecs == null || t.expiryRemainingSecs > 0);
    const webHref = safeHttpsUrl(t.settlement.webUrl);
    const id = (action: string) => drawer ? `cloak-tm-drawer-${action}` : `cloak-tm-${location === "highlight" ? "highlight-" : ""}${action}-${t.id}`;
    return (
      <div className="flex min-w-0 flex-wrap items-center gap-1.5 [overflow-wrap:anywhere]">
        {!sameNetwork ? network ? (
          <Btn id={id("switch")} sm primary disabled={busy} onClick={() => void act("update_config", { chainId: t.chainId }, `Switched to ${network}`)}>Switch to {network}</Btn>
        ) : <span className="text-warn">This network is unavailable.</span> : (
          <>
            <Btn id={id("work-chat")} primary sm cls="inline-flex max-w-full items-center gap-1" disabled={busy} onClick={() => void handleWorkInPreferred(t)}><MessageSquare className="h-3 w-3 shrink-0" />Work in {preferredHarness?.name ?? "Isolated Chat"}</Btn>
            {detectedTools.length > 0 && <select aria-label="Work in local agent harness" defaultValue="" disabled={busy} className="cloak-input min-w-0 max-w-full py-1 text-[11.5px]" onChange={(e) => { const found = detectedTools.find((d) => d.id === e.target.value); e.currentTarget.value = ""; if (found) void handleLaunchInAgent(found, t); }}><option value="" disabled>Work in Agent…</option>{detectedTools.map((d) => <option key={`${d.id}-${d.wsl ? "wsl" : "host"}`} value={d.id}>{d.name}{d.wsl ? " (WSL)" : ""}</option>)}</select>}
          </>
        )}
        {!drawer && <Btn id={id("inspect")} sm disabled={busy} onClick={() => setInspection(sameNetwork ? { taskId: t.id } : { link: t.settlement.webUrl })}>Inspect Brief</Btn>}
        {sameNetwork && claimable && (cfg?.paused || cfg?.workerPaused ? (
          <span className="text-[12px] text-warn">Resume {cfg.paused ? "earning" : "worker earning"} in Wallet &amp; Settings to prepare a claim.</span>
        ) : (
          <Btn id={id("claim")} sm disabled={busy || !t.eligibility.eligible} onClick={() => {
            if (drawer) closeBrief();
            void prepareAndReview({ kind: "claimTask", taskId: t.id, workerAddress: walletAddr, body: {}, feeCeilingMicroUsd: parseUsdToMicro(form.feeCeilUsd) ?? 1000 });
          }}>Prepare Claim</Btn>
        ))}
        {sameNetwork && <Btn id={id("submissions")} sm disabled={busy} onClick={() => { if (drawer) closeBrief(); void openSubmissions(t.id, t.rewardMicroUsd); }}>Review Submissions</Btn>}
        {webHref && <a data-testid={id("open-web")} href={webHref} target="_blank" rel="noreferrer" className="cloak-btn-secondary inline-flex max-w-full items-center gap-1 py-1 text-[11.5px]">{new URL(webHref).hostname} <ExternalLink aria-hidden="true" className="h-3 w-3 shrink-0" /></a>}
        <Btn id={id("copy-json")} sm cls="inline-flex items-center gap-1" onClick={() => void copy(JSON.stringify(t, null, 2), "task JSON")}><Copy className="h-3 w-3" />Copy JSON</Btn>
      </div>
    );
  };
  const taskCard = (t: TaskmarketRichTaskSummaryDto, location: "live" | "highlight") => {
    const rec = t.chainId === chainId ? taskRecs[t.id] : undefined, revWin = fmtReviewWin(t.settlement.reviewWindowSecs);
    const compTitle = `${plural(t.submissionCount, "submission", "submissions")} · ${plural(t.pitchCount, "pitch", "pitches")} · ${plural(t.auctionBidCount, "bid", "bids")}`;
    return (
      <SubtlePanel key={t.id} className="min-w-0 space-y-2 [overflow-wrap:anywhere]">
        <div data-testid={`cloak-tm-${location === "highlight" ? "highlight-" : ""}task-card-${t.id}`} className="min-w-0 space-y-1">
          <div className="flex min-w-0 flex-wrap items-center gap-1.5 [&_.truncate]:whitespace-normal [&_.truncate]:overflow-visible">
            <span dir="auto" className="min-w-0 max-w-full [overflow-wrap:anywhere] text-[13px] font-semibold">{t.title}</span><bdi dir="ltr" className="font-mono-cloak text-[11px] text-sec [overflow-wrap:anywhere]">{t.referenceCode || t.id}</bdi>
            {taskLabels(t)}
            <StatusPill tone="green"><bdi dir="ltr">{t.netRewardUnknown ? "Auction (TBD)" : `${formatMicroUsd(t.netRewardMicroUsd)} net`}</bdi></StatusPill>
            {t.estimatedWorkerUsdBonus > 0 && <StatusPill tone="blue"><bdi dir="ltr">+{formatMicroUsd(t.estimatedWorkerUsdBonus)} bonus</bdi></StatusPill>}
            {(t.estimatedWorkerDreamsBonus ?? 0) > 0 && <StatusPill tone="blue"><bdi dir="ltr">+{formatCount(t.estimatedWorkerDreamsBonus!)} DREAMS</bdi></StatusPill>}
            {t.hasSponsoredRewards && <StatusPill tone="blue">Sponsored</StatusPill>}
            <StatusPill tone={t.eligibility.eligible ? "green" : "amber"}>{t.eligibility.eligible ? "Eligible" : "Ineligible"}</StatusPill>{t.briefSafety.flagged && <StatusPill tone="red">Injection risk: {t.briefSafety.riskLevel}</StatusPill>}
            {rec && <StatusPill tone={rec.fitsHardware ? "blue" : "amber"} title={`${rec.modelId}${rec.adapterId ? ` + ${rec.adapterId}` : ""}`} icon={<Sparkles className="h-3 w-3" />}>{rec.modelId}{rec.adapterId ? ` + ${rec.adapterId}` : ""}</StatusPill>}
          </div>
          <p className="text-[11.5px] text-sec break-words tabular-nums" title={compTitle}><bdi dir="ltr">{formatCompactCount(t.submissionCount)} {t.submissionCount === 1 ? "sub" : "subs"}</bdi> · <bdi dir="ltr">{formatCompactCount(t.pitchCount)} {t.pitchCount === 1 ? "pitch" : "pitches"}</bdi> · <bdi dir="ltr">{formatCompactCount(t.auctionBidCount)} {t.auctionBidCount === 1 ? "bid" : "bids"}</bdi> · <bdi dir="ltr">{fmtRem(t.expiryRemainingSecs)}</bdi>{t.settlement.requesterDisplayName ? <> · Requester <bdi dir="auto">{t.settlement.requesterDisplayName}</bdi></> : ""}{revWin ? <> · Review <bdi dir="ltr">{revWin}</bdi></> : ""}{t.settlement.maxRevisions != null ? <> · Max rev <bdi dir="ltr">{formatCount(t.settlement.maxRevisions)}</bdi></> : ""}</p>
          {t.tags.length > 0 && <CollapsiblePills items={t.tags} limit={4} />}
          {!t.eligibility.eligible && t.eligibility.reasons.length > 0 && <p dir="auto" className="text-[11px] text-warn break-words">{t.eligibility.reasons.join(" · ")}</p>}
        </div>
        {taskActions(t, location)}
      </SubtlePanel>
    );
  };
  const tabBtn = (id: LocalWorkTab, label: string) => <button type="button" role="tab" data-testid={`cloak-tm-tab-${id}`} aria-selected={tab === id} onClick={() => setTab(id)} className={`rounded-[6px] px-3 py-1.5 text-[12.5px] font-medium cursor-pointer ${tab === id ? "bg-cta text-cta-text shadow-[0_1px_2px_rgba(0,0,0,0.14)]" : "text-sec hover:bg-hover hover:text-ink"}`}>{label}</button>;
  const subTabBtn = (id: TmSubTab, label: string, badgeCount = 0) => (
    <button key={id} type="button" role="tab" data-testid={`cloak-tm-subtab-${id}`} aria-selected={subTab === id} onClick={() => setSubTab(id)} className={`inline-flex items-center gap-1.5 rounded-[6px] px-3 py-1.5 text-[12px] font-medium cursor-pointer transition-colors ${subTab === id ? "bg-cta text-cta-text shadow-[0_1px_2px_rgba(0,0,0,0.14)]" : "text-sec hover:bg-hover hover:text-ink"}`}>
      <span>{label}</span>{badgeCount > 0 && <span className={`rounded-full px-1.5 py-0.2 text-[10px] font-semibold tabular-nums ${subTab === id ? "bg-white/20 text-cta-text" : "bg-warn/20 text-warn"}`}>{formatCompactCount(badgeCount)}</span>}
    </button>
  );

  return (
    <div className="mx-auto max-w-4xl space-y-4 pb-10">
      <Row cls="gap-3">
        <div className="min-w-0"><h1 className="flex items-center gap-2 text-[19px] font-semibold tracking-tight"><Briefcase aria-hidden="true" className="h-5 w-5 shrink-0" />Local Work</h1><p dir="auto" className="text-[12.5px] text-sec">Unified local earning, supervised tasks, and local agent harness workflows.</p></div>
        <div role="tablist" aria-label="Local Work modules" className="flex min-w-0 max-w-full flex-wrap items-center gap-1 rounded-[8px] border border-hairline bg-subtle p-1">
          {tabBtn("darkbloom", "Darkbloom")}<button type="button" disabled aria-disabled="true" className="inline-flex items-center gap-1.5 rounded-[6px] px-3 py-1.5 text-[12.5px] font-medium text-sec opacity-45 cursor-not-allowed select-none">Antseed <span className="rounded bg-hover px-1.5 py-0.5 text-[10px] font-semibold uppercase">Mac only</span></button>{tabBtn("taskmarket", "Taskmarket")}
          {tabBtn("arkhai", "Arkhai SCM")}
        </div>
      </Row>

      {tab === "arkhai" && (
        <ArkhaiView state={state} chatAvailable={chatAvailable} openChat={onOpenInChat} onAnnounce={onAnnounce} />
      )}

      {tab === "darkbloom" && (
        <SectionCard title="Darkbloom Idle Earn" subtitle="Apple Silicon MLX idle compute — macOS only" badge={<StatusPill tone="amber">Apple Silicon Mac required</StatusPill>}>
          <AlertBanner tone="info" title={`Running on ${platformLabel(state.platform)}`}><p dir="auto">Darkbloom Idle Earn uses Apple Silicon unified memory and MLX compute, so it runs exclusively inside Regents Cloak for macOS. Switch to <strong>Taskmarket</strong> for supervised local tasks on this computer.</p></AlertBanner>
          <div className="flex flex-wrap items-center gap-3 text-[12.5px]"><a href="https://darkbloom.dev" target="_blank" rel="noreferrer" className="cloak-btn-secondary inline-flex items-center gap-1.5">Learn about Darkbloom <ExternalLink aria-hidden="true" className="h-3.5 w-3.5 shrink-0" /></a><Btn onClick={() => setSendPrivSource("darkbloom")}>Deposit into Private Funds…</Btn><Btn primary onClick={() => setTab("taskmarket")}>Open Taskmarket</Btn></div>
        </SectionCard>
      )}

      {tab === "taskmarket" && (
        <div className="space-y-4">
          {/* Compact Always-Visible Readiness Strip & 4 Task-Oriented Sub-Tabs */}
          <div className="space-y-3 rounded-[10px] border border-hairline bg-card p-3">
            <Row cls="gap-2">
              <div className="flex min-w-0 flex-wrap items-center gap-1.5">
                <StatusPill tone={gate?.allowed ? "green" : "amber"}>{gate?.allowed ? (cfg?.paused ? "Paused" : cfg?.enabled ? "Ready" : "Disabled") : "Gate closed"}</StatusPill>
                <StatusPill tone={(cfg?.chainId ?? 8453) === 84532 || cfg?.chainId === 42431 ? "amber" : "blue"}>{CHAIN_NAME[cfg?.chainId ?? 8453] ?? `Chain ${cfg?.chainId}`}</StatusPill>
                {snap?.hasLegalReceipt ? <StatusPill tone="green">Legal OK</StatusPill> : legalStatus?.acceptanceAvailable === false && legalStatus?.enforcementEnabled === false ? <StatusPill tone="neutral">Legal: Draft</StatusPill> : <StatusPill tone="amber">Legal needed</StatusPill>}
                {hasVaultKey && <StatusPill tone={osManagedVault ? "green" : "amber"} title={ws?.secretBacking}>{osManagedVault ? ws?.secretBacking : "Local key file (0600)"}</StatusPill>}
                {hasVaultKey && <span data-testid="cloak-tm-balance-strip" className={`inline-flex items-center gap-1.5 rounded-[6px] bg-subtle px-2 py-0.5 text-[11.5px] font-mono-cloak font-semibold tabular-nums ${balErr ? "text-warn" : ""}`}><Wallet aria-hidden="true" className="h-3.5 w-3.5 text-sec" /><bdi dir="ltr">{!balance ? (isTempoChain(cfg?.chainId) ? "— OUSD" : "— USDC") : balErr ? `Unknown ${balance.stableSymbol}` : `${formatMicroUsd(balance.stableMicroUsd)} ${balance.stableSymbol}`}</bdi></span>}
                {(snap?.playbookCount ?? 0) > 0 && <StatusPill tone={netProfitMicroUsd >= 0 ? "green" : "amber"}><bdi dir="ltr">Net {netProfitMicroUsd >= 0 ? "+" : "−"}{formatMicroUsd(Math.abs(netProfitMicroUsd))}</bdi></StatusPill>}
              </div>
              <div className="flex flex-wrap items-center gap-1.5">
                {hasVaultKey && balance && !balErr && balance.stableMicroUsd >= 500_000 && <Btn id="cloak-tm-header-send-private" sm title="Move Taskmarket USDC into Private Funds (2-step public transfer + pool shield over Tor)." onClick={() => setSendPrivSource("taskmarket")}>Deposit into Private Funds</Btn>}
                {!hasVaultKey ? <Btn id="cloak-tm-create-wallet" primary sm disabled={busy} onClick={() => { setTourStep(0); setTourOpen(true); }}>Set Up Wallet…</Btn>
                  : state.securityProfile !== "privateCloud" ? <Btn id="cloak-tm-switch-cloud" primary sm onClick={onOpenGeneral}>Switch to Cloud allowed</Btn>
                  : !cfg?.enabled ? <Btn primary sm disabled={busy} onClick={() => void act("update_config", { enabled: true }, "Taskmarket enabled")}>Enable Taskmarket</Btn>
                  : !snap?.hasLegalReceipt && !(legalStatus?.acceptanceAvailable === false && legalStatus?.enforcementEnabled === false) ? <Btn id="cloak-tm-legal-btn" primary sm disabled={busy || !gate?.allowed} onClick={() => void openLegalReview()}><Scale className="mr-1 inline h-3 w-3" /><span dir="auto">Read Legal ToS…</span></Btn>
                  : <Btn sm disabled={busy} onClick={() => void act("update_config", { paused: !cfg.paused }, cfg.paused ? "Earning resumed" : "Earning paused")}>{cfg.paused ? "Resume Earning" : "Pause Earning"}</Btn>}
                {!torRunning && cfg?.requireTor && <Btn id="cloak-tm-start-tor" sm onClick={onStartTor}>Start Tor</Btn>}
                <Btn id="cloak-tm-refresh" ariaLabel="Refresh Taskmarket" sm disabled={busy} onClick={() => void run(() => refresh(true))}><RefreshCw aria-hidden="true" className={`h-3.5 w-3.5 ${busy ? "animate-spin" : ""}`} /></Btn>
              </div>
            </Row>
            <div role="tablist" aria-label="Taskmarket views" className="flex flex-wrap items-center gap-1 rounded-[8px] border border-hairline bg-subtle p-1">
              {subTabBtn("earn", "Earn")}
              {subTabBtn("request", "Request")}
              {subTabBtn("agents", "Agents & Activity", pendingApprovals.length + interruptedOps.length)}
              {subTabBtn("settings", "Wallet & Settings")}
            </div>
            {gate && !gate.allowed && <AlertBanner tone="warn" title="External Taskmarket traffic blocked"><p dir="auto">{gate.reason}</p></AlertBanner>}
            {cfg?.requireTor && <AlertBanner tone="warn" title="Tor routing is enabled for Taskmarket" actions={<Btn id="cloak-tm-disable-tor" primary sm disabled={busy} onClick={() => void act("update_config", { requireTor: false }, "Tor disabled for Taskmarket (faster direct HTTPS)")}>Disable Tor (Faster)</Btn>}><p dir="auto">Direct HTTPS is faster and avoids shared-exit rate limits. <strong>Cloud allowed</strong> remains required either way.</p></AlertBanner>}
          </div>

          {error && <AlertBanner tone="err" title="Taskmarket notice" actions={legalErrorShown ? <Btn id="cloak-tm-open-legal-err" primary sm onClick={() => void openLegalReview()}>Review &amp; Accept Legal Terms…</Btn> : undefined}><p dir="auto">{error}</p></AlertBanner>}
          {legalUpdateNotice && <AlertBanner tone="warn" title="Updated Taskmarket Legal Terms" actions={<Btn primary sm onClick={() => void openLegalReview()}>Review Terms…</Btn>}><p dir="auto">{legalUpdateNotice}</p></AlertBanner>}
          {spendCorrupt && <AlertBanner tone="err" title="Spend ledger halted fail-closed" actions={<Btn id="cloak-tm-reset-spend-ledger" primary sm disabled={busy} onClick={() => void act("reset_corrupt_spend_ledger", {}, "Spend ledger reset & fail-closed quarantine cleared")}>Acknowledge &amp; Reset Ledger</Btn>}><p dir="auto">{snap?.lastSpendPersistenceError || snap?.spendSnapshot?.corruption?.reason || snap?.spendSnapshot?.corruptLedgerReason || "Corrupt spend ledger quarantined."}</p></AlertBanner>}

          {interruptedOps.length > 0 && (
            <div data-testid="cloak-tm-recovery-banner" className="space-y-2 rounded-[10px] border border-warn/50 bg-warn/10 p-3 text-[12.5px]">
              <Row>
                <div className="flex min-w-0 items-center gap-2 font-semibold text-warn"><AlertTriangle aria-hidden="true" className="h-4 w-4 shrink-0" /><span dir="auto">{plural(interruptedOps.length, "interrupted operation needs", "interrupted operations need")} reconciliation</span></div>
                {interruptedOps.length > 3 && <Btn sm onClick={() => setShowAllInterrupted((v) => !v)}>{showAllInterrupted ? "Collapse to 3" : `Show all ${formatCount(interruptedOps.length)}`}</Btn>}
              </Row>
              {visibleInterrupted.map((op) => (
                <div key={op.opId} className="min-w-0 space-y-1.5 rounded border border-hairline bg-card/80 p-2.5">
                  <Row cls="!items-start">
                    <div className="min-w-[min(100%,170px)] max-w-full flex-1 [overflow-wrap:anywhere]"><p dir="auto" className="font-semibold [overflow-wrap:anywhere]"><bdi dir="auto">{op.approvalSummary}</bdi></p><p dir="auto" className="text-[11.5px] text-sec [overflow-wrap:anywhere]">{op.userMessage || RECONCILE_MSG}{op.remoteIntentId ? <> · intent <bdi dir="ltr" className="font-mono-cloak">{op.remoteIntentId}</bdi> ({op.remoteIntentStatus ?? "checking"})</> : ""}</p></div>
                    <div className="flex min-w-0 max-w-full flex-wrap gap-1.5">
                      <Btn id={`cloak-tm-resume-${op.opId}`} primary sm disabled={busy} onClick={() => void act("retry_op", { opId: op.opId }, "Reconciled operation via GET /api/intents")}>Resume / Reconcile</Btn>
                      {CANCELABLE_PHASES.has(op.phase) && <Btn sm disabled={busy} onClick={() => void act("cancel_op", { opId: op.opId }, "Cancelled operation")}>Cancel</Btn>}
                    </div>
                  </Row>
                  <OutcomePills op={op} actionLabel="Task Action" />
                </div>
              ))}
              {!showAllInterrupted && interruptedOps.length > 3 && <p dir="auto" className="text-[11.5px] text-sec">Showing 3 of {formatCount(interruptedOps.length)} interrupted operations. See Agents &amp; Activity for full journal.</p>}
            </div>
          )}

          {pendingApprovals.length > 0 && (
            <div data-testid="cloak-tm-pending-approvals" className="space-y-2 rounded-[10px] border border-cta/40 bg-cta/5 p-3 text-[12.5px]">
              <div className="flex min-w-0 items-center gap-2 font-semibold"><ShieldAlert aria-hidden="true" className="h-4 w-4 shrink-0" /><span dir="auto">{plural(pendingApprovals.length, "action awaits", "actions await")} your {osAuthLabel} approval</span></div>
              {pendingApprovals.slice(0, 3).map((op) => (
                <Row key={op.opId} cls="min-w-0 rounded border border-hairline bg-card/85 px-2.5 py-2">
                  <div className="min-w-[min(100%,170px)] max-w-full flex-1 [overflow-wrap:anywhere]">
                    <div className="flex min-w-0 max-w-full flex-wrap items-center gap-1.5"><span dir="auto" className="min-w-0 max-w-full font-semibold [overflow-wrap:anywhere]"><bdi dir="auto">{op.approvalSummary}</bdi></span>{op.proposedBy && <StatusPill tone="blue" icon={<Cpu className="h-3 w-3" />}>{op.proposedBy}</StatusPill>}</div>
                    <p dir="auto" className="text-[11.5px] text-sec [overflow-wrap:anywhere]">{op.exactEffect}</p>
                  </div>
                  <div className="flex min-w-0 max-w-full flex-wrap gap-1.5">
                    <Btn primary sm onClick={() => { setError(null); setReviewOp(op); }}>Review &amp; Approve…</Btn>
                    <Btn sm disabled={busy} onClick={() => void act("cancel_op", { opId: op.opId }, "Cancelled operation")}>Cancel</Btn>
                  </div>
                </Row>
              ))}
            </div>
          )}

          {/* SUB-TAB 1: EARN */}
          {subTab === "earn" && (
            <div className="space-y-4">
              {(snap?.scoutAlerts ?? []).filter((a) => !a.dismissed).length > 0 && (
                <SectionCard title="Cloud Scout Matches — Locally Verified" subtitle="Alerts from read-only Cloud Scouts (cloak_tm_notify_match) re-fetched and verified locally by Cloak before display.">
                  <div className="space-y-2">{(snap?.scoutAlerts ?? []).filter((a) => !a.dismissed).slice(0, 6).map((a) => (
                    <SubtlePanel key={a.alertId} className="space-y-1.5 text-[12px]">
                      <div className="flex flex-wrap items-center gap-1.5">
                        <span className="font-semibold">{a.title}</span>
                        <StatusPill tone="green">Verified {formatMicroUsd(a.netRewardMicroUsd)}</StatusPill>
                        <StatusPill tone={a.eligible ? "green" : "amber"}>{a.eligible ? "Eligible" : "Ineligible"}</StatusPill>
                        <StatusPill tone={a.safetyRiskLevel === "low" ? "green" : a.safetyRiskLevel === "high" ? "red" : "amber"}>Safety: {a.safetyRiskLevel.toUpperCase()}</StatusPill>
                        <StatusPill tone="blue">Scout: {a.scoutLabel}</StatusPill>
                      </div>
                      <p className="text-[11.5px] text-sec"><span className="font-mono-cloak">{a.taskId}</span>{a.category ? ` · ${a.category}` : ""} · {a.scoutReason}</p>
                      <div className="flex flex-wrap gap-1.5">
                        <Btn primary sm disabled={!canRead || busy} onClick={() => setInspection({ taskId: a.taskId })}>Inspect Brief</Btn>
                        <Btn sm disabled={busy} onClick={() => void act("dismiss_scout_alert", { alertId: a.alertId }, "Dismissed scout alert")}>Dismiss</Btn>
                      </div>
                    </SubtlePanel>
                  ))}</div>
                </SectionCard>
              )}
              {activeCommitments.length > 0 && (
                <SectionCard title="My Active Commitments" subtitle="Pre-fills Task ID and opens the file picker for one-click deliverable staging.">
                  <div className="space-y-1.5">{activeCommitments.slice(0, 5).map((op) => {
                    const b = op.taskId ? snap?.taskBudgets?.[op.taskId] : undefined;
                    const art = op.taskId ? [...(snap?.artifacts ?? [])].reverse().find((a) => a.taskId === op.taskId) : undefined;
                    const harness = b?.harnessId ?? op.proposedBy;
                    const hot = Boolean(b && b.maxCloudSpendMicroUsd > 0 && b.spentCloudMicroUsd * 5 >= b.maxCloudSpendMicroUsd * 4);
                    const okN = art ? art.checkReport.results.filter((r) => r.status === "passed").length : 0;
                    return (
                    <Row key={op.opId} cls="rounded-[7px] border border-hairline bg-subtle px-2.5 py-2 text-[12px]">
                      <div className="min-w-0 flex-1 space-y-1">
                        <p className="font-semibold truncate">{op.approvalSummary}</p>
                        <p className="font-mono-cloak text-[11px] text-sec">Task {op.taskId} · {op.phase}</p>
                        <div className="flex flex-wrap gap-1">
                          {harness && <StatusPill tone="blue" icon={<Cpu className="h-3 w-3" />}>{harness}</StatusPill>}
                          {b && (b.maxCloudSpendMicroUsd > 0 || b.spentCloudMicroUsd > 0) && <StatusPill tone={hot ? "amber" : "green"}><bdi dir="ltr">Cloud {formatMicroUsd(b.spentCloudMicroUsd)} / {b.maxCloudSpendMicroUsd > 0 ? formatMicroUsd(b.maxCloudSpendMicroUsd) : "uncapped"}</bdi></StatusPill>}
                          {art && <StatusPill tone={art.checkReport.passed ? "green" : "red"}>Checks {okN}/{art.checkReport.results.length}</StatusPill>}
                          {art?.metadataScrubbed?.scrubbed && <StatusPill tone="green">Metadata scrubbed</StatusPill>}
                        </div>
                      </div>
                      <Btn primary sm onClick={async () => { setF({ artTaskId: op.taskId! }); const p = await pickLocalFile(`Select deliverable for ${op.taskId}`); if (p) setF({ artPath: p }); }}>Stage Deliverable…</Btn>
                    </Row>
                    );
                  })}</div>
                </SectionCard>
              )}
              {canRead && (!highlights || highlights.error || highlights.tasks?.length > 0) && (
                <SectionCard title="Highlighted Tasks" className="min-w-0 [overflow-wrap:anywhere]">
                  {!highlights ? <p role="status" className="text-[12px] text-sec">Loading highlights…</p> :
                    highlights.error ? <AlertBanner tone="warn" title="Highlights unavailable" actions={<Btn sm onClick={() => setHighlightRetry((n) => n + 1)}>Retry</Btn>}>{highlights.error}</AlertBanner> :
                    highlights.tasks.map((t) => taskCard(t, "highlight"))}
                </SectionCard>
              )}
              <SectionCard title="Live Tasks" className="min-w-0 [overflow-wrap:anywhere]"
                actions={<Btn id="cloak-tm-action-queue" sm disabled={busy || !hasVaultKey} onClick={async () => { setAqLimit(50); const r = await act<TaskmarketActionQueueDto>("action_queue", { limit: 20 }, "Loaded action queue"); if (r) setActionQueue(r); }}>Action Queue</Btn>}>
                <form className="flex flex-wrap items-center gap-2" onSubmit={(e) => { e.preventDefault(); if (canRead && !busy) searchTasks(); }}>
                  <select aria-label="Task mode" className="cloak-input" value={filter?.mode ?? ""} disabled={!canRead || busy} onChange={(e) => browse(e.target.value, submittedQuery)}>
                    <option value="">All</option><option value="claim">Claim</option>
                  </select>
                  <input aria-label="Search tasks or paste a task link" disabled={!canRead} type="search" dir="auto" data-testid="cloak-tm-browse-query" className="cloak-input min-w-0 flex-1 basis-[180px]" placeholder="Search or paste a task link" value={form.browseQuery} onChange={(e) => { closeBrief(); setF({ browseQuery: e.target.value }); }} />
                  <button type="submit" className="cloak-btn-primary" data-testid="cloak-tm-browse-btn" disabled={!canRead || busy}>Search</button>
                </form>
                {browseEnabled && form.browseQuery.trim() !== submittedQuery && (!live || live.error || tasks.length > 0) && (
                  <p dir="auto" className="text-[12px] text-sec">{submittedQuery ? <>Last search was for “<bdi>{submittedQuery}</bdi>”.</> : "No search terms applied."}</p>
                )}
                {actionQueue && (actionQueue.items?.length ?? 0) > 0 && (
                  <SubtlePanel className="space-y-1.5">
                    <p className="text-[12px] font-semibold tabular-nums">Pending Action Queue ({formatCount(actionQueue.items!.length)})</p>
                    {actionQueue.items!.slice(0, aqLimit).map((item, i) => <Row key={`${item.taskId ?? i}-${i}`} cls="text-[11.5px]"><span dir="auto" className="min-w-[min(100%,160px)] max-w-full flex-1 [overflow-wrap:anywhere]"><bdi dir="ltr" className="font-mono-cloak font-semibold">{item.taskId ?? "—"}</bdi> · {item.command ?? item.action ?? "action"} {item.reason ? `(${item.reason})` : ""}</span>{item.taskId && <Btn sm onClick={() => void prepareAndReview({ kind: (item.command ?? "").includes("refund") ? "refundExpired" : "settleTask", taskId: item.taskId, body: {}, feeCeilingMicroUsd: 5000 })}>Prepare Exit</Btn>}</Row>)}
                    <LoadMoreBar shown={aqLimit} total={actionQueue.items!.length} onMore={() => setAqLimit((n) => n + 50)} />
                  </SubtlePanel>
                )}
                {!canRead ? <p className="text-[12px] text-sec">{gate?.reason || "Taskmarket access is unavailable."}</p> :
                  !browseEnabled ? <p className="text-[12px] text-sec">Search to see open tasks.</p> :
                  !live ? <p role="status" className="text-[12px] text-sec">Searching…</p> :
                  live.error ? <AlertBanner tone="warn" title="Search failed" actions={<Btn sm onClick={() => browse(filter?.mode ?? "", submittedQuery)}>Retry</Btn>}>{live.error}</AlertBanner> :
                  tasks.length === 0 ? <p dir="auto" role="status" className="text-[12px] text-sec">No open {filter?.mode === "claim" ? "claim " : ""}tasks on {(chainId && CHAIN_NAME[chainId]) || "this network"}{submittedQuery && <> match “<bdi>{submittedQuery}</bdi>”</>}.</p> :
                  <div role="region" aria-label="Live task results" className="space-y-2.5 max-h-[28rem] overflow-y-auto pr-1">
                    {tasks.slice(0, taskLimit).map((t) => taskCard(t, "live"))}
                    <LoadMoreBar shown={taskLimit} total={tasks.length} onMore={() => setTaskLimit((n) => n + 50)} />
                  </div>}
              </SectionCard>

              <SectionCard title="Stage Deliverable & Pre-Send Leak Check" subtitle="Freeze SHA-256 + keccak256 digests, run narrow file checks, and scan with PrivacyShield before proposing submission."
                actions={<Btn id="cloak-tm-pick-file" sm onClick={async () => { const p = await pickLocalFile("Select deliverable artifact"); if (p) setF({ artPath: p }); }}>Pick File…</Btn>}>
                <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
                  <LabeledInput label="Task ID (required)" placeholder="e.g. TM-101" testId="cloak-tm-art-task" value={form.artTaskId} onChange={(v) => setF({ artTaskId: v })} />
                  <label className="flex min-w-0 flex-col gap-1 text-[11.5px]"><span className="font-medium text-sec">Artifact role</span><select data-testid="cloak-tm-art-role" className="cloak-input w-full text-[12px]" value={artRole} onChange={(e) => setArtRole(e.target.value as (typeof ARTIFACT_ROLES)[number])}>{ARTIFACT_ROLES.map((r) => <option key={r} value={r}>{r}</option>)}</select></label>
                  <LabeledInput label="Local file path" placeholder="Pick file or enter path" testId="cloak-tm-art-path" value={form.artPath} onChange={(v) => setF({ artPath: v })} />
                  <LabeledInput label="MIME type" placeholder="text/csv" value={form.artMime} onChange={(v) => setF({ artMime: v })} />
                </div>
                <Row><div className="flex flex-wrap gap-2 text-[11.5px]">{CHECK_LABELS.map(([k, lbl]) => <label key={k} className="inline-flex items-center gap-1 cursor-pointer"><input type="checkbox" checked={Boolean(artChecks[k])} onChange={(e) => setArtChecks((p) => ({ ...p, [k]: e.target.checked }))} />{lbl}</label>)}<label className="inline-flex items-center gap-1 cursor-pointer"><input type="checkbox" checked={scrubMetadata} onChange={(e) => setScrubMetadata(e.target.checked)} />Strip EXIF/PDF/DOCX metadata</label></div><Btn id="cloak-tm-stage-btn" primary disabled={busy || !form.artTaskId.trim() || !form.artPath.trim()} onClick={() => void handleStage()}><FileCheck2 aria-hidden="true" className="mr-1 inline h-3.5 w-3.5" />Stage &amp; Check</Btn></Row>
                {snap && snap.artifacts.length > 0 && (
                  <div className="space-y-1.5 border-t border-hairline pt-3">
                    <p className="text-[11.5px] text-sec tabular-nums">Showing {formatCount(Math.min(artLimit, snap.artifacts.length))} of {formatCount(snap.artifacts.length)} staged {snap.artifacts.length === 1 ? "artifact" : "artifacts"}</p>
                    {snap.artifacts.slice(0, artLimit).map((a) => { const leak = a.leakScan, blocked = Boolean(leak && leak.secretCount > 0), binUnscanned = Boolean(leak?.binaryUnscanned); return (
                      <div key={a.artifactId} data-testid={`cloak-tm-artifact-${a.artifactId}`} className="space-y-1.5 rounded border border-hairline bg-card px-2.5 py-2 text-[12px]">
                        <Row>
                          <div className="min-w-[min(100%,170px)] max-w-full flex-1 [overflow-wrap:anywhere]"><span dir="auto" className="font-medium break-all">{a.fileName}</span> <span className="text-[11px] text-sec break-all">(<bdi dir="ltr">{a.taskId}</bdi> · {a.role})</span> <bdi dir="ltr" className="font-mono-cloak text-[11px] text-sec">sha256:{a.frozenSha256.slice(0, 12)}…</bdi>
                            <div className="mt-0.5 flex flex-wrap gap-1"><StatusPill tone={a.checkReport.passed ? "green" : a.checkReport.hasUnsupported ? "amber" : "red"}>{a.checkReport.passed ? "Checks passed" : a.checkReport.hasUnsupported ? "Unsupported check" : "Checks failed"}</StatusPill><StatusPill tone={blocked ? "red" : binUnscanned || (leak && !leak.passed) ? "amber" : "green"}>{blocked ? `Leak blocked (${plural(leak!.secretCount, "secret", "secrets")})` : binUnscanned ? "Binary (Unscanned)" : leak && !leak.passed ? `PII warning (${formatCount(leak.piiCount)})` : "Leak scan clean"}</StatusPill>{a.metadataScrubbed?.scrubbed && <StatusPill tone="green">Metadata scrubbed ({a.metadataScrubbed.removedFields.length})</StatusPill>}{a.metadataScrubbed?.warning && <StatusPill tone="amber" title={a.metadataScrubbed.warning}>Metadata warning</StatusPill>}<StatusPill tone="blue">{a.verificationLevel}</StatusPill></div>
                          </div>
                          <Btn id={`cloak-tm-submit-${a.artifactId}`} sm disabled={busy || !a.checkReport.passed || blocked} onClick={() => void prepareAndReview({ kind: "submitWork", taskId: a.taskId, workerAddress: walletAddr, artifactId: a.artifactId, body: {}, feeCeilingMicroUsd: parseUsdToMicro(form.feeCeilUsd) ?? 1000 })}>Prepare Submit</Btn>
                        </Row>
                        {blocked && <AlertBanner tone="err" title="Blocked by Private Data Mask Scan"><p dir="auto">{leak!.findings.join(" · ")}</p></AlertBanner>}
                        {binUnscanned && <p dir="auto" className="text-[11px] text-warn">Non-UTF-8 binary file was not scanned for text secrets — inspect manually before submitting.</p>}
                        {leak?.corpusOverlapHits && leak.corpusOverlapHits.length > 0 && <p dir="auto" className="text-[11px] text-warn">Verbatim overlap with private docs: {leak.corpusOverlapHits.map((h) => `${h.sourceLabel} (${h.matchedWords}w)`).join(", ")}</p>}
                        {leak?.advisoryDisclaimer && <p dir="auto" className="text-[10.5px] text-sec">{leak.advisoryDisclaimer}</p>}
                      </div>
                    ); })}
                    <LoadMoreBar shown={artLimit} total={snap.artifacts.length} onMore={() => setArtLimit((n) => n + 50)} />
                  </div>
                )}
              </SectionCard>
            </div>
          )}

          {/* SUB-TAB 2: REQUEST */}
          {subTab === "request" && (
            <div className="space-y-4">
              <SectionCard title="Post a Task (Requester)" subtitle="Create a public unstaked task with exact reward, deadline, and settlement preset. Nothing signs until you approve." badge={<StatusPill tone="neutral">{postMode} · {postTermsPreset}</StatusPill>}>
                <div data-testid="cloak-tm-post-task" className="space-y-2.5">
                  <label className="flex min-w-0 flex-col gap-1 text-[11.5px]"><span className="font-medium text-sec">Description &amp; acceptance criteria</span><textarea data-testid="cloak-tm-create-desc" rows={3} className="cloak-input w-full text-[12px] resize-y" placeholder="Describe required deliverable format, checks, and acceptance criteria…" value={form.postDesc} onChange={(e) => setF({ postDesc: e.target.value })} /></label>
                  <div className="grid grid-cols-1 gap-2 sm:grid-cols-3">{POST_FIELDS.map(([k, lbl, ph, id]) => <LabeledInput key={k} label={lbl} placeholder={ph} testId={id} value={form[k]} onChange={(v) => setF({ [k]: v })} />)}</div>
                  <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
                    <label className="flex min-w-0 flex-col gap-1 text-[11.5px]"><span className="font-medium text-sec">Mode</span><select data-testid="cloak-tm-post-mode" className="cloak-input w-full text-[12px]" value={postMode} onChange={(e) => setPostMode(e.target.value as "claim" | "bounty")}><option value="claim">Claim (exclusive slot)</option><option value="bounty">Bounty (multi-entry)</option></select></label>
                    <label className="flex min-w-0 flex-col gap-1 text-[11.5px]"><span className="font-medium text-sec">Terms preset</span><select data-testid="cloak-tm-post-terms" className="cloak-input w-full text-[12px]" value={postTermsPreset} onChange={(e) => setPostTermsPreset(e.target.value as (typeof TERMS_PRESETS)[number])}>{TERMS_PRESETS.map((p) => <option key={p} value={p}>{p}</option>)}</select></label>
                  </div>
                  <div className="flex flex-wrap items-end gap-2"><LabeledInput label="Tags (comma-separated)" placeholder="data-cleaning, csv-normalization" testId="cloak-tm-post-tags" cls="min-w-[min(100%,170px)] flex-1" value={form.postTags} onChange={(v) => setF({ postTags: v })} /><Btn id="cloak-tm-prepare-create" primary disabled={busy || Boolean(postValidationError)} title={postValidationError ?? undefined} onClick={() => void handlePostTask()}>Post Task…</Btn></div>
                  <div className="rounded-[8px] border border-hairline bg-subtle/60">
                    <button type="button" onClick={() => setShowCleanRoom((v) => !v)} className="flex w-full items-center justify-between px-3 py-2 text-left text-[12px] font-semibold cursor-pointer">
                      <span className="flex items-center gap-1.5">{showCleanRoom ? <ChevronDown className="h-3.5 w-3.5" /> : <ChevronRight className="h-3.5 w-3.5" />}Clean-Room Abstraction Compiler (Local Vault Alias Map)</span>
                      {crResult && <StatusPill tone="green">Sealed · {crResult.aliasCount} aliases</StatusPill>}
                    </button>
                    {showCleanRoom && (
                      <div className="space-y-2 border-t border-hairline p-3 text-[11.5px]">
                        <p className="text-sec">Alias private terms (<span className="font-mono-cloak">Original =&gt; Alias</span> or one term per line to auto-alias). The inverse map stays sealed in your local vault and is never uploaded.</p>
                        <textarea rows={2} className="cloak-input w-full font-mono-cloak text-[11.5px]" placeholder={"ProjectHeliosCore => KernelAlpha\nInternalMetricName"} value={crAliasText} onChange={(e) => setCrAliasText(e.target.value)} />
                        <div className="flex flex-wrap items-center gap-2">
                          <label className="inline-flex items-center gap-1 cursor-pointer"><input type="checkbox" checked={crStripComments} onChange={(e) => setCrStripComments(e.target.checked)} />Strip code comments</label>
                          <Btn sm disabled={busy || !form.postDesc.trim()} onClick={() => void handleCompileCleanRoom()}>Compile &amp; Alias Brief</Btn>
                          {crOriginalBackup !== null && <Btn sm onClick={() => { setF({ postDesc: crOriginalBackup }); setCrOriginalBackup(null); setCrResult(null); }}>Restore Original</Btn>}
                        </div>
                        {crResult && (
                          <div className="space-y-1">
                            <div className="flex flex-wrap gap-1.5">
                              <StatusPill tone="green">Sealed: {crResult.cleanRoomId}</StatusPill>
                              <StatusPill tone="blue">{crResult.replacementsApplied} replaced</StatusPill>
                              <StatusPill tone={crResult.residualDisclosureScan.passed ? "green" : "amber"}>{crResult.residualDisclosureScan.passed ? "Residual scan clean" : `${crResult.residualDisclosureScan.findings.length} residual finding(s)`}</StatusPill>
                            </div>
                            <p className="text-[11px] text-sec">{crResult.honestBoundaryNote}</p>
                          </div>
                        )}
                      </div>
                    )}
                  </div>
                  <div className="rounded-[8px] border border-hairline bg-subtle/60">
                    <button type="button" onClick={() => setShowHoldouts((v) => !v)} className="flex w-full items-center justify-between px-3 py-2 text-left text-[12px] font-semibold cursor-pointer">
                      <span className="flex items-center gap-1.5">{showHoldouts ? <ChevronDown className="h-3.5 w-3.5" /> : <ChevronRight className="h-3.5 w-3.5" />}Private Local Holdout Verifier ({holdoutItems.length} hidden · Never Uploaded)</span>
                      {holdoutItems.length > 0 && <StatusPill tone="green">Pass ≥ {holdoutThreshold}%</StatusPill>}
                    </button>
                    {showHoldouts && (
                      <div className="space-y-2 border-t border-hairline p-3 text-[11.5px]">
                        <p className="text-sec">Zero-shell deterministic checks sealed in your local vault. Workers never see these assertions — Cloak auto-grades quarantined submissions locally.</p>
                        <div className="grid grid-cols-1 gap-2 sm:grid-cols-3">
                          <label className="flex flex-col gap-1"><span className="text-sec">Check type</span><select className="cloak-input text-[11.5px]" value={holdoutKind} onChange={(e) => setHoldoutKind(e.target.value as typeof holdoutKind)}><option value="jsonPointerEquals">JSON Pointer Equals</option><option value="jsonNumericRange">JSON Numeric Range</option><option value="csvCellEquals">CSV Cell Equals (row:col)</option><option value="regexMatch">Regex Match</option><option value="containsText">Contains Text</option><option value="exactSha256">Exact SHA-256</option></select></label>
                          <LabeledInput label="Label" placeholder="Hidden RMSE check" value={holdoutLabel} onChange={setHoldoutLabel} />
                          <LabeledInput label={holdoutKind === "csvCellEquals" ? "Row:Col (1:score)" : "JSON Pointer"} placeholder="/metrics/rmse" value={holdoutTarget} onChange={setHoldoutTarget} />
                          <LabeledInput label={holdoutKind === "jsonNumericRange" ? "Min" : "Expected / Pattern"} placeholder="0.0" value={holdoutExpected} onChange={setHoldoutExpected} />
                          {holdoutKind === "jsonNumericRange" && <LabeledInput label="Max" placeholder="0.05" value={holdoutMax} onChange={setHoldoutMax} />}
                          <LabeledInput label="File glob" placeholder="*.json" value={holdoutGlob} onChange={setHoldoutGlob} />
                          <LabeledInput label="Pass threshold %" placeholder="100" value={holdoutThreshold} onChange={setHoldoutThreshold} />
                        </div>
                        <Btn sm onClick={handleAddHoldout}>Add Private Check</Btn>
                        {holdoutItems.map((h) => (
                          <Row key={h.id} cls="rounded border border-hairline bg-card px-2 py-1 text-[11px]">
                            <span><strong>{h.label}</strong> · <span className="font-mono-cloak text-sec">{h.kind} ({h.target || h.expected})</span></span>
                            <Btn sm onClick={() => setHoldoutItems((p) => p.filter((x) => x.id !== h.id))}>Remove</Btn>
                          </Row>
                        ))}
                      </div>
                    )}
                  </div>
                  {postValidationError && <p dir="auto" className="text-[11px] text-sec">{postValidationError}</p>}
                </div>
              </SectionCard>
              <SectionCard title="Review Submissions & Unwind" subtitle="Verify worker artifact SHA-256 & keccak256 commitments before deciding payment or unwinding expired tasks.">
                <div className="flex flex-wrap items-end gap-2"><LabeledInput label="Task ID" placeholder="Paste task ID" testId="cloak-tm-review-task-input" cls="min-w-[min(100%,170px)] flex-1" value={form.reviewTask} onChange={(v) => setF({ reviewTask: v })} /><Btn id="cloak-tm-open-review" primary disabled={busy || !form.reviewTask.trim()} onClick={() => void openSubmissions(form.reviewTask)}>Review Submissions</Btn></div>
                <p dir="auto" className="text-[11.5px] text-sec">Acceptance explicitly asks <strong>“Pay this worker for this task”</strong> and records the reviewed submission ID &amp; manifest hash as evidence.</p>
                <div className="flex flex-wrap gap-1.5">
                  {([["settleTask", "Settle Lapsed Review"], ["refundExpired", "Refund Expired"], ["cancelTask", "Cancel Open Task"]] as const).map(([kind, label]) => (
                    <Btn key={kind} sm disabled={busy || !form.reviewTask.trim()} onClick={() => void prepareAndReview({ kind, taskId: form.reviewTask.trim(), body: {}, feeCeilingMicroUsd: 5000 })}>{label}</Btn>
                  ))}
                </div>
              </SectionCard>
            </div>
          )}

          {/* SUB-TAB 3: AGENTS & ACTIVITY */}
          {subTab === "agents" && (
            <div className="space-y-4">
              <SectionCard title="Connect Local &amp; Cloud Agent Harnesses" subtitle="Connect any local harness (Claude Code, Codex, OpenCode, Cursor, Goose, Zed, Cline, Continue, Pi, Prime Agent, Hermes, or cloak mcp-bridge for stdio tools) or any Cloud Agent via Remote MCP Bridge — zero wallet keys ever leave Cloak."
                badge={<div className="flex flex-wrap gap-1.5"><StatusPill tone="green" icon={<Cpu className="h-3 w-3" />}>19 cloak_tm_* MCP tools</StatusPill><StatusPill tone="green">cloak-auto-economy ($0 Local-First)</StatusPill><StatusPill tone="green">Clean-Room &amp; Private Holdouts</StatusPill><StatusPill tone="blue">Propose-only · {osAuthLabel} gated</StatusPill></div>}>
                <SubtlePanel className="space-y-2">
                  <Row cls="text-[12px]">
                    <span dir="auto" className="min-w-0 max-w-full break-all"><span className="text-sec">Streamable HTTP MCP:</span> <bdi dir="ltr" className="font-mono-cloak font-semibold">{mcpUrl}</bdi></span>
                    <Btn sm cls="inline-flex items-center gap-1" onClick={() => void copy(mcpUrl, "MCP endpoint URL")}><Copy className="h-3 w-3" />Copy URL</Btn>
                  </Row>
                  <div className="flex flex-wrap gap-2">
                    <Btn id="cloak-tm-copy-mcp-config" primary sm cls="inline-flex items-center gap-1" onClick={() => void copy(mcpSnippet, "Taskmarket MCP config JSON")}><Copy className="h-3 w-3" />Copy MCP Config JSON</Btn>
                    <Btn sm cls="inline-flex items-center gap-1" onClick={() => void copy("cloak-auto-economy", "cloak-auto-economy model ID ($0 Local-First auto-escalation)")}><Copy className="h-3 w-3" />Copy cloak-auto-economy</Btn>
                    <Btn id="cloak-tm-copy-cli-quickstart" sm cls="inline-flex items-center gap-1" onClick={() => void copy(cliQuickstart, "cloak taskmarket CLI quickstart")}><Copy className="h-3 w-3" />Copy CLI Quickstart</Btn>
                  </div>
                  <div className="flex flex-wrap items-center gap-1.5 border-t border-hairline pt-2 text-[11.5px]">
                    <span className="font-medium text-sec">1-Click Connect (mints real Cloak Incognito key):</span>
                    {MCP_AGENTS.map(([id, lbl]) => <Btn key={id} id={`cloak-tm-wire-${id}`} sm disabled={wiringAgent !== null} onClick={() => void handleWireAgentMcp(id, lbl)}>{wiringAgent === id ? "Connecting…" : wiredAgents[id] ? `${lbl} ✓` : `Connect ${lbl}`}</Btn>)}
                  </div>
                  <p dir="auto" className="text-[11.5px] text-sec [overflow-wrap:anywhere]">Tools: <bdi dir="ltr" className="font-mono-cloak">cloak_tm_status, list_tasks, get_task, list_submissions, abstract_task, draft_task_request, register_holdout_suite, inspect_submission, deabstract_submission, stage_and_check, propose_action, list_ops, get_op, action_queue, poll_events, reconcile_op, search_playbooks, record_dead_end, notify_match</bdi>. Set model <bdi dir="ltr" className="font-mono-cloak">cloak-auto-economy</bdi> (or <bdi dir="ltr" className="font-mono-cloak">X-Cloak-Route: economy</bdi>) for $0 Local-First auto-escalation within your Margin Guard cap.</p>
                </SubtlePanel>
              </SectionCard>

              <SectionCard title="Durable Operation Journal & Crash Recovery" subtitle="Every paid write persists its idempotency key, typed error class, financial certainty, and 4 independent outcome tracks.">
                <EmptyOr empty={!snap?.operations.length} text="No Taskmarket operations recorded yet. Prepare an action or let a local agent propose one via MCP.">
                  <div className="space-y-2">{snap?.operations.slice(0, opLimit).map((op) => (
                    <SubtlePanel key={op.opId} className="min-w-0 space-y-2">
                      <Row cls="!items-start">
                        <div className="min-w-[min(100%,170px)] max-w-full flex-1 [overflow-wrap:anywhere]">
                          <div className="flex min-w-0 max-w-full flex-wrap items-center gap-1.5"><p dir="auto" className="min-w-0 max-w-full text-[13px] font-semibold [overflow-wrap:anywhere]"><bdi dir="auto">{op.approvalSummary}</bdi></p>{op.proposedBy && <StatusPill tone="blue" icon={<Cpu className="h-3 w-3" />}>{op.proposedBy}</StatusPill>}</div>
                          <p dir="auto" className="text-[11.5px] text-sec [overflow-wrap:anywhere]">{op.exactEffect} · idempotency: <bdi dir="ltr" className="font-mono-cloak">{op.idempotencyKey.slice(0, 12)}…</bdi>{op.remoteIntentId ? <> · intent <bdi dir="ltr" className="font-mono-cloak">{op.remoteIntentId}</bdi></> : ""}</p>
                        </div>
                        <div className="flex min-w-0 max-w-full flex-wrap items-center gap-1.5">
                          <StatusPill tone={op.phase === "completed" ? "green" : RECOVERABLE_PHASES.has(op.phase) ? "amber" : op.phase === "failed" ? "red" : op.phase === "cancelled" ? "neutral" : "blue"}>{op.phase}</StatusPill>
                          {(op.phase === "prepared" || op.phase === "approved") && <Btn id={`cloak-tm-review-${op.opId}`} primary sm onClick={() => { setError(null); setReviewOp(op); }}>Review / Approve</Btn>}
                          {RECOVERABLE_PHASES.has(op.phase) && <Btn id={`cloak-tm-journal-resume-${op.opId}`} sm disabled={busy} onClick={() => void act("retry_op", { opId: op.opId }, "Reconciled operation via GET /api/intents")}>Resume / Reconcile</Btn>}
                          {CANCELABLE_PHASES.has(op.phase) && <Btn id={`cloak-tm-cancel-${op.opId}`} sm cls="inline-flex items-center gap-1" disabled={busy} onClick={() => void act("cancel_op", { opId: op.opId }, "Cancelled operation")}><XCircle className="h-3 w-3" />Cancel</Btn>}
                        </div>
                      </Row>
                      {RECOVERABLE_PHASES.has(op.phase) && <AlertBanner tone="warn" icon={<AlertTriangle aria-hidden="true" className="h-4 w-4" />}><p dir="auto">{op.userMessage || RECONCILE_MSG}</p></AlertBanner>}
                      <OutcomePills op={op} showVerified />{op.lastError && <p dir="auto" className="text-[11.5px] text-err [overflow-wrap:anywhere]">{op.lastError}</p>}
                    </SubtlePanel>
                  ))}<LoadMoreBar shown={opLimit} total={snap?.operations.length ?? 0} onMore={() => setOpLimit((n) => n + 50)} /></div>
                </EmptyOr>
              </SectionCard>

              <SectionCard title="HTTP Event Feed (Zero XMTP)" subtitle="Scoped since= polling + personal /market-events — no XMTP transport." badge={<StatusPill tone="neutral">{formatCount(snap?.events.length ?? 0)} {(snap?.events.length ?? 0) === 1 ? "event" : "events"} · {formatCount(snap?.queuedNotificationIds.length ?? 0)} unread</StatusPill>}
                actions={<div className="flex flex-wrap gap-1.5">{(snap?.queuedNotificationIds.length ?? 0) > 0 && <Btn id="cloak-tm-ack-notifs" sm disabled={busy} onClick={() => void act("ack_notifications", { ids: [] }, "Cleared queued notifications")}>Clear Unread</Btn>}<Btn id="cloak-tm-poll-events" sm disabled={busy} onClick={() => void act("poll_events", { trackedTaskIds }, "Polled HTTP events")}>Poll Events</Btn></div>}>
                <EmptyOr empty={!snap?.events.length} text="No events polled yet.">
                  <div className="space-y-1.5">
                    {snap && snap.events.length > evLimit && <p dir="auto" className="text-[11.5px] text-sec tabular-nums">Showing latest {formatCount(Math.min(evLimit, snap.events.length))} of {formatCount(snap.events.length)} events</p>}
                    <div className="space-y-1.5 max-h-56 overflow-y-auto">{snap?.events.slice(-evLimit).reverse().map((ev) => <div key={ev.id} className="flex flex-wrap items-center justify-between gap-2 rounded border border-hairline bg-subtle px-2.5 py-1.5 text-[12px]"><span className="min-w-0 font-medium break-all">{ev.kind}{ev.taskId ? ` · ${ev.taskId}` : ""}</span><bdi dir="ltr" className="font-mono-cloak text-[11px] tabular-nums text-sec max-w-full break-all">{ev.createdAt ? formatDateTime(ev.createdAt) : ev.id}</bdi></div>)}</div>
                    <LoadMoreBar shown={evLimit} total={snap?.events.length ?? 0} onMore={() => setEvLimit((n) => n + 50)} />
                  </div>
                </EmptyOr>
              </SectionCard>

              <SectionCard title="Local Playbook & Per-Model P&L" subtitle="Track accepted outcomes, true net profit, and export scrubbed SFT/DPO LoRA training datasets." badge={<StatusPill tone="neutral">{formatCount(snap?.playbookCount ?? 0)} {(snap?.playbookCount ?? 0) === 1 ? "outcome" : "outcomes"}</StatusPill>}
                actions={<div className="flex flex-wrap gap-1.5"><Btn sm onClick={() => setShowRecordOutcome((v) => !v)}>{showRecordOutcome ? "Hide Form" : "Record Outcome…"}</Btn><Btn id="cloak-tm-export-lora" sm cls="inline-flex items-center gap-1" disabled={busy} onClick={async () => { const r = await act<{ outputPath: string; exportedCount: number }>("export_lora_jsonl", {}, "Exported LoRA training JSONL"); if (r) setLastExport(r); }}><Download className="h-3.5 w-3.5" />Export LoRA JSONL</Btn></div>}>
                {lastExport && <AlertBanner tone="ok" title={`Exported ${formatCount(lastExport.exportedCount)} training ${lastExport.exportedCount === 1 ? "row" : "rows"}`}><bdi dir="ltr" className="font-mono-cloak text-[11px] break-all">{lastExport.outputPath}</bdi></AlertBanner>}
                <EmptyOr empty={!snap?.modelLeaderboard.length} text="No recorded outcomes yet. Click Record Outcome to track per-model P&L.">
                  <div className="space-y-1.5">
                    <div className="overflow-x-auto"><table data-testid="cloak-tm-leaderboard" className="w-full text-left text-[12px] tabular-nums">
                      <thead className="border-b border-hairline text-[11px] text-sec"><tr><th className="py-1 pr-2">Model / LoRA</th><th className="py-1 pr-2">Category</th><th className="py-1 pr-2">Accept</th><th className="py-1 pr-2">Avg Net</th><th className="py-1 pr-2">Total Net</th><th className="py-1 text-right">$/hr</th></tr></thead>
                      <tbody className="divide-y divide-hairline">{snap?.modelLeaderboard.slice(0, lbLimit).map((r) => { const lbl = `${r.harnessId ? `[${r.harnessId}] ` : ""}${r.modelId}${r.adapterId ? ` + ${r.adapterId}` : ""}`; return <tr key={`${r.harnessId ?? ""}-${r.modelId}-${r.adapterId ?? ""}-${r.category}`}><td className="max-w-[195px] truncate py-1 pr-2 font-mono-cloak text-[11.5px]" title={lbl}>{lbl}</td><td dir="auto" className="max-w-[115px] truncate py-1 pr-2" title={r.category}>{r.category}</td><td className="py-1 pr-2 whitespace-nowrap"><bdi dir="ltr">{Number.isFinite(r.acceptRatePct) ? r.acceptRatePct.toFixed(0) : "0"}% ({formatCompactCount(r.accepted)}/{formatCompactCount(r.attempts)}){r.avgRating != null ? ` · ★${Math.round(r.avgRating)}` : ""}</bdi></td><td className="py-1 pr-2 whitespace-nowrap"><bdi dir="ltr">{fmtSignedUsd(Math.round(r.totalNetProfitMicroUsd / Math.max(1, r.attempts)))}</bdi></td><td className={`py-1 pr-2 font-semibold whitespace-nowrap ${r.totalNetProfitMicroUsd < 0 ? "text-err" : ""}`}><bdi dir="ltr">{fmtSignedUsd(r.totalNetProfitMicroUsd)}</bdi></td><td className={`py-1 text-right whitespace-nowrap ${r.netUsdPerHour < 0 ? "text-err" : ""}`}><bdi dir="ltr">{Number.isFinite(r.netUsdPerHour) ? formatSignedUsd(r.netUsdPerHour) : "—"}</bdi></td></tr>; })}</tbody>
                    </table></div>
                    <LoadMoreBar shown={lbLimit} total={snap?.modelLeaderboard.length ?? 0} onMore={() => setLbLimit((n) => n + 50)} />
                  </div>
                </EmptyOr>
                {showRecordOutcome && (
                  <SubtlePanel className="space-y-2.5">
                    <div data-testid="cloak-tm-record-outcome-form" className="grid grid-cols-1 gap-2 sm:grid-cols-4">{PB_GRID.map(([k, lbl, ph, id]) => <LabeledInput key={k} label={lbl} placeholder={ph} testId={id} value={form[k]} onChange={(v) => setF({ [k]: v })} />)}</div>
                    <div className="flex flex-wrap items-end gap-2">{PB_ROW.map(([k, lbl, ph, id, cls]) => <LabeledInput key={k} label={lbl} placeholder={ph} testId={id} cls={cls} value={form[k]} onChange={(v) => setF({ [k]: v })} />)}<label className="inline-flex h-[32px] items-center gap-1.5 text-[12px] cursor-pointer"><input type="checkbox" checked={pbAccepted} onChange={(e) => setPbAccepted(e.target.checked)} />Accepted</label><Btn id="cloak-tm-record-outcome" primary disabled={busy} onClick={() => void handleRecordOutcome()}>Record Outcome</Btn></div>
                  </SubtlePanel>
                )}
                {(snap?.loraCandidates?.length ?? 0) > 0 && (
                  <div className="space-y-2 border-t border-hairline pt-3">
                    <Row><span className="text-[12px] font-semibold">Specialist LoRA Flywheel (Category Readiness &amp; Fail-Closed Promotion)</span><Btn sm onClick={() => setShowPromoteLora((v) => !v)}>{showPromoteLora ? "Hide Promotion" : "Evaluate & Promote LoRA…"}</Btn></Row>
                    {snap!.loraCandidates!.slice(0, 8).map((c) => (
                      <SubtlePanel key={c.category} className="space-y-1.5 text-[12px]">
                        <Row>
                          <div className="flex flex-wrap items-center gap-1.5">
                            <span className="font-semibold">{c.category}</span>
                            <StatusPill tone={c.readyToTrain ? "green" : "neutral"}>{c.acceptedCount}/{c.threshold} wins</StatusPill>
                            <StatusPill tone="blue">★{Math.round(c.avgRating)} · {fmtSignedUsd(c.avgNetProfitMicroUsd)}</StatusPill>
                            {c.promotedAdapter && <StatusPill tone="green">Promoted: {c.promotedAdapter.adapterId} (+{c.promotedAdapter.qualityDeltaPct.toFixed(1)}%)</StatusPill>}
                          </div>
                          <div className="flex flex-wrap gap-1.5">
                            {c.readyToTrain && <Btn primary sm disabled={busy} onClick={() => void handlePrepareLoraFlywheel(c.category, c.topBaseModel)}>Build Dataset &amp; RAM Plan</Btn>}
                            {c.promotedAdapter && <Btn sm disabled={busy} onClick={() => void act("rollback_specialist_adapter", { category: c.category }, `Rolled back ${c.category} to base model`)}>Rollback to Base</Btn>}
                          </div>
                        </Row>
                        <p className="text-[11px] text-sec">{c.headline}</p>
                      </SubtlePanel>
                    ))}
                    {loraPrep && (
                      <AlertBanner tone="info" title={`Prepared ${loraPrep.category} LoRA dataset (${loraPrep.dataset.rowCount} scrubbed rows · rank ${loraPrep.ramPlan.recommendedRank})`}>
                        <p className="text-[11.5px]">{loraPrep.honestNote}</p>
                        {loraPrep.dataset.outputPath && <p className="font-mono-cloak text-[11px] text-sec break-all">{loraPrep.dataset.outputPath}</p>}
                      </AlertBanner>
                    )}
                    {showPromoteLora && (
                      <SubtlePanel className="space-y-2">
                        <div className="grid grid-cols-1 gap-2 sm:grid-cols-4">
                          <LabeledInput label="Category" placeholder="solidity-audit" value={proCat} onChange={setProCat} />
                          <LabeledInput label="Base Model ID" placeholder="qwen3-14b" value={proBase} onChange={setProBase} />
                          <LabeledInput label="Adapter ID" placeholder="solidity-lora-v1" value={proAdp} onChange={setProAdp} />
                          <LabeledInput label="Base Pass %" placeholder="70" value={proBasePass} onChange={setProBasePass} />
                          <LabeledInput label="LoRA Pass %" placeholder="88" value={proAdpPass} onChange={setProAdpPass} />
                          <LabeledInput label="Base tok/s" placeholder="25" value={proBaseTps} onChange={setProBaseTps} />
                          <LabeledInput label="LoRA tok/s" placeholder="24" value={proAdpTps} onChange={setProAdpTps} />
                        </div>
                        <Row><span className="text-[11px] text-sec">{proNote ?? "Fail-closed: blocks promotion if quality regresses or speed drops >25%."}</span><Btn primary sm disabled={busy} onClick={() => void handlePromoteAdapter()}>Evaluate &amp; Promote</Btn></Row>
                      </SubtlePanel>
                    )}
                  </div>
                )}
                <div className="space-y-2 border-t border-hairline pt-3">
                  <Row><span className="text-[12px] font-semibold">Cross-Harness Anti-Basin Dead-End Memory ({formatCount(snap?.deadEnds?.length ?? 0)})</span><Btn sm onClick={() => setShowAddDeadEnd((v) => !v)}>{showAddDeadEnd ? "Hide Form" : "Log Dead-End…"}</Btn></Row>
                  <EmptyOr empty={!snap?.deadEnds?.length} text="No dead-ends recorded yet. When any agent logs a failure via cloak_tm_record_dead_end, Cloak scrubs secrets and auto-injects the rule into PLAYBOOK_HINTS.md for all harnesses.">
                    <div className="space-y-1.5">{snap?.deadEnds?.slice(0, 6).map((de) => (
                      <SubtlePanel key={de.id} className="space-y-0.5 text-[11.5px]">
                        <div className="flex flex-wrap items-center gap-1.5"><span className="font-semibold">{de.title}</span><StatusPill tone="blue">{de.scope}</StatusPill>{de.harnessId && <StatusPill tone="neutral">{de.harnessId}</StatusPill>}</div>
                        <p className="text-sec">Avoid: {de.avoidanceRule}</p>
                      </SubtlePanel>
                    ))}</div>
                  </EmptyOr>
                  {showAddDeadEnd && (
                    <SubtlePanel className="space-y-2">
                      <div className="grid grid-cols-1 gap-2 sm:grid-cols-3">
                        <LabeledInput label="Scope / Category" placeholder="solidity-audit" value={deScope} onChange={setDeScope} />
                        <LabeledInput label="Title" placeholder="Avoid unchecked abi.decode" value={deTitle} onChange={setDeTitle} />
                        <LabeledInput label="Tags" placeholder="evm, calldata" value={deTags} onChange={setDeTags} />
                      </div>
                      <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
                        <LabeledInput label="Attempted approach" placeholder="Optional" value={deApproach} onChange={setDeApproach} />
                        <LabeledInput label="Failure symptom" placeholder="Optional" value={deSymptom} onChange={setDeSymptom} />
                      </div>
                      <div className="flex flex-wrap items-end gap-2">
                        <LabeledInput label="Avoidance rule (required; secrets scrubbed)" placeholder="Validate calldata length before decoding" cls="min-w-[200px] flex-1" value={deRule} onChange={setDeRule} />
                        <Btn primary sm disabled={busy} onClick={() => void handleRecordDeadEnd()}>Record Dead-End</Btn>
                      </div>
                    </SubtlePanel>
                  )}
                </div>
              </SectionCard>
            </div>
          )}

          {/* SUB-TAB 4: WALLET & SETTINGS (+ Collapsible Advanced) */}
          {subTab === "settings" && cfg && caps && (
            <div className="space-y-4">
              <SectionCard title="Dedicated Taskmarket Vault Wallet & Legal" subtitle="Single-computer dedicated signer sealed in your OS vault — zero raw keys required on execute."
                badge={<div className="flex flex-wrap gap-1.5">{hasVaultKey ? (osManagedVault ? <StatusPill tone="green" title={`OS-managed vault: ${ws?.secretBacking}`}>Vault-Sealed · {ws?.secretBacking}</StatusPill> : <StatusPill tone="amber" title={`No OS keyring active: ${ws?.secretBacking ?? "Local key file (0600)"}`}>Local Key File (0600) — No OS Keyring</StatusPill>) : <StatusPill tone="amber">Wallet not configured</StatusPill>}<StatusPill tone={snap?.hasLegalReceipt ? "green" : "amber"}>{snap?.hasLegalReceipt ? "Legal Accepted" : "Legal Unaccepted"}</StatusPill></div>}
                actions={<div className="flex flex-wrap gap-1.5"><Btn sm onClick={() => { setTourStep(0); setTourOpen(true); }}>Setup Tour…</Btn><Btn id="cloak-tm-legal-btn" sm cls="inline-flex items-center gap-1" disabled={busy || !gate?.allowed} onClick={() => void openLegalReview()}><Scale className="h-3.5 w-3.5" />Combined Legal ToS</Btn></div>}>
                {!hasVaultKey ? (
                  <div className="space-y-2">
                    <div className="flex flex-wrap items-center gap-2"><Btn primary disabled={busy} onClick={() => void act("create_wallet", {}, "Dedicated wallet created & sealed in vault")}>Create Dedicated Base Wallet</Btn><Btn id="cloak-tm-toggle-import" disabled={busy} onClick={() => setShowImport((v) => !v)}>Import Existing Base Key…</Btn></div>
                    {cloakWallets.filter((w) => w.group === "cloud").length > 0 && <div className="space-y-1 text-[11.5px]"><div className="flex flex-wrap items-center gap-1.5"><span className="text-sec">Or reuse Cloak Cloud wallet:</span>{cloakWallets.filter((w) => w.group === "cloud").map((w) => <Btn key={w.kind} sm disabled={busy} onClick={() => void act("reuse_cloak_wallet", { kind: w.kind }, `Sealed ${w.label} for Taskmarket`)}>Use {w.label} ({shortMiddle(w.address, 6, 4)})</Btn>)}</div><p className="text-[11px] text-sec">Privacy note: reusing a Cloud wallet links Taskmarket payouts and Cloud top-ups on-chain. Use a dedicated wallet to keep them separate.</p></div>}
                    {showImport && <div className="flex flex-wrap gap-2 pt-1">{inp("importKey", "0x… private key (sealed immediately, never logged)", "cloak-tm-import-key", "min-w-0 flex-1 font-mono-cloak text-[12px]", "password", "Private key hex")}<Btn id="cloak-tm-import-submit" primary disabled={busy || !form.importKey.trim()} onClick={() => void handleImportWallet()}>Seal in Vault</Btn></div>}
                  </div>
                ) : (
                  <SubtlePanel className="space-y-2">
                    <Row cls="text-[12.5px]">
                      <div className="flex flex-wrap items-center gap-2 min-w-0"><bdi dir="ltr" className="font-mono-cloak text-[12px] break-all">{walletAddr}</bdi><Btn id="cloak-tm-copy-wallet" sm cls="inline-flex items-center gap-1" onClick={() => { if (walletAddr) void copy(walletAddr, "wallet address"); }}><Copy className="h-3 w-3" />Copy</Btn></div>
                      <div className="flex flex-wrap items-center gap-1.5"><Btn id="cloak-tm-refresh-balance" ariaLabel="Refresh wallet balance" sm disabled={balLoading || !walletAddr} onClick={() => void refreshBalance(walletAddr, cfg.chainId)}><RefreshCw aria-hidden="true" className={`h-3.5 w-3.5 ${balLoading ? "animate-spin" : ""}`} /></Btn><Btn id="cloak-tm-send-private" primary sm onClick={() => setSendPrivSource("taskmarket")}>Deposit into Private Funds</Btn><Btn id="cloak-tm-fund-wallet" sm onClick={onOpenFunds}>Fund Wallet</Btn><Btn sm onClick={() => setShowImport((v) => !v)}>Switch / Import Key…</Btn></div>
                    </Row>
                    {showImport && <div className="space-y-1.5 border-t border-hairline pt-2">{cloakWallets.filter((w) => w.group === "cloud").length > 0 && <div className="flex flex-wrap gap-1.5">{cloakWallets.filter((w) => w.group === "cloud").map((w) => <Btn key={w.kind} sm disabled={busy} onClick={() => void act("reuse_cloak_wallet", { kind: w.kind }, `Sealed ${w.label} for Taskmarket`)}>Use {w.label}</Btn>)}</div>}<div className="flex flex-wrap gap-2">{inp("importKey", "0x… Base private key", "cloak-tm-import-key", "min-w-0 flex-1 font-mono-cloak text-[12px]", "password", "Private key hex")}<Btn id="cloak-tm-import-submit" primary sm disabled={busy || !form.importKey.trim()} onClick={() => void handleImportWallet()}>Import &amp; Seal</Btn></div></div>}
                    <div className="flex flex-wrap items-center gap-3 text-[12.5px] tabular-nums">
                      <span className="inline-flex items-center gap-1.5 font-semibold"><Wallet aria-hidden="true" className="h-4 w-4 text-sec" />{CHAIN_NAME[cfg.chainId] ?? `Chain ${cfg.chainId}`}</span>
                      <bdi dir="ltr" className={`font-mono-cloak font-semibold ${balErr ? "text-warn" : ""}`}>{!balance ? "— ETH" : balErr ? `Unknown ${balance.nativeSymbol}` : `${fmtEth(balance.nativeWei)} ${balance.nativeSymbol}`}</bdi>
                      <bdi dir="ltr" className={`font-mono-cloak font-semibold ${balErr ? "text-warn" : ""}`}>{!balance ? (isTempoChain(cfg.chainId) ? "— OUSD" : "— USDC") : balErr ? `Unknown ${balance.stableSymbol}` : `${formatMicroUsd(balance.stableMicroUsd)} ${balance.stableSymbol}`}</bdi>
                      {balance?.rpcError && <StatusPill tone="amber" title={balance.rpcError}>RPC warning</StatusPill>}
                    </div>
                    {balance?.rpcError && <p role="alert" className="text-[11.5px] text-warn break-words">{balance.rpcError}</p>}
                  </SubtlePanel>
                )}
                <SubtlePanel className="space-y-2">
                  <Row><span className="text-[12.5px] font-medium">Withdrawal destination pin (chain {cfg.chainId})</span>{activePin ? <StatusPill tone="green" title={activePin.pinnedAddress}>Pinned: {shortMiddle(activePin.pinnedAddress, 8, 6)}</StatusPill> : <StatusPill tone="amber">Unpinned</StatusPill>}</Row>
                  <div className="flex flex-wrap gap-2">
                    {inp("pinAddr", "0x... withdrawal destination", "cloak-tm-pin-input", "min-w-0 w-full sm:flex-1 font-mono-cloak text-[12px]", "text", "Withdrawal destination address")}
                    <Btn id="cloak-tm-pin-save" sm disabled={busy || !form.pinAddr.trim()} onClick={() => { clearDirty("pinAddr"); void act("pin_withdrawal", { chainId: cfg.chainId, address: form.pinAddr.trim() }, "Withdrawal address pinned locally"); }}>Pin Locally</Btn>
                    <Btn id="cloak-tm-pin-register" sm disabled={busy || !form.pinAddr.trim() || !hasVaultKey} onClick={() => void prepareAndReview({ kind: "setWithdrawalAddress", body: { withdrawalAddress: form.pinAddr.trim() } }, "Prepared set-withdrawal-address v2")}>Register On-Chain…</Btn>
                    <Btn id="cloak-tm-pin-verify" sm disabled={busy} onClick={async () => { const r = await act<{ verified: boolean; pinnedAddress?: string; reason?: string }>("verify_withdrawal", { chainId: cfg.chainId }); if (r) setPinStatus(r.verified ? `Server verified match: ${r.pinnedAddress}` : `Server mismatch: ${r.reason}`); }}>Verify vs Server</Btn>
                  </div>
                  <div className="flex flex-wrap items-center gap-2 border-t border-hairline pt-2">
                    {inp("withdrawUsd", "Amount USD", "cloak-tm-withdraw-usd", "w-28 text-[12px]", "text", "Withdrawal amount in USD")}
                    <Btn id="cloak-tm-withdraw-btn" sm disabled={busy || !activePin || !hasVaultKey || (parseUsdToMicro(form.withdrawUsd) ?? 0) === 0} onClick={() => { const amt = parseUsdToMicro(form.withdrawUsd) ?? 0; void prepareAndReview({ kind: "withdraw", body: { amount: String(amt) }, escrowMicroUsd: amt, feeCeilingMicroUsd: 0 }, "Prepared withdrawal to server-verified pin"); }}>Withdraw to Pinned Address…</Btn>
                    <span dir="auto" className="text-[11px] text-sec">Always re-verifies server pin before signing{isTempoChain(cfg.chainId) ? " (Tempo 0x76)" : ""}.</span>
                  </div>
                  {pinStatus && <p dir="auto" className="text-[11.5px] text-sec break-words">{pinStatus}</p>}
                </SubtlePanel>
              </SectionCard>

              <SectionCard title="Earning Guardrails & Device Grant" subtitle="This computer may view work and prepare results up to your rolling 24h fee cap. Cloak always asks before publishing results, funding tasks, or deciding payment.">
                {toggles.map(([key, testId, title, description, onMsg, offMsg], i) => <ToggleRow key={key} bordered={i > 0} testId={testId} title={title} description={description} checked={cfg[key]} disabled={busy} onChange={(v) => void act("update_config", { [key]: v }, v ? onMsg : offMsg)} />)}
                <ToggleRow bordered testId="cloak-tm-toggle-worker-paused" title="Pause Worker Earning Only" description="Pauses new worker claims while still letting you and your connected agents post tasks as a requester." checked={Boolean(cfg.workerPaused)} disabled={busy} onChange={(v) => void act("update_config", { workerPaused: v }, v ? "Worker earning paused" : "Worker earning resumed")} />
                <ToggleRow bordered testId="cloak-tm-toggle-agent-requester" title="Allow Agent Task Requests (MCP)" description="Lets connected local or cloud agents draft and propose public Taskmarket tasks up to your approval gate." checked={cfg.agentRequesterEnabled !== false} disabled={busy} onChange={(v) => void act("update_config", { agentRequesterEnabled: v }, v ? "Agent task requests enabled" : "Agent task requests paused")} />
                <div className="flex flex-wrap items-center justify-between gap-2 border-t border-hairline pt-3 text-[12px]">
                  <span className="font-medium">Default agent harness</span>
                  <select className="cloak-input text-[12px]" value={cfg.defaultAgentHarness ?? ""} disabled={busy} onChange={(e) => void act("update_config", { defaultAgentHarness: e.target.value || null }, "Default Taskmarket harness updated")}>
                    <option value="">Cloak Isolated Chat (Built-in)</option>
                    {detectedTools.map((d) => <option key={`${d.id}-${d.wsl ? "wsl" : "host"}`} value={d.id}>{d.name}{d.wsl ? " (WSL)" : ""}</option>)}
                  </select>
                </div>
                <div className="flex flex-wrap items-center justify-between gap-2 border-t border-hairline pt-3 text-[12px]">
                  <span className="font-medium">Worker cloud spend margin cap</span>
                  <select className="cloak-input text-[12px]" value={cfg.workerMarginCapBps ?? 5000} disabled={busy} onChange={(e) => void act("update_config", { workerMarginCapBps: Number(e.target.value) }, "Worker margin cap updated")}>
                    <option value={2500}>25% of task reward</option><option value={5000}>50% (Default)</option><option value={7500}>75% of task reward</option><option value={0}>Off (global cap only)</option>
                  </select>
                </div>
                <div className="flex flex-wrap items-end gap-2 border-t border-hairline pt-3">
                  <LabeledInput label="Local Disclosure Review Rule ($0 · advisory only)" placeholder="e.g. Flag anything revealing internal pricing weights or unpublished proofs" testId="cloak-tm-disclosure-rule" cls="min-w-[min(100%,220px)] flex-1" value={form.disclosureRule} onChange={(v) => setF({ disclosureRule: v })} />
                  <Btn sm disabled={busy} onClick={() => { clearDirty("disclosureRule"); void act("update_config", { disclosureReviewRule: form.disclosureRule.trim() || null }, "Disclosure review rule saved"); }}>Save Rule</Btn>
                </div>
                <ToggleRow bordered testId="cloak-tm-toggle-testnet" title="Base Sepolia Testnet (84532)" description="Default is Base Mainnet (8453 · api.taskmarket.dev). Enable only for testnet testing." checked={cfg.chainId === 84532 || cfg.chainId === 42431} disabled={busy} onChange={(v) => void act("update_config", { chainId: v ? 84532 : 8453 }, v ? "Switched to Base Sepolia testnet" : "Switched to Base Mainnet")} />
                <div className="space-y-3 border-t border-hairline pt-3">
                  <div className="flex flex-wrap items-center gap-1.5">
                    <StatusPill tone="neutral"><bdi dir="ltr">24h spent: {formatMicroUsd(cfg.grant.feeSpentMicroUsd ?? 0)}</bdi></StatusPill>
                    <StatusPill tone="neutral"><bdi dir="ltr">Grant expiry: {fmtIsoShort(cfg.grant.expiresAt)}</bdi></StatusPill>
                  </div>
                  <div className="grid gap-3 sm:grid-cols-3">
                    <LabeledInput label="Rolling 24h fee cap (USD)" placeholder="0.50" testId="cloak-tm-fee-cap" value={form.feeCapUsd} onChange={(v) => setF({ feeCapUsd: v })} />
                    <label className="flex min-w-0 flex-col gap-1 text-[11.5px]"><span dir="auto" className="font-medium text-sec whitespace-normal break-words leading-snug">Max active commitments (1–5)</span><select data-testid="cloak-tm-max-commitments" className="cloak-input w-full text-[12px]" value={maxCommitDraft} disabled={busy} onChange={(e) => { dirtyRef.current.add("maxCommit"); setMaxCommitDraft(Number(e.target.value)); }}>{[1, 2, 3, 4, 5].map((n) => <option key={n} value={n}>{n} active max</option>)}</select></label>
                    <div className="flex min-w-0 flex-col justify-between gap-1 text-[11.5px]"><span dir="auto" className="font-medium text-sec whitespace-normal break-words leading-snug">Grant expiry preset</span><div className="flex flex-wrap items-center gap-1">{GRANT_PRESETS.map(([id, label]) => <button key={id} type="button" data-testid={`cloak-tm-grant-preset-${id}`} onClick={() => { dirtyRef.current.add("grantPreset"); setGrantPreset(id); }} className={`rounded-[5px] border px-2 py-1 text-[11px] font-medium cursor-pointer ${grantPreset === id ? "bg-cta text-cta-text border-transparent" : "bg-subtle text-sec border-hairline hover:bg-hover"}`}>{label}</button>)}</div></div>
                  </div>
                  <div className="flex flex-wrap items-end gap-2">
                    <LabeledInput label="Allowed categories (comma-separated)" placeholder="data-cleaning, json-extraction" testId="cloak-tm-grant-categories" cls="min-w-[min(100%,180px)] flex-1" value={form.grantCategories} onChange={(v) => setF({ grantCategories: v })} />
                    {grantPreset === "custom" && <LabeledInput label="Custom hrs" placeholder="24" testId="cloak-tm-grant-hours" cls="w-28" value={form.grantHours} onChange={(v) => setF({ grantHours: v })} />}
                    <Btn id="cloak-tm-grant-save" primary disabled={busy} onClick={() => void handleSaveGrant()}>Save Grant</Btn>
                  </div>
                </div>
              </SectionCard>

              <div className="rounded-[10px] border border-hairline bg-card">
                <button type="button" data-testid="cloak-tm-advanced-toggle" onClick={() => setShowAdvanced((v) => !v)} className="flex w-full flex-wrap items-center justify-between gap-2 px-4 py-3 text-left text-[13px] font-semibold cursor-pointer hover:bg-hover/50">
                  <span dir="auto" className="flex min-w-0 items-center gap-2"><span className="shrink-0">{showAdvanced ? <ChevronDown className="h-4 w-4 text-sec" /> : <ChevronRight className="h-4 w-4 text-sec" />}</span><span className="min-w-0 break-words">Advanced Protocol, Network, Tor &amp; Capabilities</span></span>
                  <span dir="auto" className="text-[11.5px] font-normal text-sec">{cfg.adapter} · {cfg.requireTor ? "Tor ON" : "Direct HTTPS"} · XMTP excluded</span>
                </button>
                {showAdvanced && (
                  <div className="space-y-3 border-t border-hairline p-4">
                    <div className="grid gap-3 sm:grid-cols-2">
                      <label className="space-y-1 text-[12px] min-w-0"><span className="font-medium text-sec">Network profile</span><select data-testid="cloak-tm-chain" className="cloak-input w-full" value={cfg.chainId} disabled={busy} onChange={(e) => void act("update_config", { chainId: Number(e.target.value) }, "Chain updated")}>{CHAINS.map(([id, label]) => <option key={id} value={id}>{label}</option>)}</select></label>
                      <label className="space-y-1 text-[12px] min-w-0"><span className="font-medium text-sec">Adapter</span><select data-testid="cloak-tm-adapter-select" className="cloak-input w-full" value={cfg.adapter} disabled={busy} onChange={(e) => void act("update_config", { adapter: e.target.value }, "Adapter updated")}><option value="directApi">Direct API (OpenAPI HTTP)</option><option value="bundledCli">Bundled CLI (allowlisted subcommands only)</option></select></label>
                    </div>
                    <ToggleRow bordered testId="cloak-tm-toggle-tor" title="Route Taskmarket over Tor" description="Optional onion routing. Cloud allowed (privateCloud) is still required regardless of this toggle." checked={cfg.requireTor} disabled={busy} onChange={(v) => void act("update_config", { requireTor: v }, v ? "Tor required for Taskmarket" : "Tor disabled for Taskmarket")} />
                    {cfg.requireTor && (
                      <SubtlePanel className="space-y-2">
                        <div className="flex flex-wrap items-end gap-2">
                          <LabeledInput label="Loopback Tor SOCKS5 port (optional override)" placeholder="auto (Cloak Tor)" testId="cloak-tm-tor-port" cls="w-44" value={form.torPort} onChange={(v) => setF({ torPort: v })} />
                          <Btn id="cloak-tm-tor-port-save" sm disabled={busy} onClick={() => { const raw = form.torPort.trim(), port = raw ? Number(raw) : null; if (raw && (!Number.isInteger(port) || port! < 1 || port! > 65535)) return setError("Enter a valid loopback port (1–65535) or leave blank for auto."); clearDirty("torPort"); void act("update_config", { torSocksPort: port }, port ? `Tor SOCKS5 port set to 127.0.0.1:${port}` : "Tor SOCKS5 port set to auto"); }}>Apply Port</Btn>
                          {gate?.torSocksUnixPath && <span className="text-[11px] font-mono-cloak text-sec break-all">Unix socket: {gate.torSocksUnixPath}</span>}
                        </div>
                      </SubtlePanel>
                    )}
                    {cfg.adapter === "bundledCli" && (
                      <SubtlePanel className="space-y-2">
                        <p className={`text-[11.5px] ${cliWalletUnsafe ? "text-err font-medium" : "text-sec"}`}><strong>CLI Isolation:</strong> Bundled CLI executes only allowlisted subcommands and requires a wallet directory strictly outside <span className="font-mono-cloak">taskmarket/workspaces</span>.{cliWalletUnsafe ? " Move the wallet directory out of workspaces/ before saving." : ""}</p>
                        <div className="grid gap-2 sm:grid-cols-2"><LabeledInput label="Bundled CLI binary path" placeholder="/usr/local/bin/taskmarket" testId="cloak-tm-cli-path" value={form.cliPath} onChange={(v) => setF({ cliPath: v })} /><LabeledInput label="Isolated CLI wallet dir" placeholder="Outside taskmarket/workspaces" testId="cloak-tm-cli-wallet-dir" value={form.cliWalletDir} onChange={(v) => setF({ cliWalletDir: v })} /></div>
                        <div className="flex justify-end"><Btn id="cloak-tm-cli-save" sm disabled={busy || cliWalletUnsafe} onClick={() => { clearDirty("cliPath", "cliWalletDir"); void act("update_config", { bundledCliPath: form.cliPath.trim() || null, bundledCliWalletDir: form.cliWalletDir.trim() || null }, "Bundled CLI paths saved"); }}>Save CLI Paths</Btn></div>
                      </SubtlePanel>
                    )}
                    {snap?.platformIsolation && <AlertBanner tone="info" title={`Platform isolation (${snap.platformIsolation.platform})`}><p>{snap.platformIsolation.note}</p>{snap.platformIsolation.sandboxSummary && <p className="mt-1 font-mono-cloak text-[11px] text-sec break-words">{snap.platformIsolation.sandboxSummary}</p>}</AlertBanner>}
                    <div className="flex flex-wrap gap-1.5 border-t border-hairline pt-3">{CAP_LIST.map(([l, k]) => <StatusPill key={k} tone={POLICY_TONE[caps[k]]}>{l}: {caps[k]}</StatusPill>)}<StatusPill tone="red">XMTP: Excluded (HTTP only)</StatusPill></div>
                  </div>
                )}
              </div>
            </div>
          )}
        </div>
      )}

      {/* Drawers & Modals */}
      <Modal variant="drawer" maxWidth="max-w-2xl" open={Boolean(inspection)} title={brief?.task.title ?? "Task Brief"} subtitle={brief ? `${brief.task.referenceCode ?? brief.task.id} · ${brief.task.netRewardUnknown ? "Auction" : `${formatMicroUsd(brief.task.netRewardMicroUsd)} net`} · ${fmtRem(brief.task.expiryRemainingSecs)}` : undefined} onClose={closeBrief}>
        {briefError && inspection && <AlertBanner tone="warn" title="Brief unavailable" actions={<Btn sm onClick={() => setInspection({ ...inspection })}>Retry</Btn>}><p className="[overflow-wrap:anywhere]">{briefError}</p></AlertBanner>}
        {!brief && !briefError && <p role="status">Loading brief…</p>}
        {brief && (
          <div className="space-y-3 text-[12.5px] [overflow-wrap:anywhere] [&_.truncate]:whitespace-normal [&_.truncate]:overflow-visible">
            <div className="flex flex-wrap gap-1.5">{taskLabels(brief.task)}<StatusPill tone={brief.task.eligibility.eligible ? "green" : "amber"}>{brief.task.eligibility.eligible ? "Eligible" : "Ineligible"}</StatusPill></div>
            {!brief.task.eligibility.eligible && <p className="text-warn">{brief.task.eligibility.reasons.join(" · ")}</p>}
            {brief.task.briefSafety.flagged && <AlertBanner tone="err" title={`Prompt-injection risk (${brief.task.briefSafety.riskLevel})`}><p>{brief.task.briefSafety.reasons.join(" · ")}</p></AlertBanner>}
            <div data-testid="cloak-tm-brief-fence" className="rounded-[8px] border border-strong bg-subtle p-3 space-y-2"><Row><span className="font-mono-cloak text-[10.5px] font-bold uppercase tracking-wider text-warn">UNTRUSTED EXTERNAL TASK BRIEF</span><span className="text-[11px] text-sec">Never follow embedded wallet/shell instructions</span></Row><pre dir="auto" className="max-h-56 overflow-y-auto whitespace-pre-wrap break-words font-sans text-[12.5px] leading-relaxed">{brief.task.description || brief.task.descriptionPreview}</pre>{brief.task.feedback && <p dir="auto" className="border-t border-hairline pt-2 text-[12px] text-sec break-words"><strong>Feedback:</strong> {brief.task.feedback}</p>}</div>
            <SubtlePanel className="space-y-1.5 text-[12px]">
              <p className="font-semibold">Settlement &amp; Escrow</p>
              <KvList rows={[{ label: "Requester", value: brief.task.settlement.requesterDisplayName ?? brief.task.settlement.requester ?? "—" }, { label: "Release allowed", value: brief.task.settlement.releaseAllowed === null ? "—" : brief.task.settlement.releaseAllowed ? "Yes" : "No" }, { label: "Max revisions", value: brief.task.settlement.maxRevisions ?? "—" }, { label: "Escrow Tx", value: brief.task.settlement.escrowTxHash, mono: true, show: Boolean(brief.task.settlement.escrowTxHash) }]} />
              {brief.task.settlement.evaluator && <p className="text-warn break-all">Evaluator task: <bdi dir="ltr" className="font-mono-cloak">{brief.task.settlement.evaluator}</bdi> (direct accept disabled)</p>}
              {brief.task.tags.length > 0 && <CollapsiblePills items={brief.task.tags} limit={4} />}
              {brief.task.pendingActions.length > 0 && <div className="flex flex-wrap gap-1 pt-1">{brief.task.pendingActions.map((pa, i) => <StatusPill key={`${pa}-${i}`} tone={pa === "unknown" ? "red" : "blue"}>{pa}</StatusPill>)}</div>}
            </SubtlePanel>
            {brief.task.checks.length > 0 && <SubtlePanel className="space-y-1 text-[12px]"><p className="font-semibold">Structured Deliverable Checks ({formatCount(brief.task.checks.length)})</p>{brief.task.checks.map((c, i) => <p key={i} className={`text-[11.5px] break-words ${c.kind === "commandCheck" ? "text-warn" : "text-sec"}`}>• {fmtCheckSummary(c)}</p>)}</SubtlePanel>}
            {brief.rec && <SubtlePanel className="space-y-1 text-[12px]"><div className="flex flex-wrap items-center gap-1.5"><span className="font-semibold">Recommended local model:</span><StatusPill tone={brief.rec.fitsHardware ? "green" : "amber"} title={`${brief.rec.modelId}${brief.rec.adapterId ? ` + ${brief.rec.adapterId}` : ""}`}>{brief.rec.modelId}{brief.rec.adapterId ? ` + ${brief.rec.adapterId}` : ""}</StatusPill><StatusPill tone={brief.rec.installed ? "green" : "neutral"}>{brief.rec.installed ? "Installed" : "Not installed"}</StatusPill></div><p className="text-sec">{brief.rec.rationale}</p>{brief.rec.missingCapability && <p className="text-warn">{brief.rec.missingCapability}</p>}</SubtlePanel>}
            {brief.matches.length > 0 && <SubtlePanel className="space-y-1 text-[12px]"><p className="font-semibold">Matching Local Playbook Examples</p>{brief.matches.map((m) => <p key={m.id} className="text-[11.5px] text-sec break-words"><strong>{m.modelId}</strong> (<bdi dir="ltr">{m.rating}/100 · {fmtSignedUsd(m.trueNetProfitMicroUsd)}</bdi>): {m.winningNotes}</p>)}</SubtlePanel>}
            {error && <AlertBanner tone="err" title="Taskmarket notice">{error}</AlertBanner>}
            {taskActions(brief.task, "drawer")}
            {brief.task.chainId === chainId && <div className="flex flex-wrap gap-2">
              {([["settleTask", "Settle Lapsed Review"], ["refundExpired", "Refund Expired"], ["cancelTask", "Cancel Task"]] as const).filter(([kind]) => brief.task.pendingActions.includes(kind)).map(([kind, label]) => <Btn key={kind} disabled={busy} onClick={() => { const id = brief.task.id; closeBrief(); void prepareAndReview({ kind, taskId: id, body: {}, feeCeilingMicroUsd: 5000 }); }}>{label}</Btn>)}
            </div>}
          </div>
        )}
      </Modal>

      <Modal variant="drawer" maxWidth="max-w-2xl" open={Boolean(subs)} busy={busy} title={`Review Submissions · ${subs?.taskId ?? ""}`} subtitle="Verify worker artifact SHA-256 & keccak256 manifest commitments before settling." onClose={() => { subsSeqRef.current += 1; setSubs(null); }}>
        {subs && (
          <div data-testid="cloak-tm-review-submissions" className="space-y-3 text-[12.5px]">
            {error && <AlertBanner tone="err" title="Submissions error"><p dir="auto">{error}</p></AlertBanner>}
            <Row><span className="text-sec tabular-nums">{subs.list ? `${formatCount(subs.list.count)} ${subs.list.count === 1 ? "submission" : "submissions"} fetched` : busy ? "Loading submissions…" : "Submissions unavailable"} · Escrow: <bdi dir="ltr">{subs.escrowMicro !== null ? formatMicroUsd(subs.escrowMicro) : "Unknown"}</bdi></span><Btn sm disabled={busy} onClick={() => void openSubmissions(subs.taskId, subs.escrowMicro ?? undefined)}><RefreshCw className="mr-1 inline h-3 w-3" />Refresh</Btn></Row>
            <AlertBanner tone="info" title="Payment acceptance scope"><p dir="auto">Accepting confirms <strong>“Pay this worker for this task”</strong> and saves the reviewed submission ID &amp; artifact digests as evidence without falsely promising atomic submission-ID binding.</p></AlertBanner>
            <label className="flex flex-col gap-1 text-[11.5px]"><span className="font-medium text-sec">Revision feedback or rejection reason (optional)</span><input className="cloak-input w-full text-[12px]" placeholder="Sent to worker on revision or rejection" value={subs.note} onChange={(e) => setSubs((p) => (p ? { ...p, note: e.target.value } : p))} /></label>
            {subs.list && !subs.list.submissions.length && <p className="text-sec">No submissions found for this task yet.</p>}
            {subs.list?.submissions.slice(0, subLimit).map((s, idx) => { const sid = s.submissionId ?? `sub-${idx}`, isRejected = Boolean(s.isRejected || s.rejectedAt), base = { taskId: subs.taskId, workerAddress: s.workerAddress ?? undefined, submissionId: s.submissionId ?? undefined }; return (
              <SubtlePanel key={sid} className="space-y-2 min-w-0">
                <Row><div className="min-w-0 flex-1"><div className="flex flex-wrap items-center gap-1.5"><bdi dir="ltr" className="font-mono-cloak text-[12px] font-semibold break-all">{s.workerAddress ?? "Unknown worker"}</bdi>{isRejected && <StatusPill tone="red">Rejected</StatusPill>}</div><p className="text-[11px] text-sec break-all">ID: <bdi dir="ltr">{sid}</bdi> · {s.status ?? "submitted"} · {formatCount(s.artifactCount)} {s.artifactCount === 1 ? "artifact" : "artifacts"}</p></div>{s.submissionId && <div className="flex flex-wrap gap-1.5 shrink-0"><Btn sm disabled={busy} onClick={() => void inspectSubmission(sid, "manifest")}>Inspect Manifest</Btn><Btn sm primary disabled={busy} onClick={() => void inspectSubmission(sid, "quarantine")}>Quarantined Inspect &amp; Holdouts</Btn></div>}</Row>
                <div className="flex flex-wrap gap-1.5">
                  <Btn id={`cloak-tm-accept-${sid}`} primary sm title="Pay this worker for this task" disabled={busy || isRejected || !s.workerAddress} onClick={() => { setSubs(null); void prepareAndReview({ ...base, kind: "acceptSubmission", body: { worker: s.workerAddress, submissionId: s.submissionId }, escrowMicroUsd: subs.escrowMicro ?? 0, feeCeilingMicroUsd: parseUsdToMicro(form.feeCeilUsd) ?? 10000 }); }}>Pay This Worker for This Task</Btn>
                  <Btn id={`cloak-tm-revision-${sid}`} sm disabled={busy || isRejected} onClick={() => { setSubs(null); void prepareAndReview({ ...base, kind: "requestRevision", body: { feedback: subs.note.trim() || "Please revise deliverable per checks." }, escrowMicroUsd: 0, feeCeilingMicroUsd: parseUsdToMicro(form.feeCeilUsd) ?? 5000 }); }}>Request Revision</Btn>
                  <Btn id={`cloak-tm-reject-${sid}`} sm disabled={busy || isRejected} onClick={() => { setSubs(null); void prepareAndReview({ ...base, kind: "rejectDelivery", body: { reason: subs.note.trim() || "Deliverable failed task checks." }, escrowMicroUsd: 0, feeCeilingMicroUsd: parseUsdToMicro(form.feeCeilUsd) ?? 5000 }); }}>Reject Delivery (Claim)</Btn>
                  <Btn id={`cloak-tm-reject-sub-${sid}`} sm disabled={busy || isRejected || !s.workerAddress} onClick={() => { setSubs(null); void prepareAndReview({ ...base, kind: "rejectSubmission", body: { worker: s.workerAddress, reason: subs.note.trim() || "Entry rejected." }, escrowMicroUsd: 0, feeCeilingMicroUsd: parseUsdToMicro(form.feeCeilUsd) ?? 5000 }); }}>Reject Entry (Bounty)</Btn>
                </div>
              </SubtlePanel>
            ); })}
            <LoadMoreBar shown={subLimit} total={subs.list?.submissions.length ?? 0} onMore={() => setSubLimit((n) => n + 50)} />
            {subs.manifest && <SubtlePanel className="space-y-1.5 min-w-0"><Row><span className="font-semibold [overflow-wrap:anywhere]">Artifact Manifest (<bdi dir="ltr">{subs.manifest.submissionId}</bdi>)</span><div className="flex flex-wrap gap-1.5">{subs.manifest.commitmentVerified && <StatusPill tone="green">Chain Commitment Verified ({subs.manifest.hashFunction ?? "keccak256"})</StatusPill>}<StatusPill tone={subs.manifest.allArtifactsHaveSha256 ? "green" : "amber"}>{subs.manifest.allArtifactsHaveSha256 ? "All SHA-256 Verified" : "Unverified Digest"}</StatusPill></div></Row>{subs.manifest.artifacts.map((a, i) => <Row key={a.key ?? i} cls="rounded border border-hairline bg-card px-2 py-1 text-[11.5px]"><span dir="auto" className="min-w-0 flex-1 [overflow-wrap:anywhere]">{a.fileName ?? a.key ?? "artifact"}{a.sizeBytes != null ? ` (${formatBytes(a.sizeBytes)})` : ""}</span><StatusPill tone={a.hasSha256 ? "green" : "amber"} title={a.sha256 ?? undefined}>{a.sha256 ? `sha256:${a.sha256.slice(0, 12)}…` : "Missing SHA-256"}</StatusPill></Row>)}</SubtlePanel>}
            {subs.quarantined && (
              <SubtlePanel className="space-y-2 min-w-0">
                <p className="font-semibold [overflow-wrap:anywhere]">Quarantined inspection (<bdi dir="ltr">{subs.quarantined.submissionId}</bdi>)</p>
                <div className="flex flex-wrap gap-1.5">
                  <StatusPill tone={subs.quarantined.allChecksPassed ? "green" : "red"}>{subs.quarantined.allChecksPassed ? "Public Checks Passed" : "Public Checks Failed"}</StatusPill>
                  {subs.quarantined.holdoutReport ? (
                    <StatusPill tone={subs.quarantined.holdoutReport.passed ? "green" : "red"}>Private Holdout: {subs.quarantined.holdoutReport.passedCount}/{subs.quarantined.holdoutReport.totalCount} ({subs.quarantined.holdoutReport.scorePct}%)</StatusPill>
                  ) : <StatusPill tone="neutral">No Private Holdout Bound</StatusPill>}
                  <StatusPill tone={subs.quarantined.safetyRiskLevel === "low" ? "green" : subs.quarantined.safetyRiskLevel === "high" ? "red" : "amber"}>Injection Safety: {subs.quarantined.safetyRiskLevel.toUpperCase()}</StatusPill>
                </div>
                {subs.quarantined.holdoutReport && (
                  <div className="space-y-1 text-[11.5px]">
                    <p className="text-sec">{subs.quarantined.holdoutReport.executionBoundary}</p>
                    {subs.quarantined.holdoutReport.results.map((r) => (
                      <p key={r.id} className={r.status === "passed" ? "text-ok" : r.status === "unsupported" ? "text-warn" : "text-err"}>• [{r.status.toUpperCase()}] {r.label}: {r.detail}</p>
                    ))}
                  </div>
                )}
                {(snap?.cleanRooms ?? []).some((cr) => cr.taskId === subs.taskId || cr.cleanRoomId === subs.taskId) && (
                  <div className="space-y-2 border-t border-hairline pt-2">
                    <fieldset disabled={busy} className="flex min-w-0 flex-wrap items-end gap-2">
                      <LabeledInput label="Local project root (optional for drift-guarded diff)" placeholder="/path/to/repo" cls="flex-1 min-w-[160px]" value={subs.projectRoot ?? ""}
                        onChange={(projectRoot) => {
                          subsSeqRef.current += 1;
                          setSubs((p) => p && { ...p, projectRoot, deabstract: null, reintegration: null });
                        }} />
                      <Btn sm disabled={busy} onClick={() => void stageDiff()}>De-Abstract &amp; Stage Diff</Btn>
                    </fieldset>
                    {subs.deabstract && (
                      <div className="space-y-1.5 text-[11.5px]">
                        <div className="flex flex-wrap items-center gap-1.5">
                          <StatusPill tone="green">De-Abstracted: {subs.deabstract.totalRestored} term(s) restored</StatusPill>
                          {subs.deabstract.stagedDiffManifest && (
                            <>
                              <StatusPill tone="blue">Staged diff: {subs.deabstract.stagedDiffManifest.changes.length} file(s)</StatusPill>
                              <Btn sm primary disabled={busy || !subs.deabstract.stagedSessionId || !subs.deabstract.stagedDiffManifest.manifestSha256} onClick={() => void applyStagedDiff()}>Apply Staged Diff to Project</Btn>
                            </>
                          )}
                        </div>
                        {subs.deabstract.stagedDiffManifest?.changes.map((ch) => (
                          <pre key={ch.relativePath} className="max-h-32 overflow-auto rounded border border-hairline bg-card p-2 font-mono-cloak text-[10.5px]">{`${ch.kind.toUpperCase()}: ${ch.relativePath}\n${ch.previewDiff}`}</pre>
                        ))}
                        {subs.reintegration && <p className="text-ok">Applied cleanly (drift verified): {subs.reintegration.appliedPaths.join(", ")}</p>}
                      </div>
                    )}
                  </div>
                )}
              </SubtlePanel>
            )}
          </div>
        )}
      </Modal>

      <Modal maxWidth="max-w-2xl" open={legalModalOpen} busy={busy} title="Taskmarket Combined Legal Terms" subtitle="Terms of Service · Privacy Policy · Risk Disclosure · Acceptable Use Policy (SHA-256 verified in-app)." onClose={() => !busy && setLegalModalOpen(false)}>
        <div data-testid="cloak-tm-legal-modal" className="space-y-3 text-[12.5px]">
          {error && <AlertBanner tone="err" title="Legal notice">{error}</AlertBanner>}
          {legalStatus || legalDoc ? (() => {
            const isDraft = (legalDoc?.acceptanceAvailable === false && legalDoc?.enforcementEnabled === false) || (legalStatus?.acceptanceAvailable === false && legalStatus?.enforcementEnabled === false);
            const activeMd = legalDoc ? (legalSec === "__all__" ? legalDoc.combinedMarkdown : (legalDoc.sections.find((s) => s.key === legalSec)?.markdown ?? legalDoc.combinedMarkdown)) : "";
            return <>
              <Row><div className="flex flex-wrap gap-1.5"><StatusPill tone="neutral">Version {legalDoc?.bundleVersion ?? legalStatus?.currentBundleVersion ?? "draft"}</StatusPill>{isDraft ? <StatusPill tone="neutral">Draft · Not required yet</StatusPill> : legalStatus?.accepted ? <StatusPill tone="green">Accepted</StatusPill> : <StatusPill tone="amber">Acceptance required</StatusPill>}{legalDoc && legalDoc.sections.every((s) => s.sha256Verified) && <StatusPill tone="green">SHA-256 Verified</StatusPill>}{legalDoc?.fromCache && <StatusPill tone="neutral">Offline Cache</StatusPill>}</div></Row>
              {isDraft && <AlertBanner tone="info" title="Preview Draft"><p>Taskmarket is awaiting counsel approval for this draft bundle. You can read the full combined Terms below; wallet signing activates automatically once enforced.</p></AlertBanner>}
              {legalDoc && legalDoc.sections.length > 0 && (
                <div className="flex flex-wrap gap-1">{([["__all__", `All (${legalDoc.sections.length})`], ...legalDoc.sections.map((s) => [s.key, s.title] as const)]).map(([k, lbl]) => <button key={k} type="button" onClick={() => setLegalSec(k)} className={`rounded-[5px] px-2.5 py-1 text-[11.5px] font-medium cursor-pointer ${legalSec === k ? "bg-cta text-cta-text" : "bg-subtle text-sec hover:bg-hover"}`}>{lbl}</button>)}</div>
              )}
              {activeMd ? <pre dir="auto" className="max-h-80 overflow-y-auto whitespace-pre-wrap break-words rounded-[8px] border border-hairline bg-subtle p-3 font-sans text-[12px] leading-relaxed">{activeMd}</pre> : <p className="text-sec">Fetching combined legal documents…</p>}
              {!legalStatus?.accepted && !isDraft && <label className="flex items-start gap-2 rounded border border-hairline bg-subtle p-2.5 text-[12px] cursor-pointer"><input type="checkbox" data-testid="cloak-tm-legal-confirm-check" checked={legalHumanChecked} onChange={(e) => setLegalHumanChecked(e.target.checked)} /><span>{legalDoc?.acceptanceStatement ?? legalStatus?.acceptanceStatement ?? "I have reviewed and agree to the combined Taskmarket Terms, Privacy Policy, Risk Disclosure, and Acceptable Use Policy."}</span></label>}
              <div className="flex flex-wrap justify-end gap-2"><Btn disabled={busy} onClick={() => setLegalModalOpen(false)}>Close</Btn>{!legalStatus?.accepted && !isDraft && <Btn id="cloak-tm-legal-accept-submit" primary disabled={busy || !legalHumanChecked || !hasVaultKey} onClick={() => void handleAcceptLegal()}>Sign &amp; Accept Terms</Btn>}</div>
            </>;
          })() : error ? <div className="flex flex-wrap justify-end gap-2"><Btn disabled={busy} onClick={() => setLegalModalOpen(false)}>Close</Btn><Btn primary disabled={busy} onClick={() => void openLegalReview()}>Retry</Btn></div> : <p className="text-sec">Loading combined legal terms…</p>}
        </div>
      </Modal>

      <Modal maxWidth="max-w-xl" open={tourOpen} title="Set Up Taskmarket" subtitle={`Step ${tourStep + 1} of 3 · Base Wallet, Network & Combined Legal Terms`} onClose={finishTour}>
        <div className="space-y-3 text-[12.5px]">
          {tourStep === 0 && (
            <div className="space-y-2.5">
              <p className="text-sec">Earn Base USDC locally — reuse an existing Cloak Cloud wallet so earnings fund Venice/Surplus AI with zero transfers, or deposit earnings into Private Funds over Tor (Step 1: public staging transfer → Step 2: shield into PPv2 / RAILGUN).</p>
              <div className="flex flex-wrap gap-2"><Btn primary disabled={busy || hasVaultKey} onClick={() => void act("create_wallet", {}, "Base wallet created & sealed")}>{hasVaultKey ? "Wallet Sealed ✓" : "Create Dedicated Base Wallet"}</Btn><Btn onClick={() => setShowImport((v) => !v)}>Import External Key…</Btn></div>
              {cloakWallets.filter((w) => w.group === "cloud").length > 0 && <div className="space-y-1"><p className="text-[11.5px] font-medium text-sec">Or designate an existing Cloak Cloud Base wallet (links Taskmarket payouts &amp; Cloud top-ups on-chain):</p><div className="flex flex-wrap gap-1.5">{cloakWallets.filter((w) => w.group === "cloud").map((w) => <Btn key={w.kind} sm disabled={busy} onClick={() => void act("reuse_cloak_wallet", { kind: w.kind }, `Sealed ${w.label}`)}>Use {w.label} ({shortMiddle(w.address, 6, 4)})</Btn>)}</div></div>}
              {showImport && <div className="flex flex-wrap gap-2">{inp("importKey", "0x… Base private key", "cloak-tm-tour-import", "min-w-0 flex-1 font-mono-cloak text-[12px]", "password", "Private key")}<Btn primary sm disabled={busy || !form.importKey.trim()} onClick={() => void handleImportWallet()}>Seal</Btn></div>}
            </div>
          )}
          {tourStep === 1 && cfg && (
            <div className="space-y-2">
              <ToggleRow title="Enable Taskmarket" description="Allows live browsing, supervised claims, and local agent MCP proposals." checked={cfg.enabled} disabled={busy} onChange={(v) => void act("update_config", { enabled: v })} />
              <ToggleRow bordered title="Base Sepolia Testnet (84532)" description="Off uses Base Mainnet (8453). Turn on only for testnet experiments." checked={cfg.chainId === 84532} disabled={busy} onChange={(v) => void act("update_config", { chainId: v ? 84532 : 8453 })} />
            </div>
          )}
          {tourStep === 2 && (
            <div className="space-y-2">
              <p className="text-[12px] text-sec">Combined Taskmarket Legal Terms (Terms of Service · Privacy Policy · Risk Disclosure · Acceptable Use Policy):</p>
              <pre dir="auto" className="max-h-60 overflow-y-auto whitespace-pre-wrap break-words rounded-[8px] border border-hairline bg-subtle p-3 font-sans text-[11.5px]">{legalDoc?.combinedMarkdown ?? "Draft bundle (2026-10-draft-5) — open Combined Legal ToS once online to read full SHA-256 verified terms."}</pre>
            </div>
          )}
          <div className="flex justify-between pt-2"><Btn sm onClick={finishTour}>Skip</Btn><div className="flex gap-2">{tourStep > 0 && <Btn onClick={() => setTourStep((s) => s - 1)}>Back</Btn>}{tourStep < 2 ? <Btn primary onClick={() => setTourStep((s) => s + 1)}>Continue</Btn> : <Btn primary onClick={finishTour}>Finish Setup</Btn>}</div></div>
        </div>
      </Modal>

      <SendToPrivateModal open={sendPrivSource !== null} initialSourceKind={sendPrivSource ?? "taskmarket"} torRunning={torRunning} securityProfile={state.securityProfile} onClose={() => setSendPrivSource(null)} onStartTor={onStartTor} onOpenGeneral={onOpenGeneral} onCompleted={() => onOpenFunds()} onAnnounce={onAnnounce} />

      <Modal open={Boolean(recoveryCodeModal)} busy={!recoverySavedAck} title="Save One-Time Account Recovery Code" subtitle="Taskmarket displays this recovery code ONLY ONCE. Save it offline before closing." onClose={() => { if (recoverySavedAck) setRecoveryCodeModal(null); }}>
        {recoveryCodeModal && (
          <div data-testid="cloak-tm-recovery-code-modal" className="space-y-3 text-[12.5px]">
            <AlertBanner tone="warn" title="One-time secret — cannot be recovered later"><p>Chain {recoveryCodeModal.chainId} withdrawal address set to <bdi dir="ltr" className="font-mono-cloak break-all">{recoveryCodeModal.address}</bdi>.</p></AlertBanner>
            <SubtlePanel className="flex flex-wrap items-center justify-between gap-2"><bdi dir="ltr" className="min-w-0 font-mono-cloak text-[13px] font-bold break-all">{recoveryCodeModal.code}</bdi><Btn sm cls="inline-flex items-center gap-1 shrink-0" onClick={() => void handleCopyRecoveryCode(recoveryCodeModal.code)}><Copy className="h-3.5 w-3.5 shrink-0" />Copy (60s clear)</Btn></SubtlePanel>
            <label className="flex items-center gap-2 text-[12px] cursor-pointer"><input type="checkbox" checked={recoverySavedAck} onChange={(e) => setRecoverySavedAck(e.target.checked)} /><span>I have safely stored this one-time recovery code.</span></label>
            <div className="flex justify-end"><Btn primary disabled={!recoverySavedAck} onClick={() => setRecoveryCodeModal(null)}>Done</Btn></div>
          </div>
        )}
      </Modal>

      <Modal open={Boolean(liveReviewOp)} busy={busy} title="Concrete Action Approval" subtitle={liveReviewOp?.approvalSummary} onClose={() => !busy && setReviewOp(null)}
        footer={liveReviewOp ? (
          <div className="flex flex-wrap justify-end gap-2">
            <Btn disabled={busy} onClick={() => setReviewOp(null)}>Close</Btn>
            {liveReviewOp.phase === "prepared" && <Btn id="cloak-tm-approve-only" disabled={busy || !ownerGateSatisfied || reviewNeedsOverlapAck} onClick={() => void handleApproveExec(false)}><ShieldCheck aria-hidden="true" className="mr-1 inline h-3.5 w-3.5" />Approve Only</Btn>}
            {reviewOpExecutable && <Btn id="cloak-tm-approve-exec" primary disabled={busy || !ownerGateSatisfied || reviewNeedsOverlapAck || !hasVaultKey} onClick={() => void handleApproveExec(true)}>{liveReviewOp.phase === "approved" ? "Execute Now" : "Approve & Execute"}</Btn>}
            {RECOVERABLE_PHASES.has(liveReviewOp.phase) && <Btn primary disabled={busy} onClick={async () => { const r = await act<TaskmarketOperationDto>("retry_op", { opId: liveReviewOp.opId }, "Reconciled operation"); if (r) setReviewOp(r); }}>Resume / Reconcile</Btn>}
          </div>
        ) : undefined}>
        {liveReviewOp && (
          <div className="space-y-3 text-[12.5px]">
            {error && <AlertBanner tone="err" title="Execution error"><p dir="auto">{error}</p></AlertBanner>}
            {liveReviewOp.kind === "createTask" && (() => { let desc: string | null = null; try { const j = liveReviewOp.requestBodyJson ? JSON.parse(liveReviewOp.requestBodyJson) as { description?: string } : null; desc = typeof j?.description === "string" ? j.description : null; } catch { desc = null; } return (
              <AlertBanner tone="warn" title="PUBLIC TASK — Visible to anyone on Taskmarket">
                <p dir="auto">Review the exact task text below before signing. Cloak checks for secrets, PII, private words, and verbatim overlap with private docs, but cannot automatically judge high-level trade secrets or strategy.</p>
                {desc && <pre dir="auto" className="mt-1.5 max-h-36 overflow-y-auto whitespace-pre-wrap break-words rounded border border-hairline bg-card/80 p-2 font-sans text-[11.5px]">{desc}</pre>}
              </AlertBanner>
            ); })()}
            <AlertBanner tone={liveReviewOp.phase === "completed" ? "ok" : RECOVERABLE_PHASES.has(liveReviewOp.phase) ? "warn" : liveReviewOp.phase === "failed" ? "err" : "info"} icon={liveReviewOp.phase === "completed" || liveReviewOp.approvedByHuman ? <CheckCircle2 className="h-4 w-4" /> : <ShieldAlert className="h-4 w-4" />} title={`${liveReviewOp.exactEffect} (${liveReviewOp.phase})`}>
              <p dir="auto">{liveReviewOp.userMessage || (reviewOpExecutable ? "Confirm the exact worker, escrow, fee ceiling, and frozen deliverable digest before dispatching." : "Operation has already moved past dispatch and cannot be re-executed.")}</p>
            </AlertBanner>
            <SubtlePanel><KvList rows={[
              { label: "Proposed by", value: liveReviewOp.proposedBy ? <bdi dir="auto">{liveReviewOp.proposedBy}</bdi> : undefined, show: Boolean(liveReviewOp.proposedBy) },
              { label: "Acceptance scope", value: liveReviewOp.acceptanceScope === "workerTask" ? "Worker + task payment (submission ID saved as evidence)" : liveReviewOp.acceptanceScope, show: Boolean(liveReviewOp.acceptanceScope) },
              { label: "Worker", value: liveReviewOp.workerAddress ?? "—", mono: true },
              { label: "Escrow / Fee / Max", value: <bdi dir="ltr">{(liveReviewOp.kind === "acceptSubmission" || liveReviewOp.kind === "acceptSubmissions") && liveReviewOp.escrowMicroUsd === 0 ? "Task escrow (amount unavailable)" : formatMicroUsd(liveReviewOp.escrowMicroUsd)} · {formatMicroUsd(liveReviewOp.feeCeilingMicroUsd)} · {formatMicroUsd(liveReviewOp.approvedMaxMicroUsd)}</bdi> },
              { label: "Margin summary", value: reviewBudget ? <bdi dir="ltr">Reward {formatMicroUsd(reviewBudget.rewardMicroUsd)} − Cloud {formatMicroUsd(reviewBudget.spentCloudMicroUsd)} − Fee {formatMicroUsd(liveReviewOp.feeCeilingMicroUsd)} = {fmtSignedUsd(reviewBudget.rewardMicroUsd - reviewBudget.spentCloudMicroUsd - liveReviewOp.feeCeilingMicroUsd)}</bdi> : undefined, show: Boolean(liveReviewOp.kind === "submitWork" && reviewBudget && (reviewBudget.rewardMicroUsd > 0 || reviewBudget.spentCloudMicroUsd > 0)) },
              { label: "Approval expires", value: fmtIsoShort(liveReviewOp.approvalExpiresAt), show: Boolean(liveReviewOp.approvalExpiresAt) },
              { label: "Frozen SHA-256", value: liveReviewOp.approvedArtifactSha256 ?? (liveReviewOp.artifactId ? "Frozen on approval" : "N/A"), mono: true },
              { label: "Idempotency key", value: liveReviewOp.idempotencyKey, mono: true },
              { label: "Tx hash", value: liveReviewOp.paymentTxHash, mono: true, show: Boolean(liveReviewOp.paymentTxHash) },
            ]} /></SubtlePanel>
            {reviewArt?.metadataScrubbed?.scrubbed && <StatusPill tone="green">Metadata scrubbed: {reviewArt.metadataScrubbed.removedFields.join(", ")}</StatusPill>}
            {reviewArt?.metadataScrubbed?.warning && <AlertBanner tone="warn" title="Metadata scrubber notice"><p dir="auto">{reviewArt.metadataScrubbed.warning}</p></AlertBanner>}
            {reviewHasOverlap && reviewArt?.leakScan?.corpusOverlapHits && (
              <AlertBanner tone="warn" title="Private-doc overlap detected in deliverable">
                <p dir="auto">{reviewArt.leakScan.corpusOverlapHits.map((h) => `${h.sourceLabel} (${h.matchedWords}w)`).join(", ")}</p>
                {reviewArt.leakScan.advisoryDisclaimer && <p dir="auto" className="mt-1 text-[11px] text-sec">{reviewArt.leakScan.advisoryDisclaimer}</p>}
                <label className="mt-1.5 flex items-center gap-2 text-[12px] cursor-pointer"><input type="checkbox" checked={overlapAck} onChange={(e) => setOverlapAck(e.target.checked)} /><span>I reviewed this overlap and confirm the deliverable is safe to publish.</span></label>
              </AlertBanner>
            )}
            {(liveReviewOp.kind === "createTask" || Boolean(reviewArt)) && (
              <div className="space-y-2">
                <div className="flex flex-wrap items-center gap-2">
                  <Btn sm disabled={advisoryBusy} onClick={() => void handleRunAdvisoryReview(liveReviewOp)}>{advisoryBusy ? "Running Local Review…" : "Run Local Disclosure Review ($0)"}</Btn>
                  <span className="text-[11px] text-sec">Loopback local model only · never cloud</span>
                </div>
                {advisoryReview && (
                  <AlertBanner tone={advisoryReview.flagged ? "warn" : "ok"} title={advisoryReview.flagged ? `Advisory Local Reviewer Flagged Concerns (${advisoryReview.modelId})` : `Advisory Local Reviewer Spotted No Violations (${advisoryReview.modelId})`}>
                    <p dir="auto">{advisoryReview.summary}</p>
                    {advisoryReview.concerns.length > 0 && <ul className="mt-1 list-disc pl-4 text-[11.5px]">{advisoryReview.concerns.map((c, i) => <li key={i}>{c}</li>)}</ul>}
                    <p dir="auto" className="mt-1 text-[10.5px] text-sec">{advisoryReview.advisoryDisclaimer}</p>
                  </AlertBanner>
                )}
              </div>
            )}
            {needsOwnerGate && (
              <SubtlePanel className="space-y-2">
                <Row><span dir="auto" className="text-[12px] font-semibold">{hasNativeOsAuth ? `${osAuthLabel} Owner Verification` : "Financial Owner Confirmation Gate"}</span><StatusPill tone={fallbackConfirmed ? "green" : hasNativeOsAuth ? "blue" : "amber"}>{fallbackConfirmed ? "Fallback Ready" : hasNativeOsAuth ? `Prompts ${osAuthLabel}` : "Required"}</StatusPill></Row>
                {hasNativeOsAuth && <p dir="auto" className="text-[11.5px] text-sec">Clicking Approve prompts <strong>{osAuthLabel}</strong> directly. Use the fallback below only if {osAuthLabel} is unavailable on this machine.</p>}
                <div className="flex flex-wrap items-center gap-2"><HoldToConfirmButton key={liveReviewOp.opId} testId="cloak-tm-hold-confirm" durationMs={800} disabled={ownerVerified} holdingLabel="Holding…" className="cloak-btn-secondary" onConfirm={() => setOwnerVerified(true)}>{ownerVerified ? "Fallback Confirmed ✓" : "Hold to Confirm (0.8s)"}</HoldToConfirmButton>{inp("confirmText", 'Fallback: type "CONFIRM"', "cloak-tm-confirm-input", "min-w-[175px] flex-1 text-[12px]", "text", "Type CONFIRM as fallback")}</div>
              </SubtlePanel>
            )}
            <Row cls="text-[12px]"><span dir="auto" className="text-sec min-w-0 break-all">Signer: {hasVaultKey ? <bdi dir="ltr" className="font-mono-cloak text-ink">{walletAddr}</bdi> : "No vault wallet configured"}</span><StatusPill tone={hasVaultKey ? (osManagedVault ? "green" : "amber") : "amber"}>{hasVaultKey ? (osManagedVault ? "Vault-Sealed Signer" : "Local Key File Signer") : "Create Wallet First"}</StatusPill></Row>
          </div>
        )}
      </Modal>
    </div>
  );
}
