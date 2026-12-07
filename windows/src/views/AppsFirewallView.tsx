import { useCallback, useEffect, useId, useMemo, useRef, useState } from "react";
import {
  Activity,
  AlertTriangle,
  CheckCircle2,
  CircleDashed,
  PauseCircle,
  Pin,
  PlayCircle,
  Plus,
  RefreshCw,
  ShieldAlert,
  ShieldCheck,
  SlidersHorizontal,
  Terminal,
  Trash2,
} from "lucide-react";
import {
  DOOR_ROUTE_META,
  FIREWALL_PRESET_META,
  firstStop,
  formatMicroUsd,
  formatMicroUsdInput,
  formatRelativeTime,
  parseUsdToMicro,
  routeAllowedInProfile,
  type ActivityEntryDto,
  type AppRulesDto,
  type AppStateSnapshot,
  type ConnectedAppDto,
  type CreatedAppResponse,
  type DetectedCodingTool,
  type DoorConnectionCheck,
  type DoorRefusal,
  type DoorRoute,
  type DoorState,
  type FirewallPreset,
  type FirewallRewriteMode,
  type FirewallRulePatch,
  type NeuralPiiStatusSnapshot,
  type Phase3RuntimeStatusDto,
  type SpendPolicyPatch,
  type WireOutcome,
} from "../types/cloak";
import { cloakIpc } from "../lib/ipc";
import { deviceNoun, supportsWsl2 } from "../lib/platform";
import {
  CopySnippet,
  Disclosure,
  Modal,
  SegmentedControl,
  StatusPill,
  Switch,
  type SegmentedOption,
} from "../components/Controls";
import { PermissionsCenterPanel } from "../components/PermissionsCenterPanel";
import { SecretFirewallDemoCard } from "../components/SecretFirewallDemoCard";
import { UnifiedActivityPanel } from "../components/UnifiedActivityPanel";

export type AppsViewTab = "apps" | "activity" | "permissions";

interface AppsFirewallViewProps {
  state: AppStateSnapshot;
  tools: DetectedCodingTool[];
  apps: ConnectedAppDto[];
  activity: ActivityEntryDto[];
  requestedTab?: { tab: AppsViewTab; seq: number } | null;
  onRefreshAll: () => Promise<void>;
  onApplyPreset: (preset: FirewallPreset) => Promise<void>;
  onUpdateRule: (patch: FirewallRulePatch) => Promise<void>;
  onUpdateSpend: (patch: SpendPolicyPatch) => Promise<void>;
  onSetPaused: (paused: boolean) => Promise<void>;
  onSetDefaultRoute: (route: DoorRoute, smartAutoFailover?: boolean) => Promise<void>;
  onPreviewTripwire: () => Promise<void>;
  onPreviewPermissionHud?: () => Promise<void>;
  onOpenFunds: () => void;
  phase3Status: Phase3RuntimeStatusDto | null;
  /** Starts Tor, then the Sealed VM, whichever is not running. */
  onStartCloak: () => Promise<void>;
  onAnnounce: (msg: string) => void;
}

/** A refusal's own words. */
function refusalText(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}

/** The status title for the door (`AgentsView.statusTitle`, in one or two words; Windows opens at once, so has no "Opening"). */
function doorTitle(door: DoorState): string {
  switch (door.state) {
    case "open":
      return "Connected apps ready";
    case "closed":
      return "Needs Cloak";
    case "refused":
      return "Can't open";
  }
}

/** Why the door couldn't open (`Door.Refusal.words` in AgentsView.swift). */
function doorRefusalWords(refusal: DoorRefusal): string {
  return refusal.kind === "portTaken"
    ? `Another app is using port ${refusal.port}. Choose another, or quit that app.`
    : "The address couldn't be opened.";
}

const ALL_PAYMENT_NETWORKS: Array<{ id: string; label: string; chain: string }> = [
  { id: "ethereum", label: "Ethereum", chain: "Chain 1 · zkAPI" },
  { id: "base", label: "Base", chain: "Chain 8453 · Venice USDC" },
  { id: "tempo", label: "Tempo", chain: "Chain 4217 · Boundless USDC.e" },
  { id: "arc", label: "Arc", chain: "Chain 5042 · Public USDC bridge" },
];

const ALL_ROUTES: DoorRoute[] = ["local", "near", "venice", "surplus", "tempo", "zkapi"];

/** Routes paid from the wallet and counted against spending limits (`usesSpendLedger` on the Mac). */
function billsWallet(route: DoorRoute): boolean {
  return route === "venice" || route === "surplus" || route === "tempo" || route === "zkapi";
}

/** `SpendSnapshot.formatTodayLine` and `formatMonthLine` (SpendGuard.swift) on the Mac. */
function spendLine(
  period: "Today" | "This month",
  spentMicroUsd: number,
  limitMicroUsd: number | null,
  pendingMicroUsd: number
): string {
  const base = `${period}: ${formatMicroUsd(spentMicroUsd)}${
    limitMicroUsd !== null ? ` of ${formatMicroUsd(limitMicroUsd)}` : ""
  }`;
  return pendingMicroUsd > 0 ? `${base} · ${formatMicroUsd(pendingMicroUsd)} pending` : base;
}

/** The row's destination pill (`AppRow.destinationLabel` in AgentsView.swift). */
function destinationLabel(app: ConnectedAppDto): string {
  if (app.localOnly) return "On this PC only";
  const model = app.modelOverride
    ? ` · ${app.modelOverride.split("/").filter(Boolean).pop() ?? app.modelOverride}`
    : "";
  const base = `${DOOR_ROUTE_META[app.effectiveRoute].shortLabel}${model}`;
  return app.route === null ? `${base} (default)` : base;
}

