import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { AlertTriangle, CheckCircle2, Download, KeyRound, Lock, RefreshCw, ShieldCheck, Sparkles, Trash2 } from "lucide-react";
import { cloakIpc } from "../lib/ipc";
import { errText, formatDateTime } from "../lib/format";
import { useAsyncAction } from "../lib/hooks";
import {
  formatMicroUsd, parseUsdToMicro, type AppStateSnapshot, type Phase3RuntimeStatusDto,
} from "../types/cloak";
import { Disclosure, StatusPill } from "../components/Controls";
import { OutsideLink } from "../components/Feedback";
import { IntegrationLogo } from "../components/ProviderLogos";
import { AlertBanner, SectionCard, SubtlePanel, ToggleRow } from "../components/primitives";

type PearlResidency = "global" | "enterpriseEu" | "enterpriseCustom";
type PearlStorePrompts = "unknownUserDeclared" | "declaredOff" | "declaredOn";
type PearlCapability = "chat" | "completions" | "vision" | "tools" | "reasoning" | "structuredJson";

interface PearlProfileDto {
  residency: PearlResidency;
  customBaseUrl?: string | null;
  storePrompts: PearlStorePrompts;
  viaTor: boolean;
  selectedModelId?: string | null;
  maxConcurrency: number;
  dailySpendCapMicroUsd: number;
  perRequestCapMicroUsd: number;
}

interface PearlModelDto {
  id: string;
  ownedBy?: string | null;
  contextWindow?: number | null;
  maxOutputTokens?: number | null;
  quantization?: string | null;
  inputUsdPerMtok?: number | null;
  outputUsdPerMtok?: number | null;
  capabilities: PearlCapability[];
}

interface PearlReceiptDto {
  id: string;
  timestamp: string;
  residency: PearlResidency;
  endpointHost: string;
  modelId: string;
  estimatedMicroUsd?: number | null;
  status: string;
  partialStream?: boolean;
  clientStopped?: boolean;
  redactedSummary: string;
}

interface PearlSnapshotDto {
  state: {
    profile: PearlProfileDto;
    cachedCatalog?: {
      residency: PearlResidency;
      endpointOrigin: string;
      fetchedAt: string;
      models: PearlModelDto[];
    } | null;
    recentReceipts: PearlReceiptDto[];
    quarantinedCorruptPath?: string | null;
  };
  hasApiKey: boolean;
  allowedBySecurityProfile: boolean;
  securityProfile: string;
  offlineSessionEnforced: boolean;
  torRunning: boolean;
  doorAddress: string;
  dashboardUrl: string;
  spentTodayMicroUsd: number;
  settledTodayMicroUsd?: number;
  inFlightReservedMicroUsd?: number;
  wiredAgents: string[];
  latencyMs?: number;
  stale?: boolean;
  staleReason?: string;
  readiness?: {
    state: string;
    readyForInference: boolean;
    summary: string;
    nextStep: string;
  };
}

interface PearlValidationResult {
  valid: boolean;
  validatedBy: string;
  errors: Array<{ path: string; message: string }>;
}

interface PearlToolItem {
  id: string;
  toolName: string;
  canonicalArgsJson: string;
  riskTier: "readOnly" | "mutating" | "highRisk" | "secretBearing";
  reason: string;
  status: "approved" | "pendingApproval" | "denied" | "blocked";
}

const PEARL_DASHBOARD_URL = "https://platform.pearlresearch.ai";
const RESIDENCY_META: Record<PearlResidency, { label: string; endpoint: string }> = {
  global: { label: "Global (US / Global)", endpoint: "https://inference.pearlresearch.ai/v1" },
  enterpriseEu: { label: "Enterprise EU", endpoint: "https://inference-eu.pearlresearch.ai/v1" },
  enterpriseCustom: { label: "Enterprise Custom HTTPS", endpoint: "Custom HTTPS endpoint" },
};
const STORE_PROMPTS_META: Record<PearlStorePrompts, { picker: string; honesty: string }> = {
  unknownUserDeclared: { picker: "Unknown — verify in Pearl dashboard", honesty: "Store prompts: Unknown / user declared" },
  declaredOff: { picker: "User declared Off", honesty: "Store prompts: User declared Off (verify in Pearl dashboard)" },
  declaredOn: { picker: "User declared On", honesty: "Store prompts: User declared On (verify in Pearl dashboard)" },
};
const CAP_FILTERS: ReadonlyArray<[PearlCapability | null, string]> = [
  [null, "All"], ["chat", "Chat"], ["completions", "Completions"], ["vision", "Vision"],
  ["tools", "Tools"], ["reasoning", "Reasoning"], ["structuredJson", "JSON Schema"],
];
const CODING_AGENTS: ReadonlyArray<{
  id: string;
  name: string;
  summary: string;
}> = [
  {
    id: "opencode",
    name: "OpenCode",
    summary: "OpenAI-compatible localhost coding agent",
  },
  {
    id: "aider",
    name: "Aider",
    summary: "Terminal pair programmer over 127.0.0.1",
  },
  {
    id: "continue",
    name: "Continue",
    summary: "IDE assistant routed via Cloak Door",
  },
  {
    id: "cline",
    name: "Cline",
    summary: "Autonomous editor agent with local approval",
  },
];
const RISK_LABELS: Record<PearlToolItem["riskTier"], string> = {
  readOnly: "Read-only", mutating: "Mutating", highRisk: "High risk", secretBearing: "Secret detected",
};

const formatPricing = (inp?: number | null, out?: number | null): string => {
  if (typeof inp === "number" && Number.isFinite(inp) && typeof out === "number" && Number.isFinite(out)) {
    return `$${inp.toFixed(2)} in / $${out.toFixed(2)} out per 1M`;
  }
  return "Pricing unknown";
};

const formatCtx = (n?: number | null): string | null =>
  typeof n === "number" && n > 0 ? (n >= 1000 ? `${Math.round(n / 1000)}k ctx` : `${n} ctx`) : null;

