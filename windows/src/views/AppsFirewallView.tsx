import { useEffect, useMemo, useState } from "react";
import {
  Activity,
  AlertTriangle,
  CheckCircle2,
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
  formatMicroUsd,
  formatMicroUsdInput,
  formatRelativeTime,
  parseUsdToMicro,
  routeAllowedInProfile,
  type ActivityEntryDto,
  type AppStateSnapshot,
  type ConnectedAppDto,
  type CreatedAppResponse,
  type DetectedCodingTool,
  type DoorConnectionCheck,
  type DoorRoute,
  type FirewallPreset,
  type FirewallRewriteMode,
  type FirewallRulePatch,
  type SpendPolicyPatch,
  type WireOutcome,
} from "../types/cloak";
import { cloakIpc } from "../lib/ipc";
import {
  CopySnippet,
  Disclosure,
  Modal,
  SegmentedControl,
  StatusPill,
  Switch,
} from "../components/Controls";

interface AppsFirewallViewProps {
  state: AppStateSnapshot;
  tools: DetectedCodingTool[];
  apps: ConnectedAppDto[];
  activity: ActivityEntryDto[];
  onRefreshAll: () => Promise<void>;
  onApplyPreset: (preset: FirewallPreset) => Promise<void>;
  onUpdateRule: (patch: FirewallRulePatch) => Promise<void>;
  onUpdateSpend: (patch: SpendPolicyPatch) => Promise<void>;
  onSetPaused: (paused: boolean) => Promise<void>;
  onSetDefaultRoute: (
    route: DoorRoute,
    model?: string,
    smartAutoFailover?: boolean
  ) => Promise<void>;
  onPreviewTripwire: () => Promise<void>;
  onAnnounce: (msg: string) => void;
}

const ALL_PAYMENT_NETWORKS: Array<{ id: string; label: string; chain: string }> = [
  { id: "ethereum", label: "Ethereum", chain: "Chain 1 · zkAPI" },
  { id: "base", label: "Base", chain: "Chain 8453 · Venice USDC" },
  { id: "tempo", label: "Tempo", chain: "Chain 4217 · Boundless USDC.e" },
  { id: "arc", label: "Arc", chain: "Chain 5042 · Public USDC bridge" },
];

const MODEL_OPTIONS = [
  "Inkling 2 Mini (2.6 bpw GGUF)",
  "Qwen 3.5 4B (Fast + Vision GGUF)",
  "Qwen 3.8 27B (Coding + Vision GGUF)",
  "Inkling 2 Mini Cyber (Security + Vision · IQ4_NL)",
  "Qwen/Qwen3.8-27B (NEAR TEE)",
  "qwen3-235b-a22b (Venice)",
];