export function AppsFirewallView({
  state,
  tools,
  apps,
  activity,
  requestedTab,
  onRefreshAll,
  onApplyPreset,
  onUpdateRule,
  onUpdateSpend,
  onSetPaused,
  onSetDefaultRoute,
  onPreviewTripwire,
  onPreviewPermissionHud,
  onOpenFunds,
  phase3Status,
  onStartCloak,
  onAnnounce,
}: AppsFirewallViewProps) {
  const [activeTab, setActiveTab] = useState<AppsViewTab>(requestedTab?.tab ?? "apps");
  useEffect(() => {
    if (requestedTab) setActiveTab(requestedTab.tab);
  }, [requestedTab]);
  const [toolFilter, setToolFilter] = useState<"all" | "wired" | "wsl">("all");
  const [busyToolId, setBusyToolId] = useState<string | null>(null);
  const [testingToolId, setTestingToolId] = useState<string | null>(null);
  const [toolTestMap, setToolTestMap] = useState<Record<string, DoorConnectionCheck>>({});
  const [lastWire, setLastWire] = useState<WireOutcome | null>(null);
  const [wireError, setWireError] = useState<string | null>(null);

  const [connecting, setConnecting] = useState(false);

  // Receipt inspector modal
  const [inspectingEntry, setInspectingEntry] = useState<ActivityEntryDto | null>(null);

  // Per-app rules dialog
  const [rulesAppId, setRulesAppId] = useState<string | null>(null);
  const closeRules = useCallback(() => setRulesAppId(null), []);
  const rulesApp = apps.find((a) => a.id === rulesAppId) ?? null;

  // Disclosures (matching Cloak v0.6.3 progressive disclosure)
  const [showRouteOptions, setShowRouteOptions] = useState(false);
  const [showMoreSpend, setShowMoreSpend] = useState(false);
  const [showCustomizeRules, setShowCustomizeRules] = useState(false);
  // A door that couldn't open shows its port at once, as on the Mac.
  const [showAdvanced, setShowAdvanced] = useState(state.door.state === "refused");
  const [startingCloak, setStartingCloak] = useState(false);

  // Spend & Private words inputs
  const [privateWordsDraft, setPrivateWordsDraft] = useState(state.privateWords);
  const [dailyDraft, setDailyDraft] = useState(
    formatMicroUsdInput(state.spendPolicy.dailyLimitMicroUsd)
  );
  const [monthlyDraft, setMonthlyDraft] = useState(
    state.spendPolicy.monthlyLimitMicroUsd !== null
      ? formatMicroUsdInput(state.spendPolicy.monthlyLimitMicroUsd)
      : ""
  );
  const [perCallDraft, setPerCallDraft] = useState(
    formatMicroUsdInput(state.spendPolicy.perCallLimitMicroUsd)
  );
  const [spendInputError, setSpendInputError] = useState<string | null>(null);

  // Gateway connection check in Advanced
  const [checkingDoor, setCheckingDoor] = useState(false);
  const [doorCheck, setDoorCheck] = useState<DoorConnectionCheck | null>(null);

  // Port in Advanced (`PortRow` in SettingsView.swift)
  const [portDraft, setPortDraft] = useState(String(state.doorPort));
  const [portProblem, setPortProblem] = useState<string | null>(null);

  const [doorModelDraft, setDoorModelDraft] = useState(state.doorModel);
  const [confirmingLedgerReset, setConfirmingLedgerReset] = useState(false);
  const closeLedgerReset = useCallback(() => setConfirmingLedgerReset(false), []);

  // On-device Smart masking (NewmeanPII, row 42)
  const [neuralStatus, setNeuralStatus] = useState<NeuralPiiStatusSnapshot | null>(null);
  const [neuralBusy, setNeuralBusy] = useState(false);
  const [neuralError, setNeuralError] = useState<string | null>(null);

  const refreshNeuralStatus = useCallback(async () => {
    try {
      const snap = await cloakIpc.getNeuralPiiStatus();
      setNeuralStatus(snap);
    } catch {
      // Keep last known status.
    }
  }, []);

  useEffect(() => {
    void refreshNeuralStatus();
  }, [refreshNeuralStatus, state.neuralPii]);

  const handleToggleNeuralPii = async (enabled: boolean) => {
    setNeuralError(null);
    if (enabled && neuralStatus && !neuralStatus.isInstalledOnDisk) {
      await handleDownloadNeuralPii();
      return;
    }
    try {
      await onUpdateRule({ neuralPii: enabled });
      await refreshNeuralStatus();
      onAnnounce(enabled ? "Smart masking enabled" : "Smart masking turned off");
    } catch (err) {
      setNeuralError(refusalText(err));
    }
  };

  const handleDownloadNeuralPii = async () => {
    setNeuralBusy(true);
    setNeuralError(null);
    try {
      const snap = await cloakIpc.downloadNeuralPiiModel();
      setNeuralStatus(snap);
      await onRefreshAll();
      onAnnounce("Smart masking model downloaded and loaded");
    } catch (err) {
      setNeuralError(refusalText(err));
      await refreshNeuralStatus();
    } finally {
      setNeuralBusy(false);
    }
  };

  const handleRemoveNeuralPii = async () => {
    setNeuralBusy(true);
    setNeuralError(null);
    try {
      const snap = await cloakIpc.removeNeuralPiiModel();
      setNeuralStatus(snap);
      await onRefreshAll();
      onAnnounce("Removed Smart masking model");
    } catch (err) {
      setNeuralError(refusalText(err));
    } finally {
      setNeuralBusy(false);
    }
  };

  useEffect(() => {
    setPrivateWordsDraft(state.privateWords);
  }, [state.privateWords]);

  useEffect(() => {
    setPortDraft(String(state.doorPort));
    setPortProblem(null);
  }, [state.doorPort]);

  useEffect(() => {
    setDoorModelDraft(state.doorModel);
  }, [state.doorModel]);

  useEffect(() => {
    setDailyDraft(formatMicroUsdInput(state.spendPolicy.dailyLimitMicroUsd));
    setMonthlyDraft(
      state.spendPolicy.monthlyLimitMicroUsd !== null
        ? formatMicroUsdInput(state.spendPolicy.monthlyLimitMicroUsd)
        : ""
    );
    setPerCallDraft(formatMicroUsdInput(state.spendPolicy.perCallLimitMicroUsd));
  }, [
    state.spendPolicy.dailyLimitMicroUsd,
    state.spendPolicy.monthlyLimitMicroUsd,
    state.spendPolicy.perCallLimitMicroUsd,
  ]);

  const filteredTools = useMemo(() => {
    if (toolFilter === "wired") return tools.filter((t) => t.wired);
    if (toolFilter === "wsl") return tools.filter((t) => t.wsl);
    return tools;
  }, [tools, toolFilter]);

  const wiredCount = useMemo(() => tools.filter((t) => t.wired).length, [tools]);
  const wslCount = useMemo(() => tools.filter((t) => t.wsl).length, [tools]);

  const activityStats = useMemo(() => {
    const blocked = activity.reduce((acc, a) => acc + a.secretsBlocked, 0);
    const masked = activity.reduce((acc, a) => acc + a.entitiesMasked, 0);
    const spend = activity.reduce((acc, a) => acc + a.costMicroUsd, 0);
    return { count: activity.length, blocked, masked, spend };
  }, [activity]);

  const fw = state.firewallSnapshot;
  const cloudStop = phase3Status ? (firstStop(phase3Status)?.stop ?? null) : null;
  const activePreset: FirewallPreset | null =
    state.firewallLevel === "custom" ? null : state.firewallLevel;
  const mcpSnippet =
    state.firewallLevel === "paranoid"
      ? "cloak mcp-proxy --read-only -- <mcp-server-command>"
      : "cloak mcp-proxy -- <mcp-server-command>";

  const handleWire = async (tool: DetectedCodingTool) => {
    setBusyToolId(tool.id);
    setWireError(null);
    try {
      const outcome = await cloakIpc.wireCodingTool(tool.id);
      setLastWire(outcome);
      await onRefreshAll();
      onAnnounce(`Connected ${tool.name} through Cloak`);
    } catch (err) {
      setWireError(String(err));
    } finally {
      setBusyToolId(null);
    }
  };

  const handleUnwire = async (tool: DetectedCodingTool) => {
    setBusyToolId(tool.id);
    setWireError(null);
    try {
      await cloakIpc.unwireCodingTool(tool.id);
      await onRefreshAll();
      onAnnounce(`Disconnected ${tool.name} and restored its settings`);
    } catch (err) {
      setWireError(String(err));
    } finally {
      setBusyToolId(null);
    }
  };

  const handleTestTool = async (tool: DetectedCodingTool) => {
    setTestingToolId(tool.id);
    try {
      const result = await cloakIpc.testDoorConnection();
      setToolTestMap((prev) => ({ ...prev, [tool.id]: result }));
      onAnnounce(`${tool.name} test: ${result.summary}`);
    } catch (err) {
      onAnnounce(refusalText(err));
    } finally {
      setTestingToolId(null);
    }
  };

  const handleRemoveApp = async (app: ConnectedAppDto) => {
    try {
      await cloakIpc.removeConnectedApp(app.id);
      await onRefreshAll();
      onAnnounce(`Revoked key for ${app.name}`);
    } catch (err) {
      onAnnounce(refusalText(err));
    }
  };

  const handleTogglePin = async (app: ConnectedAppDto) => {
    try {
      await cloakIpc.setAppPinned(app.id, !app.pinned);
      await onRefreshAll();
      onAnnounce(app.pinned ? `Unpinned ${app.name}` : `Pinned ${app.name}`);
    } catch (err) {
      onAnnounce(refusalText(err));
    }
  };

  const handleTogglePause = async (app: ConnectedAppDto) => {
    try {
      await cloakIpc.setAppPaused(app.id, !app.paused);
      await onRefreshAll();
      onAnnounce(app.paused ? `Resumed ${app.name}` : `Paused ${app.name}`);
    } catch (err) {
      onAnnounce(String(err));
    }
  };

  const startCloak = async () => {
    setStartingCloak(true);
    try {
      await onStartCloak();
    } catch (err) {
      onAnnounce(refusalText(err));
    } finally {
      setStartingCloak(false);
    }
  };

  /** Opens Advanced at the port (the Mac's `showDoorSettings`). */
  const changePort = () => {
    setShowAdvanced(true);
    requestAnimationFrame(() => document.getElementById("door-port-input")?.focus());
  };

  const savePort = async () => {
    const text = portDraft.trim();
    if (text === String(state.doorPort)) return;
    const port = /^\d+$/.test(text) ? Number(text) : Number.NaN;
    if (!(port >= 1024 && port <= 65535)) {
      setPortProblem("Use a number from 1024 to 65535.");
      return;
    }
    try {
      await cloakIpc.setDoorPort(port);
      await onRefreshAll();
      onAnnounce(`Port ${port} saved. Connect your apps again.`);
    } catch (err) {
      setPortProblem(refusalText(err));
    }
  };

  const commitDoorModel = async () => {
    const model = doorModelDraft.trim();
    if (model === state.doorModel) return;
    try {
      await cloakIpc.setDoorModel(model);
      await onRefreshAll();
      onAnnounce(`Default model: ${model || "Auto"}`);
    } catch (err) {
      onAnnounce(String(err));
    }
  };

  const clearReceipts = async () => {
    try {
      await cloakIpc.clearSpendReceipts();
      await onRefreshAll();
      onAnnounce("Receipts cleared");
    } catch (err) {
      onAnnounce(String(err));
    }
  };

  const revealLedgerBackup = async () => {
    try {
      await cloakIpc.revealLedgerBackup();
    } catch (err) {
      onAnnounce(String(err));
    }
  };

  const resetLedger = async () => {
    setConfirmingLedgerReset(false);
    try {
      await cloakIpc.resetSpendLedger();
      await onRefreshAll();
      onAnnounce("Spending ledger reset");
    } catch (err) {
      onAnnounce(String(err));
    }
  };

  /** The row's spending line (`AppRow.spendLine` in AgentsView.swift). */
  const appSpendLine = (app: ConnectedAppDto): string => {
    if (app.localOnly || (app.effectiveRoute === "local" && app.allowedAlternatives.length === 0)) {
      return "Free ($0)";
    }
    if (
      app.effectiveRoute === "near" &&
      app.spentTodayMicroUsd === 0 &&
      app.reservedTodayMicroUsd === 0
    ) {
      return "NEAR API key · E2EE v4";
    }
    const globalDaily =
      billsWallet(app.effectiveRoute) && state.spendPolicy.enabled
        ? state.spendPolicy.dailyLimitMicroUsd
        : null;
    return spendLine(
      "Today",
      app.spentTodayMicroUsd,
      app.dailyLimitMicroUsd ?? globalDaily,
      app.reservedTodayMicroUsd
    );
  };

  const commitPrivateWords = async () => {
    if (privateWordsDraft !== state.privateWords) {
      await onUpdateRule({ privateWords: privateWordsDraft });
      onAnnounce("Updated Private words");
    }
  };

  const commitDailyCap = async () => {
    const parsed = parseUsdToMicro(dailyDraft);
    if (parsed === null) {
      setSpendInputError("Enter a valid USD amount such as 5.00");
      return;
    }
    setSpendInputError(null);
    try {
      await onUpdateSpend({ dailyLimitMicroUsd: parsed });
      onAnnounce(`Daily spend cap set to ${formatMicroUsd(parsed)} / day`);
    } catch (err) {
      setSpendInputError(refusalText(err));
    }
  };

  const commitMonthlyCap = async () => {
    const trimmed = monthlyDraft.trim();
    if (!trimmed) {
      setSpendInputError(null);
      try {
        await onUpdateSpend({ clearMonthlyLimit: true });
        onAnnounce("Cleared monthly spend cap");
      } catch (err) {
        setSpendInputError(refusalText(err));
      }
      return;
    }
    const parsed = parseUsdToMicro(trimmed);
    if (parsed === null) {
      setSpendInputError("Enter a valid monthly USD cap such as 50.00, or leave blank");
      return;
    }
    setSpendInputError(null);
    try {
      await onUpdateSpend({ monthlyLimitMicroUsd: parsed });
      onAnnounce(`Monthly spend cap set to ${formatMicroUsd(parsed)}`);
    } catch (err) {
      setSpendInputError(refusalText(err));
    }
  };

  const commitPerCallCap = async () => {
    const parsed = parseUsdToMicro(perCallDraft);
    if (parsed === null) {
      setSpendInputError("Enter a valid per-request USD cap such as 0.50");
      return;
    }
    setSpendInputError(null);
    try {
      await onUpdateSpend({ perCallLimitMicroUsd: parsed });
      onAnnounce(`Per-request cap set to ${formatMicroUsd(parsed)}`);
    } catch (err) {
      setSpendInputError(refusalText(err));
    }
  };

  const toggleNetwork = async (netId: string) => {
    const current = new Set(state.spendPolicy.allowedNetworks);
    if (current.has(netId)) current.delete(netId);
    else current.add(netId);
    try {
      await onUpdateSpend({ allowedNetworks: Array.from(current) });
    } catch (err) {
      setSpendInputError(refusalText(err));
    }
  };

  const runGatewayCheck = async () => {
    setCheckingDoor(true);
    try {
      const check = await cloakIpc.testDoorConnection();
      setDoorCheck(check);
      onAnnounce(check.summary);
    } catch (err) {
      onAnnounce(refusalText(err));
    } finally {
      setCheckingDoor(false);
    }
  };

  return (
    <div className="mx-auto max-w-[860px] space-y-5 pb-8">
      <header className="space-y-3">
        <h1 className="text-[22px] font-semibold tracking-tight">Apps &amp; Firewall</h1>
        <div className="max-w-[440px]">
          <SegmentedControl<AppsViewTab>
            ariaLabel="Apps and Firewall section"
            value={activeTab}
            onChange={setActiveTab}
            options={[
              { value: "apps", label: "Apps & Firewall" },
              { value: "activity", label: "Activity" },
              { value: "permissions", label: "Permissions" },
            ]}
          />
        </div>
      </header>

      {activeTab === "activity" && <UnifiedActivityPanel />}

      {activeTab === "permissions" && (
        <PermissionsCenterPanel
          doorPort={state.doorPort}
          apps={apps}
          onPreviewHud={onPreviewPermissionHud ?? (async () => {})}
          onAnnounce={onAnnounce}
        />
      )}

      {activeTab === "apps" && (
        <>

      {/* ================================================================
          CARD 1 — Apps on this PC
         ================================================================ */}
      <section aria-labelledby="card-apps-heading" className="cloak-card p-5 space-y-4">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div>
            <h2 id="card-apps-heading" className="text-[15px] font-semibold tracking-tight">
              Connected Apps
            </h2>
          </div>
          <button
            type="button"
            onClick={() => setConnecting(true)}
            className="cloak-btn-secondary inline-flex items-center gap-1.5"
          >
            <Plus aria-hidden="true" className="h-3.5 w-3.5" />
            Connect app…
          </button>
        </div>

        {/* Gateway Status + Spend + Pause */}
        <div
          className="flex flex-wrap items-center justify-between gap-3 rounded-[8px] p-3.5"
          style={{
            background: "var(--bg-card-subtle)",
            border: "1px solid var(--border-hairline)",
          }}
        >
          <div className="flex items-start gap-2.5 min-w-0">
            {state.doorPaused ? (
              <PauseCircle
                aria-hidden="true"
                className="mt-0.5 h-5 w-5 shrink-0"
                style={{ color: "var(--status-amber)" }}
              />
            ) : state.door.state === "open" ? (
              <CheckCircle2
                aria-hidden="true"
                className="mt-0.5 h-5 w-5 shrink-0"
                style={{ color: "var(--status-green)" }}
              />
            ) : (
              <CircleDashed
                aria-hidden="true"
                className="mt-0.5 h-5 w-5 shrink-0"
                style={{ color: "var(--text-secondary)" }}
              />
            )}
            <div className="min-w-0">
              <div className="flex flex-wrap items-center gap-2">
                <span className="text-[13.5px] font-semibold">
                  {state.doorPaused ? "Connected apps paused" : doorTitle(state.door)}
                </span>
                <span
                  className="tabular-nums text-[12px]"
                  style={{ color: "var(--text-secondary)" }}
                >
                  Today: {formatMicroUsd(state.spendSnapshot.spentTodayMicroUsd)}
                  {state.spendPolicy.enabled
                    ? ` / ${formatMicroUsd(state.spendPolicy.dailyLimitMicroUsd)}`
                    : " (no daily cap)"}
                </span>
              </div>
              <p className="mt-0.5 text-[12px]" style={{ color: "var(--text-secondary)" }}>
                {state.doorPaused
                  ? "New and queued Connected App requests are blocked. Local Chat stays ready."
                  : "Only apps on this PC can connect, and every request passes Privacy Shield first."}
              </p>
            </div>
          </div>

          <button
            type="button"
            onClick={() => void onSetPaused(!state.doorPaused)}
            className="cloak-btn-secondary inline-flex shrink-0 items-center gap-1.5"
          >
            {state.doorPaused ? (
              <>
                <PlayCircle aria-hidden="true" className="h-3.5 w-3.5" />
                Resume
              </>
            ) : (
              <>
                <PauseCircle aria-hidden="true" className="h-3.5 w-3.5" />
                Pause apps
              </>
            )}
          </button>
        </div>

        {/* Beside a closed door, Cloak's state and its start (the Mac's `StartRow`). */}
        {state.door.state === "closed" && !state.doorPaused && (
          <div className="flex items-center justify-between gap-3">
            <p className="min-w-0 text-[12px]" style={{ color: "var(--text-secondary)" }}>
              {cloudStop
                ? cloudStop.startAgain
                  ? cloudStop.title
                  : `${cloudStop.title} ${cloudStop.remedy}`
                : "Cloak isn't running."}
            </p>
            {(!cloudStop || cloudStop.startAgain) && (
              <button
                type="button"
                disabled={startingCloak}
                onClick={() => void startCloak()}
                className="cloak-btn-secondary inline-flex shrink-0 items-center gap-1.5"
              >
                <PlayCircle aria-hidden="true" className="h-3.5 w-3.5" />
                {startingCloak ? "Starting…" : cloudStop ? "Start Again" : "Start"}
              </button>
            )}
          </div>
        )}

        {state.door.state === "refused" && (
          <div className="flex items-center justify-between gap-3">
            <p className="min-w-0 text-[12px]" style={{ color: "var(--text-secondary)" }}>
              {doorRefusalWords(state.door.refusal)}
            </p>
            <div className="flex shrink-0 items-center gap-1.5">
              {state.door.refusal.kind === "portTaken" && (
                <button type="button" onClick={changePort} className="cloak-btn-secondary">
                  Change Port…
                </button>
              )}
              <button
                type="button"
                onClick={() => void cloakIpc.openDoorAgain()}
                className="cloak-btn-secondary"
              >
                Try Again
              </button>
            </div>
          </div>
        )}

        {/* Detected Coding Agents (12 tools w/ WSL2 badge) */}
        <div className="space-y-2.5">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <h3 className="text-[13px] font-semibold">
              Coding agents ({tools.length})
            </h3>
            <div className="inline-flex items-center gap-1" role="group" aria-label="Filter coding agents">
              {(
                supportsWsl2(state.platform)
                  ? ([
                      ["all", `All (${tools.length})`],
                      ["wired", `Wired (${wiredCount})`],
                      ["wsl", `WSL2 (${wslCount})`],
                    ] as const)
                  : ([
                      ["all", `All (${tools.length})`],
                      ["wired", `Wired (${wiredCount})`],
                    ] as const)
              ).map(([id, label]) => (
                <button
                  key={id}
                  type="button"
                  onClick={() => setToolFilter(id)}
                  className="rounded-[5px] px-2.5 py-1 text-[11.5px] font-medium cursor-pointer transition-colors duration-150"
                  style={
                    toolFilter === id
                      ? {
                          background: "var(--cta-bg)",
                          color: "var(--cta-text)",
                        }
                      : {
                          background: "var(--bg-hover)",
                          color: "var(--text-secondary)",
                        }
                  }
                >
                  {label}
                </button>
              ))}
            </div>
          </div>

          <div
            className="divide-y rounded-[8px]"
            style={{
              border: "1px solid var(--border-hairline)",
              background: "var(--bg-card)",
            }}
          >
            {filteredTools.length === 0 ? (
              <div className="px-3.5 py-4 text-[12.5px]" style={{ color: "var(--text-secondary)" }}>
                {toolFilter === "all"
                  ? `No coding agents found on this ${deviceNoun(state.platform)} yet. Install Claude Code, Codex, OpenCode, Goose, Aider, Cline, Continue or Zed, or use Connect app… for any other tool.`
                  : `No ${toolFilter === "wired" ? "wired" : "WSL2"} coding agents detected yet.`}
              </div>
            ) : (
              filteredTools.map((tool, index) => {
              const isBusy = busyToolId === tool.id;
              const isTesting = testingToolId === tool.id;
              const testRes = toolTestMap[tool.id];
              return (
                <div
                  key={tool.id}
                  className="px-3.5 py-2.5 space-y-1.5"
                  style={
                    index > 0
                      ? { borderTop: "1px solid var(--border-hairline)" }
                      : undefined
                  }
                >
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <div className="flex items-center gap-2.5 min-w-0 flex-1">
                      {tool.wired ? (
                        <ShieldCheck
                          aria-hidden="true"
                          className="h-4 w-4 shrink-0"
                          style={{ color: "var(--status-green)" }}
                        />
                      ) : (
                        <Terminal
                          aria-hidden="true"
                          className="h-4 w-4 shrink-0"
                          style={{ color: "var(--text-muted)" }}
                        />
                      )}
                      <div className="min-w-0 flex-1">
                        <div className="flex flex-wrap items-center gap-1.5">
                          <span className="text-[13px] font-medium">{tool.name}</span>
                          {tool.wsl && (
                            <span
                              className="rounded-[4px] px-1.5 py-0.5 text-[10.5px] font-semibold tracking-wide"
                              style={{
                                background: "var(--bg-hover)",
                                border: "1px solid var(--border-strong)",
                                color: "var(--text-secondary)",
                              }}
                            >
                              WSL2
                            </span>
                          )}
                          {tool.wired && (
                            <StatusPill tone="green">Wired</StatusPill>
                          )}
                        </div>
                        <p
                          className="font-mono-cloak truncate text-[11.5px]"
                          style={{ color: "var(--text-muted)" }}
                          title={tool.path}
                        >
                          {tool.path}
                        </p>
                      </div>
                    </div>

                    <div className="flex shrink-0 items-center gap-1.5">
                      {tool.wired ? (
                        <>
                          <button
                            type="button"
                            disabled={isBusy || isTesting}
                            onClick={() => void handleTestTool(tool)}
                            className="cloak-btn-secondary"
                          >
                            {isTesting ? "Testing…" : "Test"}
                          </button>
                          <button
                            type="button"
                            disabled={isBusy || isTesting}
                            onClick={() => void handleUnwire(tool)}
                            className="cloak-btn-secondary"
                          >
                            Disconnect
                          </button>
                        </>
                      ) : (
                        <button
                          type="button"
                          disabled={isBusy}
                          onClick={() => void handleWire(tool)}
                          className="cloak-btn-primary"
                        >
                          {isBusy ? "Connecting…" : "Connect 1-Click"}
                        </button>
                      )}
                    </div>
                  </div>

                  {testRes && (
                    <div
                      className="flex items-center gap-1.5 pl-6 text-[11.5px] tabular-nums"
                      style={{
                        color: testRes.ok
                          ? "var(--text-secondary)"
                          : "var(--status-amber)",
                      }}
                    >
                      {testRes.ok ? (
                        <CheckCircle2
                          aria-hidden="true"
                          className="h-3.5 w-3.5 shrink-0"
                          style={{ color: "var(--status-green)" }}
                        />
                      ) : (
                        <AlertTriangle
                          aria-hidden="true"
                          className="h-3.5 w-3.5 shrink-0"
                          style={{ color: "var(--status-amber)" }}
                        />
                      )}
                      <span>{testRes.summary}</span>
                    </div>
                  )}
                </div>
              );
            })
            )}
          </div>

          {lastWire && (
            <div
              className="rounded-[8px] p-3 space-y-2"
              style={{
                background: "var(--status-green-bg)",
                border: "1px solid var(--status-green-border)",
              }}
            >
              <div className="flex items-start gap-2 text-[12.5px]">
                <CheckCircle2
                  aria-hidden="true"
                  className="mt-0.5 h-4 w-4 shrink-0"
                  style={{ color: "var(--status-green)" }}
                />
                <div className="min-w-0 flex-1">
                  <p className="font-medium">{lastWire.summary}</p>
                  <p className="font-mono-cloak text-[11.5px]" style={{ color: "var(--text-secondary)" }}>
                    File: {lastWire.configPath}
                  </p>
                </div>
              </div>
              {lastWire.launchHint && (
                <CopySnippet
                  value={lastWire.launchHint}
                  label={`${lastWire.toolName} launch command`}
                  onCopied={onAnnounce}
                />
              )}
            </div>
          )}

          {wireError && (
            <p role="alert" className="text-[12.5px]" style={{ color: "var(--status-red)" }}>
              {wireError}
            </p>
          )}
        </div>

        {/* Connected Apps with Scoped Keys */}
        <div className="space-y-2">
          <h3 className="text-[13px] font-semibold">
            App keys ({apps.length})
          </h3>
          {apps.length === 0 ? (
            <p className="text-[12.5px]" style={{ color: "var(--text-secondary)" }}>
              No custom apps connected yet. Use Connect 1-Click above, or add a key for any OpenAI or Anthropic script.
            </p>
          ) : (
            <div
              className="divide-y rounded-[8px]"
              style={{
                border: "1px solid var(--border-hairline)",
                background: "var(--bg-card-subtle)",
              }}
            >
              {apps.map((app, idx) => (
                <div
                  key={app.id}
                  className="flex flex-wrap items-center justify-between gap-2 px-3.5 py-2.5"
                  style={
                    idx > 0
                      ? { borderTop: "1px solid var(--border-hairline)" }
                      : undefined
                  }
                >
                  <div className="min-w-0">
                    <div className="flex flex-wrap items-center gap-2">
                      <span className="text-[13px] font-medium">{app.name}</span>
                      <code
                        className="font-mono-cloak text-[11.5px]"
                        style={{ color: "var(--text-muted)" }}
                      >
                        {app.keyPrefix}
                      </code>
                      {app.paused ? (
                        <StatusPill tone="amber">Paused</StatusPill>
                      ) : (
                        <StatusPill tone={app.effectiveRoute === "local" ? "green" : "neutral"}>
                          {destinationLabel(app)}
                        </StatusPill>
                      )}
                      {app.projectId && (
                        <StatusPill tone="neutral">
                          {state.projectProfiles.find((p) => p.id === app.projectId)?.name ?? "Project"}
                        </StatusPill>
                      )}
                    </div>
                    <p
                      className="tabular-nums text-[11.5px]"
                      style={{ color: "var(--text-secondary)" }}
                    >
                      {appSpendLine(app)}
                      {!app.localOnly && app.allowedAlternatives.length > 0
                        ? ` · +${app.allowedAlternatives.length} ${
                            app.allowedAlternatives.length === 1 ? "alternative" : "alternatives"
                          }`
                        : ""}
                    </p>
                  </div>
                  <div className="flex flex-wrap items-center gap-2">
                    <button
                      type="button"
                      aria-label={
                        app.pinned
                          ? `Unpin ${app.name} from the Cloak menu`
                          : `Pin ${app.name} to the Cloak menu`
                      }
                      title={
                        app.pinned
                          ? "Remove this shortcut from the Cloak menu."
                          : "Pin to the Cloak menu to switch private cloud on or off."
                      }
                      onClick={() => void handleTogglePin(app)}
                      className="cloak-btn-secondary inline-flex items-center gap-1"
                    >
                      <Pin
                        aria-hidden="true"
                        className="h-3.5 w-3.5"
                        fill={app.pinned ? "currentColor" : "none"}
                      />
                      {app.pinned ? "Pinned" : "Pin"}
                    </button>
                    <button
                      type="button"
                      aria-label={app.paused ? `Resume ${app.name}` : `Pause ${app.name}`}
                      onClick={() => void handleTogglePause(app)}
                      className="cloak-btn-secondary inline-flex items-center gap-1"
                    >
                      {app.paused ? (
                        <PlayCircle aria-hidden="true" className="h-3.5 w-3.5" />
                      ) : (
                        <PauseCircle aria-hidden="true" className="h-3.5 w-3.5" />
                      )}
                      {app.paused ? "Resume" : "Pause"}
                    </button>
                    <button
                      type="button"
                      aria-label={`Rules for ${app.name}`}
                      onClick={() => setRulesAppId(app.id)}
                      className="cloak-btn-secondary inline-flex items-center gap-1"
                    >
                      <SlidersHorizontal aria-hidden="true" className="h-3.5 w-3.5" />
                      Rules…
                    </button>
                    <button
                      type="button"
                      aria-label={`Revoke key for ${app.name}`}
                      onClick={() => void handleRemoveApp(app)}
                      className="cloak-btn-secondary inline-flex items-center gap-1"
                    >
                      <Trash2 aria-hidden="true" className="h-3.5 w-3.5" />
                      Revoke
                    </button>
                  </div>
                </div>
              ))}
            </div>
          )}
        </div>

        {/* Compact Default Route + Collapsible Smart Failover */}
        <div
          className="space-y-3 pt-3"
          style={{ borderTop: "1px solid var(--border-hairline)" }}
        >
          <div className="flex flex-wrap items-center justify-between gap-3">
            <div>
              <label htmlFor="default-route-select" className="text-[13px] font-semibold block">
                Default route for Connected Apps
              </label>
              <p className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
                Limited by Allowed connections ({state.securityProfile === "localOnly" ? "Local PC only" : state.securityProfile === "anonCloud" ? "zkAPI only" : "Cloud allowed"}).
              </p>
            </div>
            <select
              id="default-route-select"
              value={state.defaultRoute}
              onChange={(e) =>
                void onSetDefaultRoute(e.target.value as DoorRoute)
              }
              className="cloak-input min-w-[190px]"
            >
              {ALL_ROUTES.map((route) => {
                const allowed = routeAllowedInProfile(route, state.securityProfile);
                return (
                  <option key={route} value={route} disabled={!allowed}>
                    {DOOR_ROUTE_META[route].label}
                    {!allowed ? " (not allowed)" : ""}
                  </option>
                );
              })}
            </select>
          </div>

          <Disclosure
            title="Model & failover"
            subtitle={`${state.doorModel || "Auto"} · Failover ${state.smartAutoFailover ? "on" : "off"}`}
            open={showRouteOptions}
            onToggle={() => setShowRouteOptions((v) => !v)}
          >
            <div className="flex flex-wrap items-center justify-between gap-3">
              <div>
                <label htmlFor="door-model-input" className="text-[12.5px] font-medium block">
                  Default model
                </label>
                <p className="text-[11.5px]" style={{ color: "var(--text-secondary)" }}>
                  For every app whose rules name no model.
                </p>
              </div>
              <input
                id="door-model-input"
                type="text"
                value={doorModelDraft}
                onChange={(e) => setDoorModelDraft(e.target.value)}
                onBlur={() => void commitDoorModel()}
                onKeyDown={(e) => {
                  if (e.key === "Enter") void commitDoorModel();
                }}
                placeholder="Auto"
                spellCheck={false}
                autoComplete="off"
                className="cloak-input font-mono-cloak w-full sm:w-[220px]"
              />
            </div>
            <div className="flex items-center justify-between gap-3">
              <div>
                <label htmlFor="smart-failover-switch" className="text-[12.5px] font-medium block">
                  Smart Private Cloud failover
                </label>
                <p className="text-[11.5px]" style={{ color: "var(--text-secondary)" }}>
                  If a cloud provider is busy or down, Cloak tries the next one your Allowed connections permit. Never goes beyond Local PC only or zkAPI only.
                </p>
              </div>
              <Switch
                id="smart-failover-switch"
                label="Smart Private Cloud failover"
                disabled={state.securityProfile !== "privateCloud"}
                checked={state.smartAutoFailover}
                onChange={(next) => void onSetDefaultRoute(state.defaultRoute, next)}
              />
            </div>
          </Disclosure>
        </div>
      </section>

      {/* ================================================================
          CARD 2 — Cloak Firewall
         ================================================================ */}
      <section aria-labelledby="card-firewall-heading" className="cloak-card p-5 space-y-4">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div>
            <h2 id="card-firewall-heading" className="text-[15px] font-semibold tracking-tight">
              Cloak Firewall
            </h2>
          </div>

          <div className="flex items-center gap-2">
            {state.firewallLevel === "custom" ? (
              <>
                <StatusPill
                  tone="amber"
                  icon={<SlidersHorizontal aria-hidden="true" className="h-3 w-3" />}
                >
                  Custom
                </StatusPill>
                <button
                  type="button"
                  onClick={() => void onApplyPreset("standard")}
                  className="cloak-btn-secondary"
                >
                  Reset
                </button>
              </>
            ) : (
              <StatusPill
                tone="green"
                icon={<ShieldCheck aria-hidden="true" className="h-3 w-3" />}
              >
                {FIREWALL_PRESET_META[state.firewallLevel].title}
              </StatusPill>
            )}
          </div>
        </div>

        {/* Spend ledger quarantine banner */}
        {state.spendSnapshot.corruptLedgerReason && (
          <div
            role="alert"
            className="rounded-[8px] p-3.5 space-y-1"
            style={{
              background: "var(--status-amber-bg)",
              border: "1px solid var(--status-amber-border)",
            }}
          >
            <p className="text-[13px] font-semibold" style={{ color: "var(--status-amber)" }}>
              Spending blocked
            </p>
            <p className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
              Cloak could not verify your spending history ({state.spendSnapshot.corruptLedgerReason}).
              {state.spendSnapshot.quarantinedFile &&
                ` The unreadable file was kept as ${state.spendSnapshot.quarantinedFile}.`}{" "}
              Paid cloud requests stay blocked until you reset the ledger.
            </p>
            <div className="flex flex-wrap gap-2 pt-1.5">
              {state.spendSnapshot.quarantinedFile && (
                <button
                  type="button"
                  onClick={() => void revealLedgerBackup()}
                  className="cloak-btn-secondary"
                >
                  Reveal Backup
                </button>
              )}
              <button
                type="button"
                onClick={() => setConfirmingLedgerReset(true)}
                className="cloak-btn-primary"
              >
                Reset Ledger
              </button>
            </div>
          </div>
        )}

        <SegmentedControl<FirewallPreset>
          ariaLabel="Cloak Firewall level"
          value={activePreset}
          onChange={(next) => void onApplyPreset(next)}
          options={[
            { value: "standard", label: "Standard" },
            { value: "strict", label: "Strict" },
            { value: "paranoid", label: "Paranoid" },
          ]}
        />

        <p className="text-[12.5px]" style={{ color: "var(--text-secondary)" }}>
          {activePreset
            ? FIREWALL_PRESET_META[activePreset].summary
            : "Your own mix of rules. Pick a preset above, or change single rules below."}
        </p>

        {state.firewallCustomHighlights.length > 0 && (
          <p className="text-[12px] font-medium" style={{ color: "var(--status-amber)" }}>
            Customizations: {state.firewallCustomHighlights.join(" · ")}
          </p>
        )}

        {/* Private words */}
        <div className="flex flex-wrap items-center justify-between gap-3 pt-1">
          <div className="min-w-0">
            <label htmlFor="private-words-input" className="text-[13px] font-medium block">
              Private words
            </label>
            <p className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
              Names, companies or project names, separated by commas. Cloak replaces them with placeholders before anything leaves this PC.
            </p>
            {(() => {
              const activeProj = state.projectProfiles.find((p) => p.id === state.activeProjectId);
              if (!activeProj || !activeProj.privateTerms.trim()) return null;
              return (
                <p className="mt-1 text-[11.5px]" style={{ color: "var(--status-green)" }}>
                  Active project “{activeProj.name}” adds extra private words automatically.
                </p>
              );
            })()}
          </div>
          <input
            id="private-words-input"
            type="text"
            value={privateWordsDraft}
            onChange={(e) => setPrivateWordsDraft(e.target.value)}
            onBlur={() => void commitPrivateWords()}
            onKeyDown={(e) => {
              if (e.key === "Enter") void commitPrivateWords();
            }}
            placeholder="e.g. Acme Labs, cedar-relay, alice.eth"
            className="cloak-input w-full sm:w-[290px]"
          />
        </div>

        {/* Single Daily Spend Cap */}
        <div
          className="flex flex-wrap items-center justify-between gap-3 pt-3"
          style={{ borderTop: "1px solid var(--border-hairline)" }}
        >
          <div>
            <label htmlFor="daily-cap-input" className="text-[13px] font-medium block">
              Daily spend cap
            </label>
            <p className="tabular-nums text-[12px]" style={{ color: "var(--text-secondary)" }}>
              Today: {formatMicroUsd(state.spendSnapshot.spentTodayMicroUsd)}
              {state.spendPolicy.enabled
                ? ` / ${formatMicroUsd(state.spendPolicy.dailyLimitMicroUsd)}`
                : " · Cap paused"}
            </p>
          </div>
          <div className="flex items-center gap-2.5">
            {state.spendPolicy.enabled && (
              <div className="flex items-center gap-1.5">
                <span className="text-[13px]" style={{ color: "var(--text-secondary)" }}>
                  $
                </span>
                <input
                  id="daily-cap-input"
                  type="text"
                  inputMode="decimal"
                  value={dailyDraft}
                  onChange={(e) => setDailyDraft(e.target.value)}
                  onBlur={() => void commitDailyCap()}
                  onKeyDown={(e) => {
                    if (e.key === "Enter") void commitDailyCap();
                  }}
                  aria-label="Daily spend cap in USD"
                  className="cloak-input font-mono-cloak tabular-nums w-[82px]"
                />
                <span className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
                  / day
                </span>
              </div>
            )}
            <Switch
              label="Enable daily spend cap"
              checked={state.spendPolicy.enabled}
              onChange={(enabled) => void onUpdateSpend({ enabled })}
            />
          </div>
        </div>

        {spendInputError && (
          <p role="alert" className="text-[12px]" style={{ color: "var(--status-amber)" }}>
            {spendInputError}
          </p>
        )}

        {/* Expandable: More limits & receipts */}
        <Disclosure
          title="More limits & receipts"
          subtitle={`This month: ${formatMicroUsd(state.spendSnapshot.spentThisMonthMicroUsd)}`}
          open={showMoreSpend}
          onToggle={() => setShowMoreSpend((v) => !v)}
        >
          <div className="grid gap-3 sm:grid-cols-2">
            <div className="space-y-1">
              <label htmlFor="monthly-cap-input" className="text-[12px] font-medium block">
                Monthly cap (USD)
              </label>
              <div className="flex items-center gap-1.5">
                <span style={{ color: "var(--text-secondary)" }}>$</span>
                <input
                  id="monthly-cap-input"
                  type="text"
                  inputMode="decimal"
                  value={monthlyDraft}
                  onChange={(e) => setMonthlyDraft(e.target.value)}
                  onBlur={() => void commitMonthlyCap()}
                  placeholder="50.00"
                  className="cloak-input font-mono-cloak tabular-nums w-[110px]"
                />
              </div>
            </div>

            <div className="space-y-1">
              <label htmlFor="per-call-cap-input" className="text-[12px] font-medium block">
                Max per request (USD)
              </label>
              <div className="flex items-center gap-1.5">
                <span style={{ color: "var(--text-secondary)" }}>$</span>
                <input
                  id="per-call-cap-input"
                  type="text"
                  inputMode="decimal"
                  value={perCallDraft}
                  onChange={(e) => setPerCallDraft(e.target.value)}
                  onBlur={() => void commitPerCallCap()}
                  placeholder="0.50"
                  className="cloak-input font-mono-cloak tabular-nums w-[110px]"
                />
              </div>
            </div>
          </div>

          <div className="space-y-1.5">
            <span className="text-[12px] font-medium block">Allowed networks</span>
            <div className="flex flex-wrap gap-1.5">
              {ALL_PAYMENT_NETWORKS.map((net) => {
                const active = state.spendPolicy.allowedNetworks.includes(net.id);
                return (
                  <button
                    key={net.id}
                    type="button"
                    aria-pressed={active}
                    title={net.chain}
                    onClick={() => void toggleNetwork(net.id)}
                    className="rounded-full px-3 py-1 text-[12px] font-medium cursor-pointer transition-colors duration-150"
                    style={
                      active
                        ? {
                            background: "var(--cta-bg)",
                            color: "var(--cta-text)",
                          }
                        : {
                            background: "var(--bg-card)",
                            border: "1px solid var(--border-strong)",
                            color: "var(--text-secondary)",
                          }
                    }
                  >
                    {net.label}
                  </button>
                );
              })}
            </div>
          </div>

          {state.securityProfile !== "localOnly" && (
            <div className="flex items-center justify-between gap-3">
              <span className="text-[12px] font-medium">Funds</span>
              <button type="button" onClick={onOpenFunds} className="cloak-btn-secondary">
                Private Cloud &amp; Wallets
              </button>
            </div>
          )}

          {state.spendSnapshot.recentReceipts.length > 0 && (
            <div className="space-y-1.5 pt-1">
              <div className="flex items-center justify-between gap-3">
                <p className="text-[12px] font-medium">Receipts</p>
                <button
                  type="button"
                  onClick={() => void clearReceipts()}
                  className="cloak-btn-secondary"
                >
                  Clear Receipts
                </button>
              </div>
              <div
                className="divide-y rounded-[6px]"
                style={{
                  background: "var(--bg-card)",
                  border: "1px solid var(--border-hairline)",
                }}
              >
                {state.spendSnapshot.recentReceipts.map((r, i) => (
                  <div
                    key={r.id}
                    className="flex items-center justify-between gap-3 px-3 py-2 text-[12px]"
                    style={
                      i > 0
                        ? { borderTop: "1px solid var(--border-hairline)" }
                        : undefined
                    }
                  >
                    <div className="min-w-0">
                      <p className="font-medium truncate">{r.service}</p>
                      <p className="text-[11px]" style={{ color: "var(--text-muted)" }}>
                        {r.railLabel ?? `${r.network} · ${r.asset}`} · {r.leavesThisPc}
                      </p>
                    </div>
                    <div className="text-right shrink-0 tabular-nums">
                      <p className="font-semibold">
                        {r.usageDetailSummary ??
                          formatMicroUsd(r.actualChargeMicroUsd ?? r.authorizedMaxMicroUsd)}
                      </p>
                      <p
                        className="text-[11px]"
                        style={{
                          color:
                            r.status === "ambiguous"
                              ? "var(--status-amber)"
                              : r.status === "failed"
                                ? "var(--status-red)"
                                : "var(--status-green)",
                        }}
                      >
                        {r.status}
                        {r.costSource === "reported"
                          ? " · reported"
                          : r.costSource === "estimated"
                            ? " · estimated"
                            : r.costSource === "unknown"
                              ? " · unknown"
                              : ""}
                      </p>
                    </div>
                  </div>
                ))}
              </div>
            </div>
          )}
        </Disclosure>

        {/* Expandable: Customize firewall rules */}
        <Disclosure
          title="Customize firewall rules"
          open={showCustomizeRules}
          onToggle={() => setShowCustomizeRules((v) => !v)}
        >
          <div className="divide-y" style={{ borderColor: "var(--border-hairline)" }}>
            <RuleToggleRow
              title="Block secrets"
              description="Stops a request when Cloak detects a credential or recovery phrase. Secrets are never logged or restored."
              checked={fw.blockSecrets}
              onChange={(v) => void onUpdateRule({ blockSecrets: v })}
            />
            {fw.blockSecrets && (
              <RuleToggleRow
                title="Interactive alert banner"
                description="Shows a brief floating banner (Block, Scrub & Send, or Reroute Local) when a secret is caught. Automatically blocks on timeout."
                checked={fw.tripwireHud}
                onChange={(v) => void onUpdateRule({ tripwireHud: v })}
                extraAction={
                  <button
                    type="button"
                    onClick={() => void onPreviewTripwire()}
                    className="cloak-btn-secondary"
                  >
                    Preview Alert
                  </button>
                }
              />
            )}
            <RuleToggleRow
              title="Replace personal details"
              description="Replaces emails, wallet addresses, ENS names, user paths, IP addresses and your Private words with placeholders."
              checked={fw.maskEntities}
              onChange={(v) => void onUpdateRule({ maskEntities: v })}
            />

            {fw.maskEntities && (
              <div
                className="py-3 space-y-2.5"
                style={{ borderTop: "1px solid var(--border-hairline)" }}
              >
                <div className="flex items-start justify-between gap-4">
                  <div className="min-w-0 flex-1 space-y-0.5">
                    <p className="text-[13px] font-medium">Smart masking (on-device neural NER)</p>
                    <p className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
                      Runs a pure-C quantized transformer ({neuralStatus?.formattedSize ?? "12.1 MB"}, Apache-2.0) locally on CPU to mask people, companies, phone numbers, street addresses, IDs, financial accounts, and dates of birth. Downloaded only when you choose.
                    </p>
                  </div>
                  <Switch
                    label="Smart masking (on-device neural NER)"
                    checked={Boolean(state.neuralPii)}
                    disabled={neuralBusy}
                    onChange={(next) => void handleToggleNeuralPii(next)}
                  />
                </div>

                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="flex flex-wrap items-center gap-2">
                    {neuralBusy || neuralStatus?.status.state === "downloading" ? (
                      <StatusPill tone="amber">Downloading…</StatusPill>
                    ) : neuralStatus?.status.state === "loading" ? (
                      <StatusPill tone="amber">Loading…</StatusPill>
                    ) : neuralStatus?.status.state === "ready" ? (
                      <StatusPill tone={state.neuralPii ? "green" : "neutral"}>
                        {state.neuralPii ? "On · Ready" : "Installed · Off"}
                      </StatusPill>
                    ) : neuralStatus?.status.state === "installed" ? (
                      <StatusPill tone="neutral">Installed · Off</StatusPill>
                    ) : neuralStatus?.status.state === "failed" ? (
                      <StatusPill tone="red">Failed</StatusPill>
                    ) : (
                      <StatusPill tone="neutral">Not downloaded</StatusPill>
                    )}
                    {neuralStatus?.buildInfo && (
                      <span className="text-[11px]" style={{ color: "var(--text-muted)" }}>
                        NewmeanPII v{neuralStatus.modelVersion} · {neuralStatus.buildInfo}
                      </span>
                    )}
                  </div>

                  <div className="flex flex-wrap items-center gap-2">
                    {(!neuralStatus || neuralStatus.status.state === "notDownloaded") && (
                      <button
                        type="button"
                        disabled={neuralBusy}
                        onClick={() => void handleDownloadNeuralPii()}
                        className="cloak-btn-secondary"
                      >
                        Download {neuralStatus?.formattedSize ?? "12.1 MB"}
                      </button>
                    )}
                    {neuralStatus?.status.state === "failed" && (
                      <button
                        type="button"
                        disabled={neuralBusy}
                        onClick={() => void handleDownloadNeuralPii()}
                        className="cloak-btn-secondary"
                      >
                        Try Again
                      </button>
                    )}
                    {neuralStatus?.isInstalledOnDisk && (
                      <button
                        type="button"
                        disabled={neuralBusy}
                        onClick={() => void handleRemoveNeuralPii()}
                        className="cloak-btn-secondary"
                      >
                        Remove
                      </button>
                    )}
                  </div>
                </div>

                {(neuralError || neuralStatus?.status.state === "failed") && (
                  <p role="alert" className="text-[12px]" style={{ color: "var(--status-red)" }}>
                    {neuralError ??
                      (neuralStatus?.status.state === "failed" ? neuralStatus.status.message : "")}
                  </p>
                )}

                {state.neuralPii && (
                  <div
                    className="flex flex-wrap items-center justify-between gap-3 rounded-[8px] px-3 py-2.5"
                    style={{
                      background: "var(--bg-card-subtle)",
                      border: "1px solid var(--border-hairline)",
                    }}
                  >
                    <div className="min-w-0 flex-1">
                      <label htmlFor="neural-pii-failure-policy" className="text-[12.5px] font-medium block">
                        When Smart masking is unavailable
                      </label>
                      <p className="text-[11.5px]" style={{ color: "var(--text-secondary)" }}>
                        {fw.neuralPiiFailurePolicyIsBlock
                          ? "Block cloud requests until the model is ready (fail-closed default)."
                          : "Use basic regex checks and tag Connected Apps responses with X-Cloak-Privacy-Mode: degraded-regex-only."}
                      </p>
                    </div>
                    <select
                      id="neural-pii-failure-policy"
                      value={fw.neuralPiiFailurePolicyIsBlock ? "block" : "degrade"}
                      onChange={(e) =>
                        void onUpdateRule({
                          neuralPiiFailurePolicyIsBlock: e.target.value === "block",
                        })
                      }
                      className="cloak-input"
                    >
                      <option value="block">Block cloud requests</option>
                      <option value="degrade">Use basic checks</option>
                    </select>
                  </div>
                )}
              </div>
            )}

            <div
              className="flex flex-wrap items-center justify-between gap-3 py-3"
              style={{ borderTop: "1px solid var(--border-hairline)" }}
            >
              <div className="min-w-0 flex-1">
                <label htmlFor="rewrite-mode-select" className="text-[13px] font-medium block">
                  Rewrite wording
                </label>
                <p className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
                  {state.securityProfile === "anonCloud"
                    ? "Locked ON under zkAPI only. Rephrases prompts locally to reduce stylometric fingerprints."
                    : "Rephrases prompts locally while preserving code, paths, URLs, and meaning."}
                </p>
              </div>
              <select
                id="rewrite-mode-select"
                value={fw.rewriteMode}
                onChange={(e) =>
                  void onUpdateRule({
                    rewriteMode: e.target.value as FirewallRewriteMode,
                  })
                }
                className="cloak-input"
              >
                <option value="review">Review before sending</option>
                <option value="automatic">Automatic</option>
                <option value="off" disabled={state.securityProfile === "anonCloud"}>
                  Off
                </option>
              </select>
            </div>

            {state.securityProfile !== "localOnly" && (
              <>
                <RuleToggleRow
                  title="Tor for Boundless & Venice"
                  description="Hides your IP from Boundless and Venice (off uses faster direct HTTPS)."
                  checked={fw.tokenTor}
                  disabled={state.securityProfile === "anonCloud"}
                  onChange={(v) => void onUpdateRule({ tokenTor: v })}
                />
                <RuleToggleRow
                  title="Tor for NEAR AI"
                  description="Hides your IP from NEAR and Intel attestation servers."
                  checked={fw.nearTor}
                  onChange={(v) => void onUpdateRule({ nearTor: v })}
                />
                <RuleToggleRow
                  title="Require NEAR response signature"
                  description="Blocks NEAR replies that arrive unsigned. Replies with a bad signature are always blocked."
                  checked={fw.nearRequireSignature}
                  onChange={(v) => void onUpdateRule({ nearRequireSignature: v })}
                />
                <RuleToggleRow
                  title="Cover traffic"
                  description={
                    state.securityProfile === "anonCloud"
                      ? "Locked ON under zkAPI only. Fetches random public pages over Tor to blur prompt timing."
                      : "Periodically fetches random public pages over Tor while Cloak runs."
                  }
                  checked={fw.cover}
                  disabled={state.securityProfile === "anonCloud"}
                  onChange={(v) => void onUpdateRule({ cover: v })}
                />
              </>
            )}

            <RuleToggleRow
              title="Clipboard Secret Guard"
              description="Watches locally for newly copied API keys or private keys (skipping password managers) and offers 1-click Scrub or Clear."
              checked={fw.clipboardSecretGuard}
              onChange={(v) => void onUpdateRule({ clipboardSecretGuard: v })}
            />

            <div
              className="flex items-center justify-between gap-3 pt-3"
              style={{ borderTop: "1px solid var(--border-hairline)" }}
            >
              <div>
                <p className="text-[13px] font-medium">Restore names in replies</p>
                <p className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
                  Restores recognized placeholders in replies you see. Secret values and tool-call arguments are never restored.
                </p>
              </div>
              <StatusPill tone={fw.maskEntities ? "green" : "neutral"}>
                {fw.maskEntities ? "Active for replies" : "Off"}
              </StatusPill>
            </div>
          </div>
        </Disclosure>

        <SecretFirewallDemoCard onAnnounce={onAnnounce} />
      </section>

      {/* ================================================================
          CARD 3 — Recent Activity ("What Cloak blocked or sent")
         ================================================================ */}
      <section aria-labelledby="card-activity-heading" className="cloak-card p-5 space-y-3.5">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div>
            <h2 id="card-activity-heading" className="text-[15px] font-semibold tracking-tight">
              Activity
            </h2>
          </div>
          <p className="tabular-nums text-[12px]" style={{ color: "var(--text-secondary)" }}>
            24h: {activityStats.count} requests · {activityStats.blocked} blocked · {activityStats.masked} masked · {formatMicroUsd(activityStats.spend)}
          </p>
        </div>

        {activity.length === 0 ? (
          <p className="text-[13px]" style={{ color: "var(--text-secondary)" }}>
            Nothing sent yet. Requests from apps and Chat show here, kept in memory only.
          </p>
        ) : (
          <div
            className="divide-y rounded-[8px]"
            style={{
              border: "1px solid var(--border-hairline)",
              background: "var(--bg-card-subtle)",
            }}
          >
            {activity.map((entry, idx) => (
              <button
                key={entry.id}
                type="button"
                onClick={() => setInspectingEntry(entry)}
                className="flex w-full items-center justify-between gap-3 px-3.5 py-2.5 text-left cursor-pointer transition-colors duration-150 hover:bg-[var(--bg-hover)]"
                style={
                  idx > 0
                    ? { borderTop: "1px solid var(--border-hairline)" }
                    : undefined
                }
              >
                <div className="min-w-0 flex-1 space-y-0.5">
                  <div className="flex flex-wrap items-center gap-2">
                    <span className="text-[13px] font-medium">{entry.appName}</span>
                    <StatusPill
                      tone={
                        entry.status === "blocked"
                          ? "red"
                          : entry.status === "scrubbed"
                            ? "amber"
                            : "green"
                      }
                      icon={
                        entry.status === "blocked" ? (
                          <ShieldAlert aria-hidden="true" className="h-3 w-3" />
                        ) : (
                          <Activity aria-hidden="true" className="h-3 w-3" />
                        )
                      }
                    >
                      {entry.status === "blocked"
                        ? "Blocked"
                        : entry.status === "scrubbed"
                          ? "Scrubbed"
                          : "Allowed"}
                    </StatusPill>
                    <span className="text-[11.5px]" style={{ color: "var(--text-muted)" }}>
                      {DOOR_ROUTE_META[entry.route].shortLabel} · {entry.model}
                    </span>
                  </div>
                  <p className="truncate text-[12px]" style={{ color: "var(--text-secondary)" }}>
                    {entry.summary}
                  </p>
                </div>
                <div className="shrink-0 text-right tabular-nums">
                  <p className="text-[12.5px] font-semibold">
                    {formatMicroUsd(entry.costMicroUsd)}
                  </p>
                  <p className="text-[11px]" style={{ color: "var(--text-muted)" }}>
                    {formatRelativeTime(entry.timestamp)}
                  </p>
                </div>
              </button>
            ))}
          </div>
        )}
      </section>

      {/* ================================================================
          Collapsed Bottom Disclosure — Advanced & Connection Details
         ================================================================ */}
      <Disclosure
        title="Advanced"
        open={showAdvanced}
        onToggle={() => setShowAdvanced((v) => !v)}
      >
        <div className="space-y-3">
          <div className="flex flex-wrap items-center justify-between gap-3">
            <div className="min-w-0">
              <label htmlFor="door-port-input" className="text-[12px] font-medium block">
                Port
              </label>
              {portProblem ? (
                <p role="alert" className="text-[11.5px]" style={{ color: "var(--status-red)" }}>
                  {portProblem}
                </p>
              ) : (
                <p className="text-[11.5px]" style={{ color: "var(--text-secondary)" }}>
                  Only apps on this PC can connect.
                </p>
              )}
            </div>
            <div className="flex items-center gap-1.5">
              <input
                id="door-port-input"
                type="text"
                inputMode="numeric"
                value={portDraft}
                onChange={(e) => {
                  setPortDraft(e.target.value);
                  setPortProblem(null);
                }}
                onKeyDown={(e) => {
                  if (e.key === "Enter") void savePort();
                }}
                placeholder="8742"
                aria-invalid={portProblem !== null}
                className="cloak-input font-mono-cloak tabular-nums w-[82px] text-right"
              />
              <button
                type="button"
                disabled={portDraft.trim() === String(state.doorPort)}
                onClick={() => void savePort()}
                className="cloak-btn-secondary"
              >
                Save
              </button>
            </div>
          </div>

          <div className="grid gap-3 sm:grid-cols-2">
            <div className="space-y-1">
              <span className="text-[12px] font-medium block">OpenAI Base URL</span>
              <CopySnippet
                value={`http://127.0.0.1:${state.doorPort}/v1`}
                label="OpenAI Base URL"
                onCopied={onAnnounce}
              />
            </div>
            <div className="space-y-1">
              <span className="text-[12px] font-medium block">Claude Code URL</span>
              <CopySnippet
                value={`http://127.0.0.1:${state.doorPort}`}
                label="Claude Code URL"
                onCopied={onAnnounce}
              />
            </div>
          </div>

          <div className="flex flex-wrap items-center justify-between gap-2 pt-1">
            <div className="flex items-center gap-2 text-[12.5px]">
              {state.door.state === "open" ? (
                <StatusPill tone="green">Open on 127.0.0.1:{state.door.port}</StatusPill>
              ) : state.door.state === "closed" ? (
                <StatusPill tone="neutral">Closed</StatusPill>
              ) : (
                <StatusPill tone="red" icon={<AlertTriangle aria-hidden="true" className="h-3 w-3" />}>
                  Can't open
                </StatusPill>
              )}
              {doorCheck && (
                <span className="tabular-nums text-[12px]" style={{ color: "var(--text-secondary)" }}>
                  {doorCheck.summary}
                </span>
              )}
            </div>
            <button
              type="button"
              disabled={checkingDoor}
              onClick={() => void runGatewayCheck()}
              className="cloak-btn-secondary inline-flex items-center gap-1.5"
            >
              <RefreshCw
                aria-hidden="true"
                className={`h-3.5 w-3.5 ${checkingDoor ? "animate-spin" : ""}`}
              />
              {checkingDoor ? "Testing…" : "Test Connection"}
            </button>
          </div>

          <div className="space-y-1">
            <span className="text-[12px] font-medium block">
              MCP Privacy Firewall
            </span>
            <CopySnippet
              value={mcpSnippet}
              label="MCP Privacy Firewall command"
              onCopied={onAnnounce}
            />
          </div>

          <div className="space-y-1">
            <span className="text-[12px] font-medium block">Git Pre-Commit Check</span>
            <CopySnippet
              value="cloak scrub --install-hook"
              label="Git Pre-Commit Check command"
              onCopied={onAnnounce}
            />
          </div>
        </div>
      </Disclosure>
        </>
      )}

      <Modal
        open={confirmingLedgerReset}
        title="Reset Ledger"
        onClose={closeLedgerReset}
        maxWidth="max-w-sm"
      >
        <p className="text-[13px]" style={{ color: "var(--text-secondary)" }}>
          Receipts and spending totals start again from $0.00, and paid cloud requests resume.
          {state.spendSnapshot.quarantinedFile &&
            ` The unreadable file stays on this PC as ${state.spendSnapshot.quarantinedFile}.`}
        </p>
        <div className="mt-4 flex justify-end gap-2">
          <button type="button" className="cloak-btn-secondary" onClick={closeLedgerReset}>
            Cancel
          </button>
          <button type="button" className="cloak-btn-primary" onClick={() => void resetLedger()}>
            Reset &amp; Resume
          </button>
        </div>
      </Modal>

      {connecting && (
        <ConnectAppDialog
          port={state.doorPort}
          onCreated={async (name) => {
            await onRefreshAll();
            onAnnounce(`Created a key for ${name}`);
          }}
          onAnnounce={onAnnounce}
          onClose={() => setConnecting(false)}
        />
      )}

      {rulesApp && (
        <AppRulesDialog
          key={rulesApp.id}
          app={rulesApp}
          state={state}
          onClose={closeRules}
          onSaved={async () => {
            await onRefreshAll();
            onAnnounce(`Saved rules for ${rulesApp.name}`);
          }}
        />
      )}

      {/* What Cloak Sent — Redacted Receipt Inspector Modal */}
      <Modal
        open={Boolean(inspectingEntry)}
        title="What Cloak sent"
        subtitle="Kept in memory only. Secrets are never included."
        onClose={() => setInspectingEntry(null)}
      >
        {inspectingEntry && (
          <div className="space-y-3.5 text-[13px]">
            <dl className="grid grid-cols-2 gap-2.5 text-[12.5px]">
              <ReceiptMeta label="Source app" value={inspectingEntry.appName} />
              <ReceiptMeta
                label="Route & model"
                value={`${DOOR_ROUTE_META[inspectingEntry.route].label} · ${inspectingEntry.model}`}
              />
              <ReceiptMeta label="Destination" value={inspectingEntry.destinationHost} />
              <ReceiptMeta label="Cost" value={formatMicroUsd(inspectingEntry.costMicroUsd)} />
              <ReceiptMeta label="Privacy" value={inspectingEntry.privacyMode} />
              <ReceiptMeta
                label="Signature"
                value={inspectingEntry.signatureStatus ?? "Not applicable"}
              />
            </dl>

            {inspectingEntry.secretKinds.length > 0 && (
              <div className="space-y-1">
                <span className="text-[12px] font-semibold">Secrets found</span>
                <div className="flex flex-wrap gap-1.5">
                  {inspectingEntry.secretKinds.map((kind) => (
                    <StatusPill key={kind} tone="red">
                      {kind}
                    </StatusPill>
                  ))}
                </div>
              </div>
            )}

            <div className="space-y-1">
              <span className="text-[12px] font-semibold">Redacted preview</span>
              <pre
                className="font-mono-cloak whitespace-pre-wrap rounded-[8px] p-3 text-[12px]"
                style={{
                  background: "var(--bg-input)",
                  border: "1px solid var(--border-hairline)",
                }}
              >
                {inspectingEntry.redactedWirePreview}
              </pre>
            </div>

            <div className="flex justify-end">
              <button
                type="button"
                onClick={() => setInspectingEntry(null)}
                className="cloak-btn-primary"
              >
                Close
              </button>
            </div>
          </div>
        )}
      </Modal>
    </div>
  );
}