export function PearlView({
  state, phase3Status, onOpenGeneral, onStartTor, onAnnounce,
}: {
  state: AppStateSnapshot;
  phase3Status: Phase3RuntimeStatusDto | null;
  onOpenGeneral: () => void;
  onStartTor: () => void;
  onAnnounce: (msg: string) => void;
}) {
  const [snap, setSnap] = useState<PearlSnapshotDto | null>(null);
  const [keyDraft, setKeyDraft] = useState("");
  const [replacingKey, setReplacingKey] = useState(false);
  const [residencyDraft, setResidencyDraft] = useState<PearlResidency>("global");
  const [customUrlDraft, setCustomUrlDraft] = useState("");
  const keyInputRef = useRef<HTMLInputElement | null>(null);
  const dailyCapInputRef = useRef<HTMLInputElement | null>(null);
  const refreshGenRef = useRef(0);
  const snapshotSeqRef = useRef(0);
  const editingCustomRef = useRef(false);
  const editingLimitsRef = useRef(false);
  const utcDayRef = useRef(new Date().toISOString().slice(0, 10));
  const [searchQuery, setSearchQuery] = useState("");
  const [capFilter, setCapFilter] = useState<PearlCapability | null>(null);
  const [approvalQuery, setApprovalQuery] = useState("");
  const [receiptQuery, setReceiptQuery] = useState("");
  const [candidateDraft, setCandidateDraft] = useState('{"summary": "Ready", "confidence": 0.92}');
  const [schemaDraft, setSchemaDraft] = useState(
    '{"type":"object","required":["summary","confidence"],' +
        '"properties":{"summary":{"type":"string","minLength":1},' +
        '"confidence":{"type":"number","minimum":0,"maximum":1}},' +
        '"additionalProperties":false}'
  );
  const [validation, setValidation] = useState<PearlValidationResult | null>(null);
  const [toolNameDraft, setToolNameDraft] = useState("write_file");
  const [toolArgsDraft, setToolArgsDraft] = useState('{"path":"notes.md","content":"Draft output"}');
  const [approvals, setApprovals] = useState<PearlToolItem[]>([]);
  const approvalsRef = useRef<PearlToolItem[]>([]);
  const updateApprovals = useCallback((updater: (prev: PearlToolItem[]) => PearlToolItem[]) => {
    const next = updater(approvalsRef.current);
    approvalsRef.current = next;
    setApprovals(next);
  }, []);
  const [dailyCapDraft, setDailyCapDraft] = useState("25.00");
  const [perReqCapDraft, setPerReqCapDraft] = useState("2.00");
  const [concurrencyDraft, setConcurrencyDraft] = useState(4);
  const [notice, setNotice] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [toolsOpen, setToolsOpen] = useState(true);
  const [agentsOpen, setAgentsOpen] = useState(true);
  const [confirmClearReceipts, setConfirmClearReceipts] = useState(false);

  const applySnapshot = useCallback((next: PearlSnapshotDto, syncResidencyDraft = true, syncLimitsDraft = false) => {
    setSnap(next);
    if (syncResidencyDraft || !editingCustomRef.current) {
      setResidencyDraft(next.state.profile.residency);
      setCustomUrlDraft(next.state.profile.customBaseUrl ?? "");
      editingCustomRef.current = false;
    }
    if (syncLimitsDraft || !editingLimitsRef.current) {
      setDailyCapDraft((next.state.profile.dailySpendCapMicroUsd / 1_000_000).toFixed(2));
      setPerReqCapDraft((next.state.profile.perRequestCapMicroUsd / 1_000_000).toFixed(2));
      setConcurrencyDraft(Math.max(1, Math.min(16, next.state.profile.maxConcurrency || 4)));
      editingLimitsRef.current = false;
    }
  }, []);

  const loadAct = useAsyncAction(async () => {
    const seq = ++snapshotSeqRef.current;
    const res = await cloakIpc.pearlAction<PearlSnapshotDto>("load_state");
    if (seq !== snapshotSeqRef.current) return;
    applySnapshot(res, false, false);
  });

  useEffect(() => {
    void loadAct.run();
  }, [state.securityProfile, state.offlineSessionEnforced, state.pearlTor, phase3Status?.torState]);
  useEffect(() => {
    let alive = true;
    let unlisten: (() => void) | null = null;
    void cloakIpc.onPearlStateUpdated(() => { if (alive) void loadAct.run(); }).then((fn) => {
      if (alive) unlisten = fn;
      else fn();
    }).catch(() => {});
    const onFocus = () => {
      void loadAct.run();
    };
    window.addEventListener("focus", onFocus);
    const dayTimer = window.setInterval(() => {
      const today = new Date().toISOString().slice(0, 10);
      if (today !== utcDayRef.current) {
        utcDayRef.current = today;
        void loadAct.run();
      }
    }, 30_000);
    return () => {
      alive = false;
      unlisten?.();
      window.removeEventListener("focus", onFocus);
      window.clearInterval(dayTimer);
    };
  }, []);

  const profile = snap?.state.profile;
  const torRunning = Boolean(phase3Status?.torState === "running" || snap?.torRunning);
  const offline = Boolean(state.offlineSessionEnforced || snap?.offlineSessionEnforced);
  const allowed = !offline && state.securityProfile === "privateCloud";
  const ownerAuthName = state.platform === "linux" ? "System Auth" : state.platform === "windows" ? "Windows Hello" : "Touch ID";

  const saveKeyAct = useAsyncAction(async (nextKey: string | null) => {
    setError(null);
    setNotice(null);
    refreshGenRef.current += 1;
    const seq = ++snapshotSeqRef.current;
    await cloakIpc.setProviderApiKey("pearl", nextKey);
    setKeyDraft("");
    const res = await cloakIpc.pearlAction<PearlSnapshotDto>("load_state");
    if (seq === snapshotSeqRef.current) applySnapshot(res, false, false);
    const msg = nextKey ? "Saved Pearl API key in encrypted credential vault." : "Removed Pearl API key.";
    setNotice(msg);
    onAnnounce(msg);
  });

  const saveProfileAct = useAsyncAction(async (patch: Partial<PearlProfileDto>) => {
    if (!profile) return;
    setError(null);
    setNotice(null);
    const residencyPatch = patch.residency !== undefined || patch.customBaseUrl !== undefined;
    const limitsPatch =
      patch.dailySpendCapMicroUsd !== undefined ||
      patch.perRequestCapMicroUsd !== undefined ||
      patch.maxConcurrency !== undefined;
    if (residencyPatch) {
      refreshGenRef.current += 1;
    }
    const seq = ++snapshotSeqRef.current;
    const res = await cloakIpc.pearlAction<PearlSnapshotDto>("save_profile", { patch });
    if (seq === snapshotSeqRef.current) applySnapshot(res, residencyPatch, limitsPatch);
    setNotice(`Saved Pearl policy (${RESIDENCY_META[res.state.profile.residency].label}).`);
  });

  const handleResidencyChange = (next: PearlResidency) => {
    setError(null);
    setNotice(null);
    setResidencyDraft(next);
    if (next === "enterpriseCustom") {
      editingCustomRef.current = true;
      return;
    }
    editingCustomRef.current = false;
    void saveProfileAct.run({ residency: next }).catch((e) => setError(errText(e)));
  };

  const applyCustomResidency = () => {
    const trimmed = customUrlDraft.trim();
    if (!trimmed) {
      setError("Enter an explicit HTTPS base URL before saving Enterprise Custom residency.");
      return;
    }
    void saveProfileAct.run({ residency: "enterpriseCustom", customBaseUrl: trimmed }).catch((e) => setError(errText(e)));
  };

  const cancelCustomResidencyDraft = () => {
    editingCustomRef.current = false;
    setResidencyDraft(profile?.residency ?? "global");
    setCustomUrlDraft(profile?.customBaseUrl ?? "");
    setError(null);
  };

  const refreshModelsAct = useAsyncAction(async () => {
    setError(null);
    setNotice(null);
    const myGen = ++refreshGenRef.current;
    const seq = ++snapshotSeqRef.current;
    const res = await cloakIpc.pearlAction<PearlSnapshotDto>("refresh_models");
    if (myGen !== refreshGenRef.current || res.stale) {
      return;
    }
    if (seq === snapshotSeqRef.current) applySnapshot(res, false, false);
    const count = res.state.cachedCatalog?.models.length ?? 0;
    const ms = res.latencyMs ? ` in ${res.latencyMs} ms` : "";
    const msg = `Loaded ${count} live Pearl ${count === 1 ? "model" : "models"}${ms}.`;
    setNotice(msg);
    onAnnounce(msg);
  });

  const validateAct = useAsyncAction(async () => {
    setError(null);
    let parsedSchema: unknown;
    try { parsedSchema = JSON.parse(schemaDraft); } catch {
      setError("JSON Schema must be valid JSON.");
      return;
    }
    const res = await cloakIpc.pearlAction<PearlValidationResult>("validate_json", { candidate: candidateDraft, schema: parsedSchema });
    setValidation(res);
  });

  const gateAct = useAsyncAction(async () => {
    setError(null);
    const gate = await cloakIpc.pearlAction<{
      toolName: string;
      canonicalArgsJson: string;
      riskTier: PearlToolItem["riskTier"];
      decision: { decision: string; reason?: string };
    }>("gate_tool_call", { name: toolNameDraft, arguments: toolArgsDraft });
    const status: PearlToolItem["status"] = gate.decision.decision === "autoAllowedReadOnly"
      ? "approved" : gate.decision.decision === "blocked" ? "blocked" : "pendingApproval";
    const item: PearlToolItem = {
      id: `${Date.now()}-${Math.random().toString(36).slice(2, 8)}`,
      toolName: gate.toolName,
      canonicalArgsJson: gate.canonicalArgsJson,
      riskTier: gate.riskTier,
      reason: gate.decision.reason ?? `Classified as ${RISK_LABELS[gate.riskTier]}.`,
      status,
    };
    updateApprovals((prev) => [item, ...prev].slice(0, 50));
  });

  const approveToolAct = useAsyncAction(async (item: PearlToolItem) => {
    setError(null);
    setNotice(null);
    await cloakIpc.pearlAction("approve_tool_call", {
      toolName: item.toolName,
      riskLabel: RISK_LABELS[item.riskTier],
    });
    const stillPending = approvalsRef.current.some(
      (x) => x.id === item.id && x.status === "pendingApproval",
    );
    if (!stillPending) return;
    updateApprovals((prev) =>
      prev.map((x) => (x.id === item.id && x.status === "pendingApproval" ? { ...x, status: "approved" } : x)),
    );
    setNotice(`Approved '${item.toolName}' after ${ownerAuthName} verification.`);
  });

  const wireAct = useAsyncAction(async (toolId: string, wired: boolean) => {
    setError(null);
    setNotice(null);
    const res = await cloakIpc.pearlAction<PearlSnapshotDto>(wired ? "unwire_agent" : "wire_agent", { toolId });
    applySnapshot(res, false);
    const name = CODING_AGENTS.find((a) => a.id === toolId)?.name ?? toolId;
    setNotice(
      wired
        ? `Disconnected ${name} from Cloak localhost gateway.`
        : `Wired ${name} to ${res.doorAddress} with an isolated cloak-… pass.`
    );
  });

  const clearReceiptsAct = useAsyncAction(async () => {
    setError(null);
    const seq = ++snapshotSeqRef.current;
    const res = await cloakIpc.pearlAction<PearlSnapshotDto & { removedCount?: number }>("clear_receipts");
    setConfirmClearReceipts(false);
    if (seq === snapshotSeqRef.current) applySnapshot(res, false, false);
    setNotice(`Cleared ${res.removedCount ?? 0} receipts (today's spend total preserved).`);
  });

  const saveLimits = () => {
    const daily = parseUsdToMicro(dailyCapDraft);
    const perReq = parseUsdToMicro(perReqCapDraft);
    if (daily === null || perReq === null) {
      setError("Enter valid non-negative USD limits (use 0 to disable).");
      return;
    }
    void saveProfileAct
      .run({
        dailySpendCapMicroUsd: daily,
        perRequestCapMicroUsd: perReq,
        maxConcurrency: concurrencyDraft,
      })
      .catch((e) => setError(errText(e)));
  };

  const exportReceiptsJson = () => {
    const receipts = snap?.state.recentReceipts ?? [];
    if (receipts.length === 0) return;
    const blob = new Blob([JSON.stringify(receipts, null, 2)], { type: "application/json" });
    const url = URL.createObjectURL(blob);
    const a = document.createElement("a");
    a.href = url;
    a.download = "cloak-pearl-receipts.json";
    a.click();
    URL.revokeObjectURL(url);
    setNotice(`Exported ${receipts.length} redacted ${receipts.length === 1 ? "receipt" : "receipts"}.`);
  };

  const models = snap?.state.cachedCatalog?.models ?? [];
  const filteredModels = useMemo(() => {
    const q = searchQuery.trim().toLowerCase();
    return models.filter((m) =>
      (q === "" || m.id.toLowerCase().includes(q) || (m.ownedBy ?? "").toLowerCase().includes(q))
      && (capFilter === null || m.capabilities.includes(capFilter)),
    );
  }, [models, searchQuery, capFilter]);
  const filteredApprovals = useMemo(() => {
    const q = approvalQuery.trim().toLowerCase();
    if (!q) return approvals;
    return approvals.filter((item) =>
      item.toolName.toLowerCase().includes(q)
      || item.reason.toLowerCase().includes(q)
      || RISK_LABELS[item.riskTier].toLowerCase().includes(q)
      || item.canonicalArgsJson.toLowerCase().includes(q),
    );
  }, [approvals, approvalQuery]);
  const receipts = snap?.state.recentReceipts ?? [];
  const filteredReceipts = useMemo(() => {
    const q = receiptQuery.trim().toLowerCase();
    if (!q) return receipts;
    return receipts.filter((r) =>
      r.modelId.toLowerCase().includes(q)
      || r.endpointHost.toLowerCase().includes(q)
      || r.status.toLowerCase().includes(q)
      || r.redactedSummary.toLowerCase().includes(q),
    );
  }, [receipts, receiptQuery]);
  const activeResidency = profile?.residency ?? "global";
  const activeEndpoint = activeResidency === "enterpriseCustom"
    ? (profile?.customBaseUrl || "Not configured")
    : RESIDENCY_META[activeResidency].endpoint;
  const activePosture = profile?.storePrompts ?? "unknownUserDeclared";
  const spent = snap?.spentTodayMicroUsd ?? 0;
  const inFlightReserved = snap?.inFlightReservedMicroUsd ?? 0;
  const cap = profile?.dailySpendCapMicroUsd ?? 25_000_000;
  const progressPct = cap > 0 ? Math.min(100, Math.round((spent / cap) * 100)) : 0;
  const activeErr =
    error ||
    loadAct.error ||
    saveKeyAct.error ||
    saveProfileAct.error ||
    refreshModelsAct.error ||
    validateAct.error ||
    gateAct.error ||
    approveToolAct.error ||
    wireAct.error ||
    clearReceiptsAct.error;
  const err401 = Boolean(activeErr && /\[pearl_unauthorized\]|401/i.test(activeErr));
  const err402 = Boolean(activeErr && /\[pearl_credit_exhausted\]|402/i.test(activeErr));
  const errResidency = Boolean(activeErr && /\[pearl_residency_mismatch\]/i.test(activeErr));
  const rState =
    snap?.readiness?.state
    ?? (!allowed
      ? (offline ? "offline_blocked" : "profile_blocked")
      : !snap?.hasApiKey
        ? "api_key_missing"
        : models.length === 0
          ? "catalog_empty"
          : "ready");
  const focusKeyInput = () => {
    setReplacingKey(true);
    setTimeout(() => keyInputRef.current?.focus(), 0);
  };
  const guideBanner = (() => {
    if (offline) {
      return {
        title: "Strict Offline Session is active",
        body:
          "Pearl cloud requests are paused until you end the offline session. "
          + "Local JSON validation and tool-call gate checks still work offline.",
        actions: (
          <button type="button" onClick={onOpenGeneral} className="cloak-btn-secondary">
            Preferences…
          </button>
        ),
      };
    }
    if (state.securityProfile !== "privateCloud") {
      return {
        title: "Pearl requires Cloud allowed",
        body: "Pearl uses a persistent account API key and is blocked under your current Security Profile.",
        actions: (
          <button type="button" onClick={onOpenGeneral} className="cloak-btn-secondary">
            Connections…
          </button>
        ),
      };
    }
    if (!snap?.hasApiKey) {
      return {
        title: "Connect your Pearl account",
        body:
          "1. Create an account & API key at platform.pearlresearch.ai "
          + "(prepaid USD credits, no crypto wallet). 2. Paste your sk-prl-infapi-… key below.",
        actions: (
          <div className="flex flex-wrap gap-2">
            <OutsideLink
              href={PEARL_DASHBOARD_URL}
              label="Get Pearl Key"
              name="Create a Pearl account and API key"
            />
            <button type="button" onClick={focusKeyInput} className="cloak-btn-primary">
              Enter Key
            </button>
          </div>
        ),
      };
    }
    if (err401) {
      return {
        title: "Pearl rejected your API key (HTTP 401)",
        body: "Replace your saved key below or create a fresh API key at platform.pearlresearch.ai.",
        actions: (
          <div className="flex flex-wrap gap-2">
            <button type="button" onClick={focusKeyInput} className="cloak-btn-primary">
              Replace Key
            </button>
            <OutsideLink
              href={PEARL_DASHBOARD_URL}
              label="Pearl Keys"
              name="Open Pearl API keys"
            />
          </div>
        ),
      };
    }
    if (err402) {
      return {
        title: "Pearl prepaid credits exhausted (HTTP 402)",
        body: "Top up USD credits at platform.pearlresearch.ai, then click Re-test /models.",
        actions: (
          <div className="flex flex-wrap gap-2">
            <OutsideLink
              href={PEARL_DASHBOARD_URL}
              label="Top Up Credits"
              name="Top up Pearl USD credits"
            />
            <button
              type="button"
              disabled={refreshModelsAct.busy}
              onClick={() => void refreshModelsAct.run()}
              className="cloak-btn-primary"
            >
              Re-test /models
            </button>
          </div>
        ),
      };
    }
    if (rState === "residency_invalid" || errResidency) {
      return {
        title: "Enterprise Custom URL needs a valid HTTPS endpoint",
        body:
          snap?.readiness?.nextStep
          ?? "Enter a valid public HTTPS base URL below or switch back to Global residency.",
        actions: (
          <button
            type="button"
            disabled={saveProfileAct.busy}
            onClick={() => handleResidencyChange("global")}
            className="cloak-btn-primary"
          >
            Use Global
          </button>
        ),
      };
    }
    if (profile?.viaTor && !torRunning) {
      return {
        title: "Tor is stopped",
        body:
          "Pearl is configured to route through Tor and pauses requests "
          + "instead of falling back to direct HTTPS silently.",
        actions: (
          <div className="flex flex-wrap gap-2">
            <button type="button" onClick={onStartTor} className="cloak-btn-primary">
              Start Tor
            </button>
            <button
              type="button"
              disabled={saveProfileAct.busy}
              onClick={() => void saveProfileAct.run({ viaTor: false })}
              className="cloak-btn-secondary"
            >
              Use Direct HTTPS
            </button>
          </div>
        ),
      };
    }
    if (rState === "catalog_empty") {
      return {
        title: "Load Pearl’s live model catalog",
        body: "Your key is saved. Fetch GET /models to list the live models available on your endpoint.",
        actions: (
          <button
            type="button"
            disabled={refreshModelsAct.busy}
            onClick={() => void refreshModelsAct.run()}
            className="cloak-btn-primary"
          >
            Refresh Models
          </button>
        ),
      };
    }
    if (rState === "model_unselected" || rState === "model_not_in_catalog") {
      return {
        title:
          rState === "model_not_in_catalog"
            ? "Selected model is unavailable"
            : "Select a Pearl model below",
        body:
          snap?.readiness?.nextStep
          ?? "Choose an available model from the live catalog below (zero silent fallback).",
      };
    }
    if (rState === "spend_cap_reached") {
      return {
        title: "Local daily spend cap reached",
        body:
          snap?.readiness?.nextStep
          ?? "Raise your local Daily Cap below or wait for the UTC midnight reset.",
        actions: (
          <button
            type="button"
            onClick={() => dailyCapInputRef.current?.focus()}
            className="cloak-btn-secondary"
          >
            Adjust Daily Cap
          </button>
        ),
      };
    }
    return null;
  })();
  const statusPillLabel = !allowed
    ? "Paused"
    : err401
      ? "Auth error (401)"
      : err402
        ? "Credit exhausted (402)"
        : snap?.hasApiKey
          ? (models.length > 0 ? `${models.length} models` : "Key saved")
          : "Not configured";

  return (
    <div className="space-y-4 select-text">
      <SectionCard
        title={<span className="inline-flex items-center gap-2"><IntegrationLogo id="pearl" className="h-4 w-4 shrink-0" /><span>Pearl Inference Platform</span></span>}
        subtitle={`${STORE_PROMPTS_META[activePosture].honesty} · Endpoint: ${activeEndpoint}`}
        actions={
          <div className="flex flex-wrap items-center gap-2">
            <StatusPill tone={err401 || err402 ? "red" : snap?.hasApiKey && allowed && models.length > 0 ? "green" : "neutral"}>
              {statusPillLabel}
            </StatusPill>
            <OutsideLink href={PEARL_DASHBOARD_URL} label="Top Up Credits" name="Open Pearl Research dashboard to top up USD credits" />
            <button
              type="button"
              disabled={!snap?.hasApiKey || !allowed || refreshModelsAct.busy || (Boolean(profile?.viaTor) && !torRunning)}
              onClick={() => void refreshModelsAct.run()}
              className="cloak-btn-primary inline-flex items-center gap-1.5"
            >
              <RefreshCw aria-hidden="true" className={`h-3.5 w-3.5 ${refreshModelsAct.busy ? "animate-spin" : ""}`} />
              {refreshModelsAct.busy ? "Refreshing…" : "Refresh Models"}
            </button>
          </div>
        }
      >
        {guideBanner && <AlertBanner tone="warn" title={guideBanner.title} actions={guideBanner.actions}>{guideBanner.body}</AlertBanner>}

        {snap?.state.quarantinedCorruptPath && (
          <AlertBanner tone="warn" title="Corrupt Pearl state file quarantined">
            Previous state was preserved at <code className="font-mono-cloak">{snap.state.quarantinedCorruptPath}</code>.
          </AlertBanner>
        )}
        {activeErr && (
          <p role="alert" className="flex items-start gap-1.5 text-[12px] text-warn">
            <AlertTriangle aria-hidden="true" className="mt-0.5 h-3.5 w-3.5 shrink-0" />
            <span>{activeErr}</span>
          </p>
        )}
        {notice && !activeErr && (
          <p role="status" className="flex items-start gap-1.5 text-[12px] text-ok">
            <CheckCircle2 aria-hidden="true" className="mt-0.5 h-3.5 w-3.5 shrink-0" />
            <span>{notice}</span>
          </p>
        )}

        <div className="grid gap-3 md:grid-cols-2">
          <SubtlePanel className="space-y-2.5">
            <div className="flex items-center justify-between gap-2">
              <span className="inline-flex items-center gap-1.5 text-[12.5px] font-semibold"><KeyRound aria-hidden="true" className="h-3.5 w-3.5" />Pearl API Key</span>
              <span className="text-[11.5px] text-sec">{snap?.hasApiKey ? "Saved in vault" : "Not saved"}</span>
            </div>
            {snap?.hasApiKey && !replacingKey && keyDraft === "" ? (
              <div className="flex flex-wrap items-center gap-2">
                <button
                  type="button"
                  onClick={() => void refreshModelsAct.run()}
                  className="cloak-btn-secondary"
                  disabled={!allowed || refreshModelsAct.busy || (Boolean(profile?.viaTor) && !torRunning)}>Test /models</button>
                <button type="button" disabled={saveKeyAct.busy} onClick={focusKeyInput} className="cloak-btn-secondary">Replace</button>
                <button
                  type="button"
                  disabled={saveKeyAct.busy}
                  onClick={() => void saveKeyAct.run(null)}
                  className="cloak-btn-secondary text-warn"
                >
                  Remove Key
                </button>
              </div>
            ) : (
              <div className="flex flex-wrap items-center gap-2">
                <input
                  ref={keyInputRef}
                  type="password"
                  aria-label="Pearl API key"
                  value={keyDraft}
                  onChange={(e) => setKeyDraft(e.target.value)}
                  placeholder="sk-prl-infapi-…"
                  className="cloak-input min-w-[180px] flex-1 font-mono-cloak text-[12px]"
                />
                <button
                  type="button"
                  disabled={saveKeyAct.busy || keyDraft.trim() === ""}
                  onClick={() => {
                    setReplacingKey(false);
                    void saveKeyAct.run(keyDraft.trim());
                  }}
                  className="cloak-btn-primary"
                >
                  Save Key
                </button>
                {replacingKey && (
                  <button
                    type="button"
                    onClick={() => {
                      setReplacingKey(false);
                      setKeyDraft("");
                    }}
                    className="cloak-btn-secondary"
                  >
                    Cancel
                  </button>
                )}
              </div>
            )}
            <p className="text-[11.5px] text-muted">
              Prepaid USD credits via Stripe at platform.pearlresearch.ai (hard HTTP 402 stop;
              zero crypto wallet).
            </p>
          </SubtlePanel>

          <SubtlePanel className="space-y-2.5">
            <div className="grid gap-2 sm:grid-cols-2">
              <label className="space-y-1 text-[12px]">
                <span className="block font-medium text-sec">Residency Endpoint</span>
                <select
                  aria-label="Residency Endpoint"
                  value={residencyDraft}
                  onChange={(e) => handleResidencyChange(e.target.value as PearlResidency)}
                  className="cloak-input w-full text-[12px]"
                >
                  {(Object.keys(RESIDENCY_META) as PearlResidency[]).map((k) => (
                    <option key={k} value={k}>{RESIDENCY_META[k].label}</option>
                  ))}
                </select>
              </label>
              <label className="space-y-1 text-[12px]">
                <span className="block font-medium text-sec">Store Prompts Posture</span>
                <select
                  aria-label="Store Prompts Posture"
                  value={activePosture}
                  onChange={(e) => void saveProfileAct.run({ storePrompts: e.target.value as PearlStorePrompts })}
                  className="cloak-input w-full text-[12px]"
                >
                  {(Object.keys(STORE_PROMPTS_META) as PearlStorePrompts[]).map((k) => (
                    <option key={k} value={k}>{STORE_PROMPTS_META[k].picker}</option>
                  ))}
                </select>
              </label>
            </div>
            {residencyDraft === "enterpriseCustom" && (
              <div className="space-y-1.5">
                <div className="flex flex-wrap items-center gap-2">
                  <input
                    type="url"
                    aria-label="Enterprise Custom HTTPS Base URL"
                    value={customUrlDraft}
                    onChange={(e) => {
                      editingCustomRef.current = true;
                      setCustomUrlDraft(e.target.value);
                    }}
                    placeholder="https://inference.example.com/v1"
                    className="cloak-input min-w-[200px] flex-1 font-mono-cloak text-[12px]"
                  />
                  <button
                    type="button"
                    disabled={saveProfileAct.busy}
                    onClick={applyCustomResidency}
                    className="cloak-btn-primary"
                  >
                    Save Custom URL
                  </button>
                  {(activeResidency !== "enterpriseCustom" || customUrlDraft.trim() !== (profile?.customBaseUrl ?? "")) && (
                    <button
                      type="button"
                      disabled={saveProfileAct.busy}
                      onClick={cancelCustomResidencyDraft}
                      className="cloak-btn-secondary"
                    >
                      Cancel
                    </button>
                  )}
                </div>
                {activeResidency !== "enterpriseCustom" && (
                  <p className="text-[11px] text-muted">
                    Active endpoint remains {RESIDENCY_META[activeResidency].label} until a valid
                    HTTPS URL is saved.
                  </p>
                )}
              </div>
            )}
            <ToggleRow
              title="Route Pearl requests through Tor (blocks requests if Tor is stopped)"
              checked={Boolean(profile?.viaTor)}
              onChange={(viaTor) => void saveProfileAct.run({ viaTor })}
            />
          </SubtlePanel>
        </div>
      </SectionCard>

      <SectionCard
        title="Dynamic Model Catalog (GET /models)"
        subtitle={
          snap?.state.cachedCatalog
            ? `Origin: ${snap.state.cachedCatalog.endpointOrigin} · Updated ${
                formatDateTime(snap.state.cachedCatalog.fetchedAt)
              } · Explicit selection only`
            : "Zero hardcoded models — save a key and refresh live models."
        }
      >
        <div className="flex flex-wrap items-center gap-2">
          <input
            type="search"
            aria-label="Filter Pearl models"
            value={searchQuery}
            onChange={(e) => setSearchQuery(e.target.value)}
            placeholder="Filter live /models catalog…"
            className="cloak-input min-w-[200px] flex-1 text-[12.5px]"
          />
          <span className="text-[12px] text-sec tabular-nums">
            {filteredModels.length === models.length
              ? `${models.length} ${models.length === 1 ? "model" : "models"}`
              : `${filteredModels.length} of ${models.length}`}
          </span>
        </div>
        <div className="flex flex-wrap gap-1.5" role="group" aria-label="Filter models by capability">
          {CAP_FILTERS.map(([capKey, label]) => {
            const active = capFilter === capKey;
            return (
              <button
                key={label}
                type="button"
                aria-pressed={active}
                onClick={() => setCapFilter(capKey)}
                className={`rounded-full px-2.5 py-0.5 text-[11.5px] font-medium cursor-pointer transition-colors ${
                  active
                    ? "bg-cta text-cta-text"
                    : "border border-strong bg-card text-sec hover:bg-hover"
                }`}
              >
                {label}
              </button>
            );
          })}
        </div>
        {models.length === 0 ? (
          <p className="text-[12.5px] text-sec">
            No models cached yet. Save a Pearl API key and select Refresh Models to load the live
            catalog.
          </p>
        ) : filteredModels.length === 0 ? (
          <div className="flex flex-wrap items-center justify-between gap-2">
            <p className="text-[12.5px] text-sec">
              {searchQuery.trim() !== "" && capFilter !== null ? "No models match the active filters."
                : capFilter !== null ? `No models advertise ${CAP_FILTERS.find(([k]) => k === capFilter)?.[1] ?? capFilter}.`
                  : `No models match “${searchQuery.trim()}”.`}
            </p>
            <button
              type="button"
              onClick={() => {
                setSearchQuery("");
                setCapFilter(null);
              }}
              className="cloak-btn-secondary"
            >
              Clear filters
            </button>
          </div>
        ) : (
          <div className={filteredModels.length > 5 ? "max-h-[340px] space-y-2 overflow-y-auto pr-1" : "space-y-2"}>
            {filteredModels.map((m) => {
              const selected = profile?.selectedModelId === m.id;
              const meta = [
                formatPricing(m.inputUsdPerMtok, m.outputUsdPerMtok),
                formatCtx(m.contextWindow),
                m.quantization,
                ...m.capabilities,
              ]
                .filter(Boolean)
                .join(" · ");
              const rowClass = [
                "flex flex-wrap items-center justify-between gap-2",
                "[content-visibility:auto] [contain-intrinsic-size:58px]",
                selected ? "border-[var(--accent)]" : "",
              ].join(" ");
              return (
                <SubtlePanel key={m.id} className={rowClass}>
                  <div className="min-w-0 flex-1 space-y-0.5">
                    <div className="truncate font-mono-cloak text-[12.5px] font-semibold" title={m.id}>{m.id}</div>
                    <div className="text-[11.5px] text-sec tabular-nums [overflow-wrap:anywhere]">{meta}</div>
                  </div>
                  <button
                    type="button"
                    disabled={selected || saveProfileAct.busy}
                    onClick={() => void saveProfileAct.run({ selectedModelId: m.id })}
                    className={selected ? "cloak-btn-primary" : "cloak-btn-secondary"}
                  >
                    {selected ? "Selected" : "Select"}
                  </button>
                </SubtlePanel>
              );
            })}
          </div>
        )}
      </SectionCard>

      <SectionCard
        title="Local JSON Schema Validator (Validated by Cloak)"
        subtitle="Runs strictly offline on this device ($0) with bounded depth and regex guards."
      >
        <div className="grid gap-3 md:grid-cols-2">
          <label className="space-y-1 text-[12px]">
            <span className="block font-medium text-sec">JSON Candidate</span>
            <textarea
              aria-label="JSON Candidate"
              rows={4}
              value={candidateDraft}
              onChange={(e) => setCandidateDraft(e.target.value)}
              className="cloak-input w-full font-mono-cloak text-[11.5px]"
            />
          </label>
          <label className="space-y-1 text-[12px]">
            <span className="block font-medium text-sec">JSON Schema</span>
            <textarea
              aria-label="JSON Schema"
              rows={4}
              value={schemaDraft}
              onChange={(e) => setSchemaDraft(e.target.value)}
              className="cloak-input w-full font-mono-cloak text-[11.5px]"
            />
          </label>
        </div>
        <div className="flex flex-wrap items-center gap-2.5">
          <button
            type="button"
            disabled={validateAct.busy}
            onClick={() => void validateAct.run()}
            className="cloak-btn-secondary inline-flex items-center gap-1.5"
          >
            <ShieldCheck aria-hidden="true" className="h-3.5 w-3.5" />Validate JSON Locally
          </button>
          {validation && (
            <StatusPill tone={validation.valid ? "green" : "red"}>
              {validation.valid
                ? `Valid · Validated by ${validation.validatedBy}`
                : `Invalid (${validation.errors.length}) · Validated by ${validation.validatedBy}`}
            </StatusPill>
          )}
        </div>
        {validation && validation.errors.length > 0 && (
          <ul className="space-y-1 font-mono-cloak text-[11.5px] text-warn">
            {validation.errors.slice(0, 6).map((err, i) => <li key={i}>{err.path}: {err.message}</li>)}
          </ul>
        )}
      </SectionCard>

      <Disclosure
        title="Safe Tool-Call Gate & Approval Queue"
        subtitle={`${approvals.length} queued · Mutating & high-risk calls require ${ownerAuthName}`}
        open={toolsOpen}
        onToggle={() => setToolsOpen((o) => !o)}
      >
        <div className="space-y-3 pt-2">
          <div className="flex flex-wrap items-center gap-2">
            <input
              aria-label="Tool name"
              value={toolNameDraft}
              onChange={(e) => setToolNameDraft(e.target.value)}
              placeholder="Tool name"
              className="cloak-input w-[160px] font-mono-cloak text-[12px]"
            />
            <input
              aria-label="JSON tool arguments"
              value={toolArgsDraft}
              onChange={(e) => setToolArgsDraft(e.target.value)}
              placeholder="JSON arguments"
              className="cloak-input min-w-[200px] flex-1 font-mono-cloak text-[12px]"
            />
            <button
              type="button"
              disabled={gateAct.busy}
              onClick={() => void gateAct.run()}
              className="cloak-btn-secondary"
            >
              Check Gate
            </button>
          </div>
          {approvals.length === 0 ? (
            <p className="text-[12px] text-sec">
              Read-only calls auto-allow;
              secret-bearing arguments are blocked automatically;
              mutating and high-risk calls require {ownerAuthName} approval.
            </p>
          ) : (
            <div className="space-y-2">
              {approvals.length > 5 && (
                <div className="flex flex-wrap items-center gap-2">
                  <input
                    type="search"
                    aria-label="Filter tool approvals"
                    value={approvalQuery}
                    onChange={(e) => setApprovalQuery(e.target.value)}
                    placeholder="Filter queued approvals…"
                    className="cloak-input min-w-[200px] flex-1 text-[12px]"
                  />
                  <span className="text-[12px] text-sec tabular-nums">{filteredApprovals.length} of {approvals.length}</span>
                </div>
              )}
              {filteredApprovals.length === 0 ? (
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <p className="text-[12px] text-sec">No tool approvals match “{approvalQuery.trim()}”.</p>
                  <button type="button" onClick={() => setApprovalQuery("")} className="cloak-btn-secondary">Clear filter</button>
                </div>
              ) : (
                <div className={filteredApprovals.length > 5 ? "max-h-[360px] space-y-2 overflow-y-auto pr-1" : "space-y-2"}>
                  {filteredApprovals.map((item) => {
                    const statusLabel = item.status === "pendingApproval"
                      ? "Needs approval"
                      : item.status === "approved"
                        ? "Approved"
                        : item.status === "blocked"
                          ? "Blocked"
                          : "Denied";
                    return (
                      <SubtlePanel
                        key={item.id}
                        className="space-y-1.5 [content-visibility:auto] [contain-intrinsic-size:120px]"
                      >
                        <div className="flex flex-wrap items-center justify-between gap-2 text-[12px]">
                          <span className="font-mono-cloak font-semibold">{item.toolName}</span>
                          <span className="text-sec">
                            {RISK_LABELS[item.riskTier]} · {statusLabel}
                          </span>
                        </div>
                        <p className="text-[12px] text-sec">{item.reason}</p>
                        <pre className="max-h-24 overflow-auto rounded-[6px] bg-card p-2 font-mono-cloak text-[11px]">
                          {item.canonicalArgsJson}
                        </pre>
                        {item.status === "pendingApproval" && (
                          <div className="flex flex-wrap gap-2">
                            <button
                              type="button"
                              disabled={approveToolAct.busy}
                              onClick={() => void approveToolAct.run(item)}
                              className="cloak-btn-primary inline-flex items-center gap-1.5"
                            >
                              <Lock aria-hidden="true" className="h-3.5 w-3.5" />Approve ({ownerAuthName})
                            </button>
                            <button
                              type="button"
                              onClick={() =>
                                updateApprovals((p) =>
                                  p.map((x) => (x.id === item.id ? { ...x, status: "denied" } : x)),
                                )
                              }
                              className="cloak-btn-secondary"
                            >
                              Deny
                            </button>
                          </div>
                        )}
                      </SubtlePanel>
                    );
                  })}
                </div>
              )}
            </div>
          )}
        </div>
      </Disclosure>

      <Disclosure title="1-Click Coding Agent Localhost Wiring" subtitle={`Agents connect strictly to ${snap?.doorAddress ?? "http://127.0.0.1:8742/v1"} with an isolated cloak-… pass`} open={agentsOpen} onToggle={() => setAgentsOpen((o) => !o)}>
        <div className="space-y-2 pt-2">
          {CODING_AGENTS.map((agent) => {
            const wired = Boolean(snap?.wiredAgents.includes(agent.id));
            return (
              <SubtlePanel key={agent.id} className="flex flex-wrap items-center justify-between gap-2">
                <div className="min-w-0 flex-1">
                  <div className="flex items-center gap-2 text-[13px] font-medium">
                    <Sparkles aria-hidden="true" className="h-3.5 w-3.5 text-sec" />
                    <span>{agent.name}</span>
                    {wired && <span className="text-[11.5px] font-medium text-ok">Wired</span>}
                  </div>
                  <p className="text-[12px] text-sec">{agent.summary}</p>
                </div>
                <button
                  type="button"
                  disabled={wireAct.busy}
                  onClick={() => void wireAct.run(agent.id, wired)}
                  className={wired ? "cloak-btn-secondary" : "cloak-btn-primary"}
                >
                  {wired ? "Disconnect" : "Connect via Cloak"}
                </button>
              </SubtlePanel>
            );
          })}
          <p className="text-[11.5px] text-muted">Your Pearl API key never leaves Cloak&apos;s encrypted credential store.</p>
        </div>
      </Disclosure>

      <SectionCard
        title="Spend Guardrails & Redacted Audit Receipts"
        subtitle="Local caps are advisory estimates on this device; Pearl enforces prepaid USD credits authoritatively (HTTP 402)."
      >
        <div className="space-y-2">
          <div className="flex items-center justify-between text-[12.5px]">
            <span className="font-medium">Estimated Today</span>
            <span className="font-mono-cloak tabular-nums">
              {cap === 0 ? `${formatMicroUsd(spent)} spent today · No local cap` : `${formatMicroUsd(spent)} / ${formatMicroUsd(cap)}`}
              {inFlightReserved > 0 ? ` (incl. ${formatMicroUsd(inFlightReserved)} in-flight)` : ""}
            </span>
          </div>
          {cap > 0 && (
            <div
              className="h-2 w-full overflow-hidden rounded-full bg-subtle"
              role="progressbar"
              aria-valuenow={progressPct}
              aria-valuemin={0}
              aria-valuemax={100}
              aria-label="Estimated daily Pearl spend"
            >
              <div
                className={`h-full transition-all ${progressPct >= 80 ? "bg-warn" : "bg-[var(--accent)]"}`}
                style={{ width: `${progressPct}%` }}
              />
            </div>
          )}
        </div>
        <div className="flex flex-wrap items-end gap-2.5">
          <label className="space-y-1 text-[12px]">
            <span className="block text-sec">Daily Cap ($)</span>
            <input
              ref={dailyCapInputRef}
              aria-label="Daily spend cap in USD"
              value={dailyCapDraft}
              onChange={(e) => {
                editingLimitsRef.current = true;
                setDailyCapDraft(e.target.value);
              }}
              className="cloak-input w-[96px] font-mono-cloak text-[12px]"
            />
          </label>
          <label className="space-y-1 text-[12px]">
            <span className="block text-sec">Per-Req ($)</span>
            <input
              aria-label="Per-request spend cap in USD"
              value={perReqCapDraft}
              onChange={(e) => {
                editingLimitsRef.current = true;
                setPerReqCapDraft(e.target.value);
              }}
              className="cloak-input w-[96px] font-mono-cloak text-[12px]"
            />
          </label>
          <label className="space-y-1 text-[12px]">
            <span className="block text-sec">Concurrency (1–16)</span>
            <input
              type="number"
              min={1}
              max={16}
              aria-label="Max concurrent Pearl requests"
              value={concurrencyDraft}
              onChange={(e) => {
                editingLimitsRef.current = true;
                setConcurrencyDraft(Math.max(1, Math.min(16, Number(e.target.value) || 1)));
              }}
              className="cloak-input w-[84px] font-mono-cloak text-[12px]"
            />
          </label>
          <button type="button" disabled={saveProfileAct.busy} onClick={saveLimits} className="cloak-btn-secondary">Save Limits</button>
          <div className="ms-auto flex flex-wrap gap-2">
            <button
              type="button"
              disabled={receipts.length === 0}
              onClick={exportReceiptsJson}
              className="cloak-btn-secondary inline-flex items-center gap-1.5"
            >
              <Download aria-hidden="true" className="h-3.5 w-3.5" />
              Export Redacted JSON
            </button>
            {confirmClearReceipts && receipts.length > 0 ? (
              <>
                <button
                  type="button"
                  disabled={clearReceiptsAct.busy}
                  onClick={() => void clearReceiptsAct.run()}
                  className="cloak-btn-primary"
                >
                  Confirm Clear
                </button>
                <button
                  type="button"
                  disabled={clearReceiptsAct.busy}
                  onClick={() => setConfirmClearReceipts(false)}
                  className="cloak-btn-secondary"
                >
                  Cancel
                </button>
              </>
            ) : (
              <button
                type="button"
                disabled={receipts.length === 0 || clearReceiptsAct.busy}
                onClick={() => setConfirmClearReceipts(true)}
                className="cloak-btn-secondary inline-flex items-center gap-1.5 text-warn"
              >
                <Trash2 aria-hidden="true" className="h-3.5 w-3.5" />
                Clear Receipts
              </button>
            )}
          </div>
        </div>
        {receipts.length === 0 ? (
          <p className="text-[12px] text-sec">No Pearl receipts recorded yet.</p>
        ) : (
          <div className="space-y-2">
            {receipts.length > 5 && (
              <div className="flex flex-wrap items-center gap-2">
                <input
                  type="search"
                  aria-label="Filter Pearl receipts"
                  value={receiptQuery}
                  onChange={(e) => setReceiptQuery(e.target.value)}
                  placeholder="Filter receipts by model, host, or status…"
                  className="cloak-input min-w-[200px] flex-1 text-[12px]"
                />
                <span className="text-[12px] text-sec tabular-nums">{filteredReceipts.length} of {receipts.length}</span>
              </div>
            )}
            {filteredReceipts.length === 0 ? (
              <div className="flex flex-wrap items-center justify-between gap-2">
                <p className="text-[12px] text-sec">No receipts match “{receiptQuery.trim()}”.</p>
                <button type="button" onClick={() => setReceiptQuery("")} className="cloak-btn-secondary">Clear filter</button>
              </div>
            ) : (
              <div className={filteredReceipts.length > 5 ? "max-h-[340px] space-y-2 overflow-y-auto pr-1" : "space-y-2"}>
                {filteredReceipts.map((r) => (
                  <SubtlePanel key={r.id} className="space-y-1 [content-visibility:auto] [contain-intrinsic-size:76px]">
                    <div className="flex flex-wrap items-center justify-between gap-2 text-[12px]">
                      <span className="truncate font-mono-cloak font-medium" title={r.modelId}>{r.modelId}</span>
                      <span className="font-mono-cloak tabular-nums">
                        {r.estimatedMicroUsd != null ? formatMicroUsd(r.estimatedMicroUsd) : "—"}
                      </span>
                    </div>
                    <div className="flex flex-wrap items-center gap-2 text-[11.5px] text-sec">
                      <span>{r.clientStopped ? "Client stopped" : r.partialStream ? "Partial stream" : r.status}</span>
                      <span className="font-mono-cloak">{r.endpointHost}</span>
                      <span>{formatDateTime(r.timestamp)}</span>
                    </div>
                    <p className="text-[11.5px] text-muted">{r.redactedSummary}</p>
                  </SubtlePanel>
                ))}
              </div>
            )}
          </div>
        )}
      </SectionCard>
    </div>
  );
}