export function AppsFirewallView({
  state,
  tools,
  apps,
  activity,
  onRefreshAll,
  onApplyPreset,
  onUpdateRule,
  onUpdateSpend,
  onSetPaused,
  onSetDefaultRoute,
  onPreviewTripwire,
  onAnnounce,
}: AppsFirewallViewProps) {
  const [toolFilter, setToolFilter] = useState<"all" | "wired" | "wsl">("all");
  const [busyToolId, setBusyToolId] = useState<string | null>(null);
  const [testingToolId, setTestingToolId] = useState<string | null>(null);
  const [toolTestMap, setToolTestMap] = useState<Record<string, DoorConnectionCheck>>({});
  const [lastWire, setLastWire] = useState<WireOutcome | null>(null);
  const [wireError, setWireError] = useState<string | null>(null);

  // Connected App modal state
  const [showAddModal, setShowAddModal] = useState(false);
  const [newAppName, setNewAppName] = useState("");
  const [addError, setAddError] = useState<string | null>(null);
  const [createdApp, setCreatedApp] = useState<CreatedAppResponse | null>(null);

  // Receipt inspector modal
  const [inspectingEntry, setInspectingEntry] = useState<ActivityEntryDto | null>(null);

  // Disclosures (matching Cloak v0.6.3 progressive disclosure)
  const [showRouteOptions, setShowRouteOptions] = useState(false);
  const [showMoreSpend, setShowMoreSpend] = useState(false);
  const [showCustomizeRules, setShowCustomizeRules] = useState(false);
  const [showAdvanced, setShowAdvanced] = useState(false);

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

  useEffect(() => {
    setPrivateWordsDraft(state.privateWords);
  }, [state.privateWords]);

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
      onAnnounce(`Disconnected ${tool.name} and restored backup config`);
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
    } finally {
      setTestingToolId(null);
    }
  };

  const handleCreateApp = async (e: React.FormEvent) => {
    e.preventDefault();
    setAddError(null);
    const trimmed = newAppName.trim();
    if (!trimmed) {
      setAddError("Enter a name for this app or script.");
      return;
    }
    try {
      const res = await cloakIpc.createConnectedApp(trimmed);
      setCreatedApp(res);
      setNewAppName("");
      await onRefreshAll();
      onAnnounce(`Issued scoped Cloak key for ${res.app.name}`);
    } catch (err) {
      setAddError(String(err));
    }
  };

  const handleRemoveApp = async (app: ConnectedAppDto) => {
    await cloakIpc.removeConnectedApp(app.id);
    await onRefreshAll();
    onAnnounce(`Revoked key for ${app.name}`);
  };

  const handleTogglePin = async (app: ConnectedAppDto) => {
    await cloakIpc.setAppPinned(app.id, !app.pinned);
    await onRefreshAll();
    onAnnounce(app.pinned ? `Unpinned ${app.name}` : `Pinned ${app.name}`);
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
    await onUpdateSpend({ dailyLimitMicroUsd: parsed });
    onAnnounce(`Daily spend cap set to ${formatMicroUsd(parsed)} / day`);
  };

  const commitMonthlyCap = async () => {
    const trimmed = monthlyDraft.trim();
    if (!trimmed) {
      setSpendInputError(null);
      await onUpdateSpend({ clearMonthlyLimit: true });
      onAnnounce("Cleared monthly spend cap");
      return;
    }
    const parsed = parseUsdToMicro(trimmed);
    if (parsed === null) {
      setSpendInputError("Enter a valid monthly USD cap such as 50.00, or leave blank");
      return;
    }
    setSpendInputError(null);
    await onUpdateSpend({ monthlyLimitMicroUsd: parsed });
    onAnnounce(`Monthly spend cap set to ${formatMicroUsd(parsed)}`);
  };

  const commitPerCallCap = async () => {
    const parsed = parseUsdToMicro(perCallDraft);
    if (parsed === null) {
      setSpendInputError("Enter a valid per-request USD cap such as 0.50");
      return;
    }
    setSpendInputError(null);
    await onUpdateSpend({ perCallLimitMicroUsd: parsed });
    onAnnounce(`Per-request cap set to ${formatMicroUsd(parsed)}`);
  };

  const toggleNetwork = async (netId: string) => {
    const current = new Set(state.spendPolicy.allowedNetworks);
    if (current.has(netId)) current.delete(netId);
    else current.add(netId);
    await onUpdateSpend({ allowedNetworks: Array.from(current) });
  };

  const runGatewayCheck = async () => {
    setCheckingDoor(true);
    try {
      const check = await cloakIpc.testDoorConnection();
      setDoorCheck(check);
      onAnnounce(check.summary);
    } finally {
      setCheckingDoor(false);
    }
  };

  return (
    <div className="mx-auto max-w-[860px] space-y-5 pb-8">
      <header className="space-y-1">
        <h1 className="text-[22px] font-semibold tracking-tight">Apps &amp; Firewall</h1>
        <p className="text-[13px]" style={{ color: "var(--text-secondary)" }}>
          Connect local coding agents to <code className="font-mono-cloak">127.0.0.1:{state.doorPort}</code>, tune Cloak Firewall, and inspect redacted receipts.
        </p>
      </header>

      {/* ================================================================
          CARD 1 — Apps on this PC
         ================================================================ */}
      <section aria-labelledby="card-apps-heading" className="cloak-card p-5 space-y-4">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div>
            <p
              className="text-[11px] font-semibold uppercase tracking-[0.06em]"
              style={{ color: "var(--text-muted)" }}
            >
              Card 1 · Localhost AI Gateway
            </p>
            <h2 id="card-apps-heading" className="mt-0.5 text-[15px] font-semibold tracking-tight">
              Apps on this PC
            </h2>
          </div>
          <button
            type="button"
            onClick={() => {
              setCreatedApp(null);
              setAddError(null);
              setShowAddModal(true);
            }}
            className="cloak-btn-secondary inline-flex items-center gap-1.5"
          >
            <Plus aria-hidden="true" className="h-3.5 w-3.5" />
            Connect an app…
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
            ) : (
              <CheckCircle2
                aria-hidden="true"
                className="mt-0.5 h-5 w-5 shrink-0"
                style={{ color: "var(--status-green)" }}
              />
            )}
            <div className="min-w-0">
              <div className="flex flex-wrap items-center gap-2">
                <span className="text-[13.5px] font-semibold">
                  {state.doorPaused ? "Connected apps paused" : "Connected apps ready"}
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
                  : `Listening strictly on 127.0.0.1:${state.doorPort} with fail-closed Privacy Shield and Origin checks.`}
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

        {/* Detected Coding Agents (12 tools w/ WSL2 badge) */}
        <div className="space-y-2.5">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <h3 className="text-[13px] font-semibold">
              Detected coding agents ({tools.length})
            </h3>
            <div className="inline-flex items-center gap-1" role="group" aria-label="Filter coding agents">
              {(
                [
                  ["all", `All (${tools.length})`],
                  ["wired", `Wired (${wiredCount})`],
                  ["wsl", `WSL2 (${wslCount})`],
                ] as const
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
                  ? "No supported coding agent CLIs detected on this PC yet. Install Claude Code, Codex, OpenCode, Goose, Aider, Cline, Continue, or Zed — or issue a custom app key below."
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
                    Config: {lastWire.configPath}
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
            Scoped app keys ({apps.length})
          </h3>
          {apps.length === 0 ? (
            <p className="text-[12.5px]" style={{ color: "var(--text-secondary)" }}>
              No custom apps connected yet. Use Connect 1-Click above or issue a scoped API key for any OpenAI/Anthropic script.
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
                      <StatusPill tone={app.effectiveRoute === "local" ? "green" : "neutral"}>
                        {DOOR_ROUTE_META[app.effectiveRoute].shortLabel}
                      </StatusPill>
                    </div>
                    <p
                      className="tabular-nums text-[11.5px]"
                      style={{ color: "var(--text-secondary)" }}
                    >
                      Today: {formatMicroUsd(app.spentTodayMicroUsd)}
                      {app.dailyLimitMicroUsd !== null
                        ? ` / ${formatMicroUsd(app.dailyLimitMicroUsd)} cap`
                        : ""}
                    </p>
                  </div>
                  <div className="flex items-center gap-2">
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

        {/* Compact Default Route + Collapsible Default Model & Smart Failover */}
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
                Gated fail-closed by Where AI can run ({state.securityProfile === "localOnly" ? "Local PC only" : state.securityProfile === "anonCloud" ? "zkAPI only" : "Cloud allowed"}).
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
              {(["local", "near", "venice", "tempo", "zkapi"] as DoorRoute[]).map(
                (route) => {
                  const allowed = routeAllowedInProfile(route, state.securityProfile);
                  return (
                    <option key={route} value={route} disabled={!allowed}>
                      {DOOR_ROUTE_META[route].label}
                      {!allowed ? " (blocked by profile)" : ""}
                    </option>
                  );
                }
              )}
            </select>
          </div>

          <Disclosure
            title="Default model & Smart failover"
            subtitle={state.defaultModel}
            open={showRouteOptions}
            onToggle={() => setShowRouteOptions((v) => !v)}
          >
            <div className="flex flex-wrap items-center justify-between gap-3">
              <label htmlFor="default-model-select" className="text-[12.5px] font-medium">
                Default model
              </label>
              <select
                id="default-model-select"
                value={state.defaultModel}
                onChange={(e) =>
                  void onSetDefaultRoute(state.defaultRoute, e.target.value)
                }
                className="cloak-input min-w-[260px]"
              >
                {MODEL_OPTIONS.map((m) => (
                  <option key={m} value={m}>
                    {m}
                  </option>
                ))}
              </select>
            </div>
            <div className="flex items-center justify-between gap-3">
              <div>
                <label htmlFor="smart-failover-switch" className="text-[12.5px] font-medium block">
                  Smart Private Cloud failover
                </label>
                <p className="text-[11.5px]" style={{ color: "var(--text-secondary)" }}>
                  Fails over on 429/5xx cooldowns only across routes permitted by your Security Profile. Never widens Local PC only or zkAPI only.
                </p>
              </div>
              <Switch
                id="smart-failover-switch"
                label="Smart Private Cloud failover"
                disabled={state.securityProfile !== "privateCloud"}
                checked={state.smartAutoFailover}
                onChange={(next) =>
                  void onSetDefaultRoute(state.defaultRoute, undefined, next)
                }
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
            <p
              className="text-[11px] font-semibold uppercase tracking-[0.06em]"
              style={{ color: "var(--text-muted)" }}
            >
              Card 2 · Privacy Shield &amp; Spend Cap
            </p>
            <h2 id="card-firewall-heading" className="mt-0.5 text-[15px] font-semibold tracking-tight">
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

        {/* Fail-closed spend ledger quarantine banner */}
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
              Spending Ledger Quarantined (HTTP 503 fail-closed)
            </p>
            <p className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
              {state.spendSnapshot.corruptLedgerReason} Paid cloud traffic stays blocked until explicitly recovered.
            </p>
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
            : "Custom mix of firewall rules — pick a preset above or review individual toggles below."}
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
              Comma-separated names, companies, or private repo slugs replaced with placeholders before cloud sends.
            </p>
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
            <span className="text-[12px] font-medium block">Allowed payment networks</span>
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

          {state.spendSnapshot.recentReceipts.length > 0 && (
            <div className="space-y-1.5 pt-1">
              <p className="text-[12px] font-medium">Recent payment receipts</p>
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
                        {r.network} · {r.asset} · {r.leavesThisPc}
                      </p>
                    </div>
                    <div className="text-right shrink-0 tabular-nums">
                      <p className="font-semibold">
                        {formatMicroUsd(r.actualChargeMicroUsd ?? r.authorizedMaxMicroUsd)}
                      </p>
                      <p className="text-[11px]" style={{ color: "var(--status-green)" }}>
                        {r.status}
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
          subtitle="Granular Privacy Shield, Tor, and rewriting controls"
          open={showCustomizeRules}
          onToggle={() => setShowCustomizeRules((v) => !v)}
        >
          <div className="divide-y" style={{ borderColor: "var(--border-hairline)" }}>
            <RuleToggleRow
              title="Block secrets"
              description="Checks prompts, system instructions, and tool payloads locally before dispatch. Raw secrets are never logged or restored."
              checked={fw.blockSecrets}
              onChange={(v) => void onUpdateRule({ blockSecrets: v })}
            />
            {fw.blockSecrets && (
              <RuleToggleRow
                title="Interactive alert banner (Secret Tripwire)"
                description="Shows a non-activating floating HUD (Block, Scrub & Send, or Reroute Local) when a secret is caught. Fails closed to Block on timeout."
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
              description="Replaces emails, EVM addresses, ENS names, user paths, IPs, and your Private words with in-memory placeholders."
              checked={fw.maskEntities}
              onChange={(v) => void onUpdateRule({ maskEntities: v })}
            />
            <RuleToggleRow
              title="Neural PII fail-closed policy"
              description="Blocks cloud transmission (HTTP 503) if optional on-device Neural PII is unavailable, instead of silently degrading to regex-only."
              checked={fw.neuralPiiFailurePolicyIsBlock}
              onChange={(v) =>
                void onUpdateRule({ neuralPiiFailurePolicyIsBlock: v })
              }
            />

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
                  description="Hides your IP from NEAR and Intel TDX attestation servers."
                  checked={fw.nearTor}
                  onChange={(v) => void onUpdateRule({ nearTor: v })}
                />
                <RuleToggleRow
                  title="Require NEAR response signature"
                  description="Fail closed if NEAR omits an Ed25519 signature (tampered signatures are always rejected)."
                  checked={fw.nearRequireSignature}
                  onChange={(v) => void onUpdateRule({ nearRequireSignature: v })}
                />
                <RuleToggleRow
                  title="Cover traffic"
                  description={
                    state.securityProfile === "anonCloud"
                      ? "Locked ON under zkAPI only. Blurs prompt timing over Tor."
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
                  Restores recognized placeholders in displayed replies. Secret values and tool_calls arguments are never restored.
                </p>
              </div>
              <StatusPill tone={fw.maskEntities ? "green" : "neutral"}>
                {fw.maskEntities ? "Active for replies" : "Off"}
              </StatusPill>
            </div>
          </div>
        </Disclosure>
      </section>

      {/* ================================================================
          CARD 3 — Recent Activity ("What Cloak blocked or sent")
         ================================================================ */}
      <section aria-labelledby="card-activity-heading" className="cloak-card p-5 space-y-3.5">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div>
            <p
              className="text-[11px] font-semibold uppercase tracking-[0.06em]"
              style={{ color: "var(--text-muted)" }}
            >
              Card 3 · What Cloak blocked or sent
            </p>
            <h2 id="card-activity-heading" className="mt-0.5 text-[15px] font-semibold tracking-tight">
              Recent Activity
            </h2>
          </div>
          <p className="tabular-nums text-[12px]" style={{ color: "var(--text-secondary)" }}>
            24h: {activityStats.count} requests · {activityStats.blocked} blocked · {activityStats.masked} masked · {formatMicroUsd(activityStats.spend)}
          </p>
        </div>

        {activity.length === 0 ? (
          <p className="text-[13px]" style={{ color: "var(--text-secondary)" }}>
            Nothing sent yet. Memory-only receipts appear here as apps or Chat send requests.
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
        title="Advanced & Connection Details"
        subtitle={`127.0.0.1:${state.doorPort} · MCP Privacy Firewall · Git Hook`}
        open={showAdvanced}
        onToggle={() => setShowAdvanced((v) => !v)}
      >
        <div className="space-y-3">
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
              <StatusPill tone={state.doorRunning ? "green" : "amber"}>
                {state.doorRunning
                  ? `Open on 127.0.0.1:${state.doorPort}`
                  : "Gateway stopped"}
              </StatusPill>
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
              MCP Privacy Firewall ({state.firewallLevel === "paranoid" ? "Paranoid --read-only default" : "Stdio proxy"})
            </span>
            <CopySnippet
              value={mcpSnippet}
              label="cloak mcp-proxy command"
              onCopied={onAnnounce}
            />
          </div>

          <div className="space-y-1">
            <span className="text-[12px] font-medium block">Git Pre-Commit Secret Check</span>
            <CopySnippet
              value="cloak scrub --install-hook"
              label="cloak scrub --install-hook"
              onCopied={onAnnounce}
            />
          </div>
        </div>
      </Disclosure>

      {/* Connect an App Modal */}
      <Modal
        open={showAddModal}
        title="Connect an app"
        subtitle={`Issues a scoped API key for http://127.0.0.1:${state.doorPort}`}
        onClose={() => setShowAddModal(false)}
      >
        {createdApp ? (
          <div className="space-y-4">
            <div
              className="rounded-[8px] p-3 text-[12.5px]"
              style={{
                background: "var(--status-green-bg)",
                border: "1px solid var(--status-green-border)",
              }}
            >
              Issued scoped key for <strong>{createdApp.app.name}</strong>. Copy it now — Cloak stores only its hash and never displays the full key again.
            </div>
            <div className="space-y-1">
              <span className="text-[12px] font-medium block">One-time Cloak API Key</span>
              <CopySnippet
                value={createdApp.oneTimeApiKey}
                label="Cloak API key"
                onCopied={onAnnounce}
              />
            </div>
            <div className="flex justify-end">
              <button
                type="button"
                onClick={() => setShowAddModal(false)}
                className="cloak-btn-primary"
              >
                Done
              </button>
            </div>
          </div>
        ) : (
          <form onSubmit={(e) => void handleCreateApp(e)} className="space-y-4">
            <div className="space-y-1.5">
              <label htmlFor="connect-app-name" className="text-[13px] font-medium block">
                App or script name
              </label>
              <input
                id="connect-app-name"
                type="text"
                autoFocus
                value={newAppName}
                onChange={(e) => setNewAppName(e.target.value)}
                placeholder="e.g. PowerShell Build Agent"
                aria-invalid={Boolean(addError)}
                aria-describedby={addError ? "connect-app-error" : undefined}
                className="cloak-input w-full"
              />
              {addError && (
                <p
                  id="connect-app-error"
                  role="alert"
                  className="text-[12px]"
                  style={{ color: "var(--status-red)" }}
                >
                  {addError}
                </p>
              )}
            </div>
            <div className="flex justify-end gap-2">
              <button
                type="button"
                onClick={() => setShowAddModal(false)}
                className="cloak-btn-secondary"
              >
                Cancel
              </button>
              <button type="submit" className="cloak-btn-primary">
                Issue Scoped Key
              </button>
            </div>
          </form>
        )}
      </Modal>

      {/* What Cloak Sent — Redacted Receipt Inspector Modal */}
      <Modal
        open={Boolean(inspectingEntry)}
        title="What Cloak sent"
        subtitle="Immutable memory-only redacted receipt — raw secrets are structurally omitted."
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
              <ReceiptMeta label="Privacy posture" value={inspectingEntry.privacyMode} />
              <ReceiptMeta
                label="Signature"
                value={inspectingEntry.signatureStatus ?? "Not applicable"}
              />
            </dl>

            {inspectingEntry.secretKinds.length > 0 && (
              <div className="space-y-1">
                <span className="text-[12px] font-semibold">Detected secret classes</span>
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
              <span className="text-[12px] font-semibold">Redacted wire preview</span>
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