/** The Mac's setups (`ClientPreset`, AgentsView.swift:2059). */
type Setup = "claudeCode" | "openCode" | "goose" | "openAI";

const SETUPS: Array<SegmentedOption<Setup>> = [
  { value: "claudeCode", label: "Claude Code" },
  { value: "openCode", label: "OpenCode" },
  { value: "goose", label: "Goose" },
  { value: "openAI", label: "OpenAI / Other" },
];

/** Names that fill the name field (`AddApp.quickNames`, AgentsView.swift:2133). */
const QUICK_NAMES = ["Claude Code", "Codex", "Grok Build", "OpenCode", "Goose"];

/** The setup an app's name points to (`ClientPreset.inferred`). */
function setupFor(name: string): Setup {
  const lower = name.toLowerCase();
  if (lower.includes("opencode") || lower.includes("open code")) return "openCode";
  if (lower.includes("goose")) return "goose";
  if (lower.includes("claude")) return "claudeCode";
  return "openAI";
}

/**
 * One setup's guide (`ClientPreset.snippet`), for Windows: PowerShell where the
 * Mac gives a shell line, and OpenCode's settings file where Windows keeps it.
 */
function setupGuide(setup: Setup, baseUrl: string, key: string): { title: string; text: string; note: string } {
  switch (setup) {
    case "claudeCode":
      return {
        title: "PowerShell",
        text: [
          `$env:ANTHROPIC_BASE_URL = "${baseUrl}"`,
          `$env:ANTHROPIC_API_KEY = "${key}"`,
          `$env:CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC = "1"`,
          "claude",
        ].join("\n"),
        note: "Starts Claude Code through Cloak, with its usage reports turned off.",
      };
    case "openCode":
      return {
        title: "opencode.json",
        text: JSON.stringify(
          {
            provider: {
              cloak: {
                npm: "@ai-sdk/openai-compatible",
                name: "Cloak",
                options: { baseURL: `${baseUrl}/v1`, apiKey: key },
              },
            },
          },
          null,
          2,
        ),
        note: "Add to opencode.json, or to %USERPROFILE%\\.config\\opencode\\opencode.json, then pick the Cloak provider in OpenCode.",
      };
    case "goose":
      return {
        title: "PowerShell",
        text: [
          `$env:GOOSE_PROVIDER = "openai"`,
          `$env:OPENAI_HOST = "${baseUrl}"`,
          `$env:OPENAI_BASE_PATH = "v1/chat/completions"`,
          `$env:OPENAI_API_KEY = "${key}"`,
          "goose session",
        ].join("\n"),
        note: "Starts Goose through Cloak. You can also enter these values in goose configure.",
      };
    case "openAI":
      return {
        title: "PowerShell",
        text: [`$env:OPENAI_BASE_URL = "${baseUrl}/v1"`, `$env:OPENAI_API_KEY = "${key}"`].join("\n"),
        note: "Start the app from this window, or enter the same values in its settings. Works with Grok Build, Codex, Hermes, Cline, Continue, Aider, Zed agents and OpenAI's libraries.",
      };
  }
}

/**
 * Connect an app (`AddApp`, AgentsView.swift:2119): a name, with quick names;
 * then, once, the app's API key and the base URL to copy, and a guide for the
 * setup its name points to. Every guide sits in the same space, so changing
 * the setup never changes the dialog's height. A key made after the dialog
 * closed is not shown.
 */
function ConnectAppDialog({
  port,
  onCreated,
  onAnnounce,
  onClose,
}: {
  port: number;
  onCreated: (name: string) => Promise<void>;
  onAnnounce: (msg: string) => void;
  onClose: () => void;
}) {
  const [name, setName] = useState("");
  const [creating, setCreating] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  const [created, setCreated] = useState<CreatedAppResponse | null>(null);
  const [setup, setSetup] = useState<Setup>("claudeCode");
  const nameRef = useRef<HTMLInputElement | null>(null);
  const baseUrl = `http://127.0.0.1:${port}`;
  const trimmed = name.trim();

  const create = async (e: React.FormEvent) => {
    e.preventDefault();
    setSetup(setupFor(trimmed));
    setProblem(null);
    setCreating(true);
    try {
      const res = await cloakIpc.createConnectedApp(trimmed);
      setCreated(res);
      await onCreated(res.app.name);
    } catch (err) {
      setProblem(String(err));
      nameRef.current?.focus();
    } finally {
      setCreating(false);
    }
  };

  return (
    <Modal open title={created ? created.app.name : "Connect app"} onClose={onClose} maxWidth="max-w-2xl">
      {created ? (
        <div className="space-y-4">
          <div className="space-y-1">
            <span className="text-[12px] font-medium block">API Key</span>
            <CopySnippet value={created.oneTimeApiKey} label="API key" onCopied={onAnnounce} autoFocus />
          </div>
          <div className="space-y-1">
            <span className="text-[12px] font-medium block">OpenAI Base URL</span>
            <CopySnippet value={`${baseUrl}/v1`} label="OpenAI Base URL" onCopied={onAnnounce} />
          </div>
          <div className="space-y-2.5">
            <SegmentedControl ariaLabel="Setup" options={SETUPS} value={setup} onChange={setSetup} />
            <div className="grid">
              {SETUPS.map((option) => {
                const guide = setupGuide(option.value, baseUrl, created.oneTimeApiKey);
                return (
                  <div
                    key={option.value}
                    className={`space-y-1.5 [grid-area:1/1] ${option.value === setup ? "" : "invisible"}`}
                  >
                    <span className="text-[12px] font-semibold block">{guide.title}</span>
                    <CopySnippet
                      value={guide.text}
                      label={`${option.label} setup`}
                      onCopied={onAnnounce}
                      multiline
                    />
                    <p className="text-[11.5px]" style={{ color: "var(--text-secondary)" }}>
                      {guide.note}
                    </p>
                  </div>
                );
              })}
            </div>
          </div>
          <p className="text-[11.5px]" style={{ color: "var(--text-secondary)" }}>
            Copy the API key now: Cloak shows it only once. Later, press Rules… next to {created.app.name} to
            change where it runs or its spending limit.
          </p>
          <div className="flex justify-end">
            <button type="button" onClick={onClose} className="cloak-btn-primary">
              Done
            </button>
          </div>
        </div>
      ) : (
        <form onSubmit={(e) => void create(e)} className="space-y-4">
          <div className="space-y-2">
            <label htmlFor="connect-app-name" className="text-[13px] font-medium block">
              Name
            </label>
            <input
              id="connect-app-name"
              ref={nameRef}
              type="text"
              data-autofocus
              value={name}
              readOnly={creating}
              onChange={(e) => setName(e.target.value)}
              aria-invalid={problem !== null}
              aria-describedby={problem !== null ? "connect-app-problem" : undefined}
              className="cloak-input w-full"
            />
            <div role="group" aria-label="Quick names" className="flex flex-wrap gap-1.5">
              {QUICK_NAMES.map((label) => (
                <button
                  key={label}
                  type="button"
                  disabled={creating}
                  onClick={() => setName(label)}
                  className="rounded-[6px] border border-[var(--border-hairline)] bg-[var(--bg-hover)] px-2.5 py-1 text-[11.5px] font-medium cursor-pointer transition-colors duration-150 hover:bg-[var(--bg-active)] disabled:opacity-45 disabled:cursor-not-allowed"
                >
                  {label}
                </button>
              ))}
            </div>
            {problem !== null && (
              <p
                id="connect-app-problem"
                role="alert"
                className="text-[12px]"
                style={{ color: "var(--status-red)" }}
              >
                {problem}
              </p>
            )}
          </div>
          <div className="flex justify-end gap-2">
            <button type="button" onClick={onClose} className="cloak-btn-secondary">
              Cancel
            </button>
            <button type="submit" disabled={trimmed === "" || creating} className="cloak-btn-primary">
              {creating ? "Creating…" : "Create Key"}
            </button>
          </div>
        </form>
      )}
    </Modal>
  );
}

function RuleToggleRow({
  title,
  description,
  checked,
  disabled = false,
  onChange,
  extraAction,
}: {
  title: string;
  description: string;
  checked: boolean;
  disabled?: boolean;
  onChange: (next: boolean) => void;
  extraAction?: React.ReactNode;
}) {
  return (
    <div
      className="flex flex-wrap items-center justify-between gap-3 py-3 first:pt-1"
      style={{ borderColor: "var(--border-hairline)" }}
    >
      <div className="min-w-0 flex-1">
        <p className="text-[13px] font-medium">{title}</p>
        <p className="mt-0.5 text-[12px]" style={{ color: "var(--text-secondary)" }}>
          {description}
        </p>
      </div>
      <div className="flex shrink-0 items-center gap-2">
        {extraAction}
        <Switch label={title} checked={checked} disabled={disabled} onChange={onChange} />
      </div>
    </div>
  );
}

function ReceiptMeta({ label, value }: { label: string; value: string }) {
  return (
    <div
      className="rounded-[6px] p-2.5"
      style={{
        background: "var(--bg-card-subtle)",
        border: "1px solid var(--border-hairline)",
      }}
    >
      <dt className="text-[11px] font-medium" style={{ color: "var(--text-muted)" }}>
        {label}
      </dt>
      <dd className="mt-0.5 font-medium break-words">{value}</dd>
    </div>
  );
}

/** Blank follows the global limit; anything else must be a dollar amount. */
function limitValid(raw: string): boolean {
  return raw.trim() === "" || parseUsdToMicro(raw) !== null;
}

function limitMicroUsd(raw: string): number | null {
  return raw.trim() === "" ? null : parseUsdToMicro(raw);
}

function LimitField({
  label,
  value,
  onChange,
}: {
  label: string;
  value: string;
  onChange: (next: string) => void;
}) {
  const id = useId();
  return (
    <div className="flex items-center justify-between gap-3">
      <label htmlFor={id} className="text-[12.5px] font-medium">
        {label}
      </label>
      <div className="flex items-center gap-1.5">
        <span style={{ color: "var(--text-secondary)" }}>$</span>
        <input
          id={id}
          type="text"
          inputMode="decimal"
          value={value}
          onChange={(e) => onChange(e.target.value)}
          placeholder="Inherit global"
          aria-invalid={!limitValid(value)}
          className="cloak-input font-mono-cloak tabular-nums w-[156px]"
          style={limitValid(value) ? undefined : { borderColor: "var(--status-red)" }}
        />
      </div>
    </div>
  );
}

/** One app's rules (`AppPolicySheet` in AgentsView.swift on the Mac). */
function AppRulesDialog({
  app,
  state,
  onClose,
  onSaved,
}: {
  app: ConnectedAppDto;
  state: AppStateSnapshot;
  onClose: () => void;
  onSaved: () => Promise<void>;
}) {
  const ids = useId();
  const [localOnlyEdit, setLocalOnlyEdit] = useState<boolean | null>(null);
  const [route, setRoute] = useState<DoorRoute | null>(app.route);
  const [modelOverride, setModelOverride] = useState(app.modelOverride ?? "");
  const [alternatives, setAlternatives] = useState(() => new Set(app.allowedAlternatives));
  const [daily, setDaily] = useState(
    app.dailyLimitMicroUsd !== null ? formatMicroUsdInput(app.dailyLimitMicroUsd) : ""
  );
  const [monthly, setMonthly] = useState(
    app.monthlyLimitMicroUsd !== null ? formatMicroUsdInput(app.monthlyLimitMicroUsd) : ""
  );
  const [perRequest, setPerRequest] = useState(
    app.perRequestLimitMicroUsd !== null ? formatMicroUsdInput(app.perRequestLimitMicroUsd) : ""
  );
  const [projectId, setProjectId] = useState<string | null>(app.projectId ?? null);
  const [paused, setPaused] = useState(app.paused);
  const [error, setError] = useState<string | null>(null);

  const allowedRoutes = ALL_ROUTES.filter((r) => routeAllowedInProfile(r, state.securityProfile));
  const primary = route ?? state.defaultRoute;
  const candidateAlternatives = allowedRoutes.filter((r) => r !== primary);
  const limitsOk = limitValid(daily) && limitValid(monthly) && limitValid(perRequest);

  const toggleAlternative = (alt: DoorRoute) =>
    setAlternatives((prev) => {
      const next = new Set(prev);
      if (next.has(alt)) next.delete(alt);
      else next.add(alt);
      return next;
    });

  const save = async () => {
    const rules: AppRulesDto = {
      localOnly: localOnlyEdit,
      route,
      modelOverride: modelOverride.trim(),
      allowedAlternatives: ALL_ROUTES.filter((r) => alternatives.has(r) && r !== primary),
      dailyLimitMicroUsd: limitMicroUsd(daily),
      monthlyLimitMicroUsd: limitMicroUsd(monthly),
      perRequestLimitMicroUsd: limitMicroUsd(perRequest),
      projectId,
      paused,
    };
    setError(null);
    try {
      await cloakIpc.setAppRules(app.id, rules);
    } catch (err) {
      setError(String(err));
      return;
    }
    onClose();
    await onSaved();
  };

  return (
    <Modal
      open
      title={app.name}
      subtitle="Rules for requests this app sends through Cloak."
      onClose={onClose}
      maxWidth="max-w-xl"
    >
      <form
        className="space-y-4 pt-4"
        onSubmit={(e) => {
          e.preventDefault();
          if (limitsOk) void save();
        }}
      >
        <section aria-labelledby={`${ids}-destination`} className="space-y-3">
          <h3 id={`${ids}-destination`} className="text-[13px] font-semibold">
            Destination
          </h3>
          <div className="flex items-center justify-between gap-3">
            <label htmlFor={`${ids}-local`} className="text-[12.5px] font-medium">
              Use only the local model
            </label>
            <Switch
              id={`${ids}-local`}
              label="Use only the local model"
              checked={localOnlyEdit ?? app.localOnly}
              onChange={setLocalOnlyEdit}
            />
          </div>
          <div className="flex flex-wrap items-center justify-between gap-3">
            <label htmlFor={`${ids}-route`} className="text-[12.5px] font-medium">
              Run with
            </label>
            <select
              id={`${ids}-route`}
              value={route ?? ""}
              onChange={(e) => setRoute(e.target.value === "" ? null : (e.target.value as DoorRoute))}
              className="cloak-input w-full sm:w-[260px]"
            >
              <option value="">
                Default for all apps ({DOOR_ROUTE_META[state.defaultRoute].shortLabel})
              </option>
              {route !== null && !allowedRoutes.includes(route) && (
                <option value={route}>
                  {DOOR_ROUTE_META[route].label} (blocked by Security Profile)
                </option>
              )}
              {allowedRoutes.map((r) => (
                <option key={r} value={r}>
                  {DOOR_ROUTE_META[r].label}
                </option>
              ))}
            </select>
          </div>
          <div className="flex flex-wrap items-center justify-between gap-3">
            <label htmlFor={`${ids}-model`} className="text-[12.5px] font-medium">
              Model override
            </label>
            <input
              id={`${ids}-model`}
              type="text"
              value={modelOverride}
              onChange={(e) => setModelOverride(e.target.value)}
              placeholder="Auto (app’s choice or default)"
              spellCheck={false}
              autoComplete="off"
              className="cloak-input font-mono-cloak w-full sm:w-[260px]"
            />
          </div>
          {state.projectProfiles.length > 0 && (
            <div className="flex flex-wrap items-center justify-between gap-3">
              <label htmlFor={`${ids}-project`} className="text-[12.5px] font-medium">
                Project profile
              </label>
              <select
                id={`${ids}-project`}
                value={projectId ?? ""}
                onChange={(e) => setProjectId(e.target.value === "" ? null : e.target.value)}
                className="cloak-input w-full sm:w-[260px]"
              >
                <option value="">Follow active project</option>
                {state.projectProfiles.map((p) => (
                  <option key={p.id} value={p.id}>
                    {p.name}
                  </option>
                ))}
              </select>
            </div>
          )}
          {candidateAlternatives.length > 0 && (
            <div role="group" aria-labelledby={`${ids}-alternatives`} className="space-y-1.5">
              <p id={`${ids}-alternatives`} className="text-[12.5px] font-medium">
                Allowed alternatives (optional)
              </p>
              <p className="text-[11.5px]" style={{ color: "var(--text-secondary)" }}>
                Used only when the main choice can’t take a request before it is sent. Secret
                blocks and spending limits still apply.
              </p>
              <div className="flex flex-wrap gap-1.5">
                {candidateAlternatives.map((alt) => {
                  const on = alternatives.has(alt);
                  return (
                    <button
                      key={alt}
                      type="button"
                      aria-pressed={on}
                      onClick={() => toggleAlternative(alt)}
                      className="rounded-full px-3 py-1 text-[12px] font-medium cursor-pointer transition-colors duration-150"
                      style={
                        on
                          ? { background: "var(--cta-bg)", color: "var(--cta-text)" }
                          : {
                              background: "var(--bg-card)",
                              border: "1px solid var(--border-strong)",
                              color: "var(--text-secondary)",
                            }
                      }
                    >
                      {DOOR_ROUTE_META[alt].shortLabel}
                    </button>
                  );
                })}
              </div>
            </div>
          )}
        </section>

        <section
          aria-labelledby={`${ids}-limits`}
          className="space-y-3 pt-4"
          style={{ borderTop: "1px solid var(--border-hairline)" }}
        >
          <h3 id={`${ids}-limits`} className="text-[13px] font-semibold">
            Spending Limits
          </h3>
          <div className="space-y-0.5 tabular-nums text-[12.5px]" style={{ color: "var(--text-secondary)" }}>
            <p>
              {spendLine(
                "Today",
                app.spentTodayMicroUsd,
                limitMicroUsd(daily),
                app.reservedTodayMicroUsd
              )}
            </p>
            <p>
              {spendLine(
                "This month",
                app.spentThisMonthMicroUsd,
                limitMicroUsd(monthly),
                app.reservedThisMonthMicroUsd
              )}
            </p>
          </div>
          <LimitField label="Daily limit (USD)" value={daily} onChange={setDaily} />
          <LimitField label="Monthly limit (USD)" value={monthly} onChange={setMonthly} />
          <LimitField label="Per-request limit (USD)" value={perRequest} onChange={setPerRequest} />
          <p className="text-[11.5px]" style={{ color: "var(--text-secondary)" }}>
            Applies to Venice, Boundless and zkAPI, which bill your wallet. Local runs are free;
            NEAR bills your NEAR API key.
          </p>
        </section>

        <section
          aria-labelledby={`${ids}-pause`}
          className="space-y-3 pt-4"
          style={{ borderTop: "1px solid var(--border-hairline)" }}
        >
          <h3 id={`${ids}-pause`} className="text-[13px] font-semibold">
            Pause
          </h3>
          <div className="flex items-center justify-between gap-3">
            <div>
              <label htmlFor={`${ids}-paused`} className="text-[12.5px] font-medium block">
                Pause this app
              </label>
              <p className="text-[11.5px]" style={{ color: "var(--text-secondary)" }}>
                Blocks new and queued requests from {app.name} without pausing other apps or Local
                Chat.
              </p>
            </div>
            <Switch
              id={`${ids}-paused`}
              label="Pause this app"
              checked={paused}
              onChange={setPaused}
            />
          </div>
        </section>

        {error && (
          <p role="alert" className="text-[12px]" style={{ color: "var(--status-red)" }}>
            {error}
          </p>
        )}

        <div
          className="flex justify-end gap-2 pt-4"
          style={{ borderTop: "1px solid var(--border-hairline)" }}
        >
          <button type="button" onClick={onClose} className="cloak-btn-secondary">
            Cancel
          </button>
          <button type="submit" disabled={!limitsOk} className="cloak-btn-primary">
            Save Rules
          </button>
        </div>
      </form>
    </Modal>
  );
}
