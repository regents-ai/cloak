import { lazy, Suspense, useCallback, useEffect, useId, useRef, useState } from "react";
import { Activity, AlertTriangle, Cable, CheckCircle2, CircleDashed, PauseCircle, Pin, PlayCircle, Plus, RefreshCw, ShieldAlert, SlidersHorizontal, Terminal, Trash2 } from "lucide-react";
import {
  DOOR_ROUTE_META, FIREWALL_PRESET_META, firstStop, formatMicroUsd, formatMicroUsdInput, formatRelativeTime, parseUsdToMicro, resolveAppRouteStatus, routeAllowedInProfile,
  type ActivityEntryDto, type AppRulesDto, type AppStateSnapshot, type ConnectedAppDto, type ContextMcpWireOutcome, type CreatedAppResponse, type DetectedCodingTool,
  type DoorConnectionCheck, type DoorRefusal, type DoorRoute, type DoorState, type FirewallPreset, type FirewallRewriteMode, type FirewallRulePatch,
  type HermesCloudAuditReportDto, type HermesCloudBundleExportDto, type HermesInstallationStatusDto, type HermesRemoteMcpCreateOutcomeDto, type HermesRemoteMcpStatusDto, type NeuralPiiStatusSnapshot, type PermissionGrant, type Phase3RuntimeStatusDto, type SpendPolicyPatch, type WireOutcome,
} from "../types/cloak";
import { errText, formatInt, humanizeToken, shortMiddle } from "../lib/format";
import { useAsyncAction, useDirtyDrafts, useKeyedAsync } from "../lib/hooks";
import { cloakIpc, plural } from "../lib/ipc";
import { deviceNoun, supportsWsl2 } from "../lib/platform";
import { ConfirmModal, CopySnippet, Disclosure, Modal, SegmentedControl, StatusPill, Switch, type SegmentedOption } from "../components/Controls";
import { AlertBanner, ConfirmActionBar, CopyButton, MetricStrip, PresetChips, SectionCard, SettingRow as CtrlRow, ShowMoreFooter, SubtlePanel, ToggleRow } from "../components/primitives";
import { SecretFirewallDemoCard } from "../components/SecretFirewallDemoCard";

const PermissionsCenterPanel = lazy(() => import("../components/PermissionsCenterPanel").then((m) => ({ default: m.PermissionsCenterPanel })));
const UnifiedActivityPanel = lazy(() => import("../components/UnifiedActivityPanel").then((m) => ({ default: m.UnifiedActivityPanel })));
const AgentHomeView = lazy(() => import("./AgentHomeView").then((m) => ({ default: m.AgentHomeView })));

export type AppsViewTab = "apps" | "agentHome" | "activity" | "permissions";
const doorTitle = (d: DoorState) => (d.state === "open" ? "Connected apps ready" : d.state === "closed" ? "Needs Cloak" : "Can't open");
const doorRefusalWords = (r: DoorRefusal) => (r.kind === "portTaken" ? `Another app is using port ${r.port}. Choose another, or quit that app.` : "The address couldn't be opened.");
const billsWallet = (r: DoorRoute) => r === "venice" || r === "surplus" || r === "tempo" || r === "zkapi";
const spendLine = (period: "Today" | "This month", spent: number, limit: number | null, pending: number) => `${period}: ${formatMicroUsd(spent)}${limit !== null ? ` of ${formatMicroUsd(limit)}` : ""}${pending > 0 ? ` · ${formatMicroUsd(pending)} pending` : ""}`;
const destLabel = (app: ConnectedAppDto, rs: ReturnType<typeof resolveAppRouteStatus>) => rs.blocked || app.localOnly ? rs.label : `${rs.label}${app.modelOverride ? ` · ${app.modelOverride.split("/").filter(Boolean).pop() ?? app.modelOverride}` : ""}${app.route === null ? " (default)" : ""}`;
const activityCostKnown = (e: ActivityEntryDto) => e.costKnown === false ? false : e.costKnown === true || e.costMicroUsd > 0 || e.route === "local" || e.status === "blocked";
const activityCostLabel = (e: ActivityEntryDto, verbose = false) => activityCostKnown(e) ? formatMicroUsd(e.costMicroUsd) : (verbose ? "Unpriced (see Receipts)" : "—");
const PAYMENT_NETWORKS = [["ethereum", "Ethereum", "Chain 1 · zkAPI"], ["base", "Base", "Chain 8453 · Venice USDC"], ["tempo", "Tempo", "Chain 4217 · Boundless USDC.e"], ["arc", "Arc", "Chain 5042 · Public USDC bridge"]] as const;
const ALL_ROUTES: DoorRoute[] = ["local", "near", "venice", "surplus", "tempo", "zkapi"];
const SPEND_META = {
  daily: { err: "Enter a valid USD amount such as 5.00", patch: (v: number): SpendPolicyPatch => ({ dailyLimitMicroUsd: v }), msg: (v: number) => `Daily spend cap set to ${formatMicroUsd(v)} / day` },
  monthly: { err: "Enter a valid monthly USD cap such as 50.00, or leave blank", patch: (v: number): SpendPolicyPatch => ({ monthlyLimitMicroUsd: v }), msg: (v: number) => `Monthly spend cap set to ${formatMicroUsd(v)}` },
  perCall: { err: "Enter a valid per-request USD cap such as 0.50", patch: (v: number): SpendPolicyPatch => ({ perCallLimitMicroUsd: v }), msg: (v: number) => `Per-request cap set to ${formatMicroUsd(v)}` },
};

const RECEIPT_STATUS_LABELS: Record<string, string> = { settled: "Paid", reserved: "Pending", ambiguous: "Needs check", released: "Cancelled", failed: "Failed", estimated: "Estimated", unresolved: "Pending check" };
const COST_SOURCE_LABELS: Record<string, string> = { reported: "Reported by provider", estimated: "Estimated", unknown: "Amount unknown" };
const PRIVACY_MODE_LABELS: Record<string, string> = { "degraded-regex-only": "Basic secret check only", degraded_regex_only: "Basic secret check only", degradedRegexOnly: "Basic secret check only", tee: "Verified private enclave", local: "On this device", local_only: "On this device", e2ee: "End-to-end encrypted", e2ee_v4: "End-to-end encrypted", "e2ee v4": "End-to-end encrypted", "gasless eip-3009 permit": "Gasless authorization" };
const SIGNATURE_LABELS: Record<string, string> = { signed: "Signed", unsigned: "Unsigned", altered: "Altered", untrusted: "Untrusted", unverified: "Unverified", modelVerified: "Verified by model", gatewayVerified: "Verified by gateway", unavailable: "Unavailable", invalidBlocked: "Invalid (blocked)", unavailableBlocked: "Missing (blocked)" };
const formatPrivacyMode = (raw: string) => { const k = raw.trim().toLowerCase(); return k in PRIVACY_MODE_LABELS ? PRIVACY_MODE_LABELS[k] : /\s/.test(raw) ? raw.replace(/\bE2EE v4\b/g, "End-to-end encrypted") : humanizeToken(raw, PRIVACY_MODE_LABELS); };

const matchedToolFor = (app: ConnectedAppDto, tools: DetectedCodingTool[]) =>
  tools.find((t) => t.linkedAppId === app.id) ?? tools.find((t) => !t.linkedAppId && t.name.toLowerCase() === app.name.toLowerCase()) ?? null;
const healthLine = (c: DoorConnectionCheck, fwOn: boolean) => {
  if (!c.ok) return c.summary;
  const status = c.summary.startsWith("Reachable") ? "Reachable (key stored in app)" : "Working";
  const models = (c.modelCount ?? 0) > 0 ? plural(c.modelCount!, "model", "models") : null;
  return [status, `${c.latencyMs}ms`, models, fwOn ? "Firewall on" : "Firewall off"].filter(Boolean).join(" · ");
};
const useSummary = (app: ConnectedAppDto) => !app.requests ? "No requests yet" : `${plural(app.requests, "request", "requests")}${app.lastUsed ? ` · ${formatRelativeTime(app.lastUsed)}` : ""}`;

export function AppsFirewallView({
  state, tools, apps, activity, grants = [], requestedTab, onRefreshAll, onGrantsChanged, onApplyPreset, onUpdateRule, onUpdateSpend,
  onSetPaused,
  onSetDefaultRoute,
  onPreviewTripwire,
  onPreviewPermissionHud,
  onOpenFunds,
  onOpenTaskmarket,
  phase3Status,
  onStartCloak,
  onAnnounce,
}: {
  state: AppStateSnapshot;
  tools: DetectedCodingTool[];
  apps: ConnectedAppDto[];
  activity: ActivityEntryDto[];
  grants?: PermissionGrant[];
  requestedTab?: { tab: AppsViewTab; seq: number } | null;
  onRefreshAll: () => Promise<void>;
  onGrantsChanged?: () => void;
  onApplyPreset: (p: FirewallPreset) => Promise<void>;
  onUpdateRule: (p: FirewallRulePatch) => Promise<void>;
  onUpdateSpend: (p: SpendPolicyPatch) => Promise<void>;
  onSetPaused: (paused: boolean) => Promise<void>;
  onSetDefaultRoute: (r: DoorRoute, failover?: boolean) => Promise<void>;
  onPreviewTripwire: () => Promise<void>;
  onPreviewPermissionHud?: () => Promise<void>;
  onOpenFunds: () => void;
  onOpenTaskmarket?: () => void;
  phase3Status: Phase3RuntimeStatusDto | null;
  onStartCloak: () => Promise<void>;
  onAnnounce: (msg: string) => void;
}) {
  const [activeTab, setActiveTab] = useState<AppsViewTab>(requestedTab?.tab ?? "apps");
  const [wslOnly, setWslOnly] = useState(false);
  const [healthMap, setHealthMap] = useState<Record<string, { check?: DoorConnectionCheck }>>({});
  const [lastWire, setLastWire] = useState<WireOutcome | null>(null), [lastMcp, setLastMcp] = useState<ContextMcpWireOutcome | null>(null), [connecting, setConnecting] = useState<null | { initialName?: string; wsl?: boolean }>(null);
  const [inspecting, setInspecting] = useState<ActivityEntryDto | null>(null), [rulesAppId, setRulesAppId] = useState<string | null>(null);
  const [disc, setDisc] = useState({ route: false, spend: false, rules: false, hermes: false, advanced: state.door.state === "refused" });
  const [hermes, setHermes] = useState<HermesInstallationStatusDto | null>(null);
  const [hermesProfile, setHermesProfile] = useState("default");
  const [hermesLocalAux, setHermesLocalAux] = useState(false);
  const [hermesWireMcp, setHermesWireMcp] = useState(true);
  const [hermesAudit, setHermesAudit] = useState<HermesCloudAuditReportDto | null>(null);
  const [hermesBundle, setHermesBundle] = useState<HermesCloudBundleExportDto | null>(null);
  const [hermesRemote, setHermesRemote] = useState<HermesRemoteMcpStatusDto | null>(null);
  const [hermesLeaseCreated, setHermesLeaseCreated] = useState<HermesRemoteMcpCreateOutcomeDto | null>(null);
  const [hermesRemoteOpts, setHermesRemoteOpts] = useState({ label: "Cloud Agent", ttlMinutes: 60, allowContextRead: true, allowMemory: false, allowWriteDraft: false, allowTaskmarketRead: false, allowTaskmarketPropose: false });
  const hermesMcpCaps = [["allowContextRead", "Context"], ["allowMemory", "Memory"], ["allowWriteDraft", "Drafts"], ["allowTaskmarketRead", "TM Scout"], ["allowTaskmarketPropose", "TM Propose"]] as const;
  const hasCapability = hermesMcpCaps.some(([k]) => hermesRemoteOpts[k]);
  const [hermesMsg, setHermesMsg] = useState<string | null>(null);
  const { drafts, setDraft, dirtyRef: dirtyDraftsRef } = useDirtyDrafts({ words: state.privateWords, model: state.doorModel, port: String(state.doorPort), daily: formatMicroUsdInput(state.spendPolicy.dailyLimitMicroUsd), monthly: state.spendPolicy.monthlyLimitMicroUsd !== null ? formatMicroUsdInput(state.spendPolicy.monthlyLimitMicroUsd) : "", perCall: formatMicroUsdInput(state.spendPolicy.perCallLimitMicroUsd) });
  const [spendErr, setSpendErr] = useState<string | null>(null), [doorCheck, setDoorCheck] = useState<DoorConnectionCheck | null>(null);
  const [confirmReset, setConfirmReset] = useState(false), [neural, setNeural] = useState<NeuralPiiStatusSnapshot | null>(null);
  const [appLimit, setAppLimit] = useState(50), [activityLimit, setActivityLimit] = useState(50), [receiptLimit, setReceiptLimit] = useState(50);

  const wireOp = useKeyedAsync(), miscOp = useKeyedAsync(onAnnounce), neuralAct = useAsyncAction(async (fn: () => Promise<void>) => fn());
  const portAct = useAsyncAction(async () => {
    const text = drafts.port.trim(); if (text === String(state.doorPort)) { dirtyDraftsRef.current.delete("port"); return; }
    const port = /^\d+$/.test(text) ? Number(text) : NaN;
    if (!(port >= 1024 && port <= 65535)) throw new Error("Use a number from 1024 to 65535.");
    dirtyDraftsRef.current.delete("port");
    await cloakIpc.setDoorPort(port); await onRefreshAll(); onAnnounce(`Port ${port} saved. Connect your apps again.`);
  });
  const refreshNeural = useCallback(async () => { try { setNeural(await cloakIpc.getNeuralPiiStatus()); } catch { /* keep last */ } }, []);
  const refreshHermes = useCallback(async () => {
    try {
      const [s, rm] = await Promise.all([cloakIpc.getHermesStatus(), cloakIpc.getHermesRemoteMcpStatus()]);
      setHermes(s); setHermesRemote(rm);
      const prof = s.profiles.find((p) => p.name === hermesProfile) ?? s.profiles.find((p) => p.isActive) ?? s.profiles[0];
      if (prof) {
        if (!s.profiles.some((p) => p.name === hermesProfile)) setHermesProfile(prof.name);
        if (prof.providerWired) { setHermesLocalAux(prof.localAuxEnabled); setHermesWireMcp(prof.contextMcpWired); }
      }
    } catch { /* keep last */ }
  }, [hermesProfile]);
  useEffect(() => { if (requestedTab) setActiveTab(requestedTab.tab); }, [requestedTab]);
  useEffect(() => { void refreshNeural(); }, [refreshNeural, state.neuralPii]);
  useEffect(() => { void refreshHermes(); }, [refreshHermes, state.doorPort]);
  useEffect(() => { portAct.clearError(); }, [state.doorPort]);

  const toggleDisc = (k: keyof typeof disc) => setDisc((p) => ({ ...p, [k]: !p[k] }));
  const rulesApp = apps.find((a) => a.id === rulesAppId) ?? null, fw = state.firewallSnapshot, firewallOn = fw.blockSecrets || fw.maskEntities, cloudStop = phase3Status ? (firstStop(phase3Status)?.stop ?? null) : null;
  const activePreset: FirewallPreset | null = state.firewallLevel === "custom" ? null : state.firewallLevel, activeProject = state.projectProfiles.find((p) => p.id === state.activeProjectId);
  // The host connector cannot configure installations detected inside WSL.
  const hostTools = tools.filter((t) => !t.wsl);
  const matchedEntries = apps.map((app) => ({ app, tool: matchedToolFor(app, hostTools) }));
  const matchedToolIds = new Set(matchedEntries.map((e) => e.tool?.id).filter((id): id is string => Boolean(id)));
  const orphanWiredTools = hostTools.filter((t) => t.wired && !matchedToolIds.has(t.id));
  const unconnectedTools = tools.filter((t) => t.wsl || (!t.wired && !matchedToolIds.has(t.id)));
  const wslTools = unconnectedTools.filter((t) => t.wsl);
  const shownUnconnected = wslOnly && wslTools.length ? wslTools : unconnectedTools;
  const openPort = state.door.state === "open" && !state.doorPaused ? state.door.port : null;
  const probeTarget = useCallback(async (key: string, appId: string | null, toolId: string | null) => {
    const pending = {};
    setHealthMap((prev) => ({ ...prev, [key]: pending }));
    const check = await cloakIpc.probeConnectedApp(appId, toolId).catch((err) => ({
      ok: false, latencyMs: 0, summary: errText(err),
    }));
    // A new check or a change of targets replaces the pending entry.
    setHealthMap((prev) => prev[key] === pending ? { ...prev, [key]: { check } } : prev);
  }, []);
  const appsProbeSig = apps.map((a) => `${a.id}:${a.paused}`).join(","), toolsProbeSig = hostTools.map((t) => `${t.id}:${t.wired}:${t.linkedAppId ?? ""}`).join(",");
  useEffect(() => {
    setHealthMap({});
    if (activeTab !== "apps" || openPort === null) return;
    const targets: Array<[string, string | null, string | null]> = [];
    for (const { app, tool } of matchedEntries) {
      if (app.paused) continue;
      targets.push([app.id, app.id, tool?.wired ? tool.id : null]);
    }
    for (const t of orphanWiredTools) targets.push([`tool:${t.id}`, null, t.id]);
    if (targets.length) void Promise.all(targets.map(([k, aid, tid]) => probeTarget(k, aid, tid)));
  }, [activeTab, openPort, appsProbeSig, toolsProbeSig, probeTarget]);
  const runNeuralModel = (op: () => Promise<NeuralPiiStatusSnapshot>, msg: string) => void neuralAct.run(async () => { try { setNeural(await op()); await onRefreshAll(); onAnnounce(msg); } catch (err) { await refreshNeural(); throw err; } });
  const toggleNeural = (on: boolean) => (on && neural && !neural.isInstalledOnDisk) ? runNeuralModel(cloakIpc.downloadNeuralPiiModel, "Smart masking model downloaded and loaded") : void neuralAct.run(async () => { await onUpdateRule({ neuralPii: on }); await refreshNeural(); onAnnounce(on ? "Smart masking enabled" : "Smart masking turned off"); });
  const runTool = (tool: DetectedCodingTool, wire: boolean, linkedAppId?: string | null) => void wireOp.run(`wire:${tool.id}`, async () => {
    if (wire) { setLastWire(await cloakIpc.wireCodingTool(tool.id)); }
    else { await cloakIpc.unwireCodingTool(tool.id); if (linkedAppId) setHealthMap((p) => { const n = { ...p }; delete n[linkedAppId]; return n; }); if (lastWire?.toolId === tool.id) setLastWire(null); if (lastMcp?.toolId === tool.id) setLastMcp(null); }
    await onRefreshAll(); await refreshHermes(); onGrantsChanged?.();
    onAnnounce(wire ? `Connected ${tool.name} through Cloak` : `Disconnected ${tool.name} and restored its settings`);
  });
  const toggleContextMcp = (tool: DetectedCodingTool, currentlyWired: boolean) => void wireOp.run(`mcp:${tool.id}`, async () => {
    if (currentlyWired) { await cloakIpc.unwireToolContextMcp(tool.id); if (lastMcp?.toolId === tool.id) setLastMcp(null); onAnnounce(`Disconnected Local Context from ${tool.name}`); }
    else { const out = await cloakIpc.wireToolContextMcp(tool.id); setLastMcp(out); onAnnounce(`Connected Local Context to ${tool.name}`); }
    await onRefreshAll(); await refreshHermes();
  });
  const activeHermesProf = hermes?.profiles.find((p) => p.name === hermesProfile) ?? hermes?.profiles.find((p) => p.isActive) ?? hermes?.profiles[0] ?? null;
  const hermesProtected = Boolean(activeHermesProf?.providerWired);
  const hermesActiveRouted = Boolean(activeHermesProf?.providerWired && activeHermesProf?.activeModelRouted);
  const neuralOfflineLocked = Boolean(state.offlineSessionEnforced && !neural?.isInstalledOnDisk);
  const hermesCachedTok = activity.filter((e) => e.appName.toLowerCase().includes("hermes")).reduce((a, e) => a + (e.cachedPromptTokens ?? 0), 0);
  const hermesPromptTok = activity.filter((e) => e.appName.toLowerCase().includes("hermes")).reduce((a, e) => a + (e.promptTokens ?? 0), 0);
  const hermesCacheBadge = hermesCachedTok > 0 ? `Cache ${hermesPromptTok > 0 ? `${Math.min(100, Math.round((hermesCachedTok * 100) / Math.max(hermesPromptTok, hermesCachedTok)))}% · ` : ""}${hermesCachedTok >= 1000 ? `${(hermesCachedTok / 1000).toFixed(1)}k` : hermesCachedTok} tok` : null;
  const applyHermesPrivacy = (enable: boolean, opts?: { localAux?: boolean; wireMcp?: boolean; profile?: string }) =>
    void miscOp.run("hermes", async () => {
      const target = opts?.profile ?? hermesProfile;
      const localAux = opts?.localAux ?? hermesLocalAux;
      const wireMcp = opts?.wireMcp ?? hermesWireMcp;
      if (enable) {
        const res = await cloakIpc.wireHermesPrivacy({ profileName: target, switchActiveModel: true, wireContextMcp: wireMcp, localAuxEnabled: localAux, installPlugin: true });
        setHermesMsg(`Privacy ON for Hermes (${res.profileName}) — prompt caching preserved.`);
        onAnnounce(`Privacy enabled for Hermes (${res.profileName})`);
      } else {
        await cloakIpc.unwireHermesPrivacy(target);
        setHermesMsg(`Restored previous Hermes config for profile ${target}.`);
        onAnnounce(`Restored Hermes config (${target})`);
      }
      await onRefreshAll(); await refreshHermes();
    });
  const runAppOp = (key: string, fn: () => Promise<unknown>, msg: string) => void miscOp.run(key, async () => { await fn(); await onRefreshAll(); onAnnounce(msg); });
  const commitSpendCap = async (kind: keyof typeof SPEND_META, raw: string) => {
    const t = raw.trim(); setSpendErr(null);
    if (kind === "monthly" && !t) { dirtyDraftsRef.current.delete("monthly"); return onUpdateSpend({ clearMonthlyLimit: true }).then(() => onAnnounce("Cleared monthly spend cap"), (e) => setSpendErr(errText(e))); }
    const parsed = parseUsdToMicro(t); if (parsed === null) return setSpendErr(SPEND_META[kind].err);
    dirtyDraftsRef.current.delete(kind);
    try { await onUpdateSpend(SPEND_META[kind].patch(parsed)); onAnnounce(SPEND_META[kind].msg(parsed)); } catch (e) { setSpendErr(errText(e)); }
  };
  const appSpend = (app: ConnectedAppDto, rs: ReturnType<typeof resolveAppRouteStatus>) => rs.blocked ? "Blocked by security profile" : app.localOnly || (rs.route === "local" && !app.allowedAlternatives.some((r) => r !== "local" && routeAllowedInProfile(r, state.securityProfile))) ? "Free ($0)" : rs.route === "near" && !app.spentTodayMicroUsd && !app.reservedTodayMicroUsd ? "NEAR API key · End-to-end encrypted" : spendLine("Today", app.spentTodayMicroUsd, app.dailyLimitMicroUsd ?? (rs.route && billsWallet(rs.route) && state.spendPolicy.enabled ? state.spendPolicy.dailyLimitMicroUsd : null), app.reservedTodayMicroUsd);
  const commitModel = () => { dirtyDraftsRef.current.delete("model"); const m = drafts.model.trim(); if (m !== state.doorModel) void cloakIpc.updateSettings({ doorModel: m }).then(() => { onAnnounce(`Default model: ${m || "Auto"}`); return onRefreshAll(); }); };
  const commitWords = () => { dirtyDraftsRef.current.delete("words"); if (drafts.words !== state.privateWords) { void onUpdateRule({ privateWords: drafts.words }); onAnnounce("Updated Private words"); } };
  const paranoidLocked = Boolean(state.paranoidModeEnabled);
  const cloudRules = state.securityProfile === "localOnly" ? [] : [
    { title: "Route cloud providers through Tor", description: paranoidLocked ? "Locked on while Paranoid Mode is on." : "Hides your IP from the cloud provider, but causes slower requests.", checked: fw.tokenTor, disabled: paranoidLocked || state.securityProfile === "anonCloud", onChange: (tokenTor: boolean) => void onUpdateRule({ tokenTor }) },
    { title: "Tor for NEAR AI", description: "Hides your IP from NEAR and Intel attestation servers.", checked: fw.nearTor, onChange: (nearTor: boolean) => void onUpdateRule({ nearTor }) },
    { title: "Require NEAR response signature", description: "Blocks NEAR replies that arrive unsigned. Replies with a bad signature are always blocked.", checked: fw.nearRequireSignature, onChange: (nearRequireSignature: boolean) => void onUpdateRule({ nearRequireSignature }) },
    { title: "Cover traffic", description: paranoidLocked ? "Locked on while Paranoid Mode is on. Fetches random public pages over Tor to blur prompt timing." : state.securityProfile === "anonCloud" ? "Locked ON under zkAPI only. Fetches random public pages over Tor to blur prompt timing." : "Periodically fetches random public pages over Tor while Cloak runs.", checked: fw.cover, disabled: paranoidLocked || state.securityProfile === "anonCloud", onChange: (cover: boolean) => void onUpdateRule({ cover }) },
  ];
  const neuralPill: ["amber" | "green" | "red" | "neutral", string] = neuralAct.busy || neural?.status.state === "downloading" ? ["amber", "Downloading…"] : neural?.status.state === "loading" ? ["amber", "Loading…"] : neural?.status.state === "ready" ? [state.neuralPii ? "green" : "neutral", state.neuralPii ? "On · Ready" : "Installed · Off"] : neural?.status.state === "installed" ? ["neutral", "Installed · Off"] : neural?.status.state === "failed" ? ["red", "Failed"] : ["neutral", "Not downloaded"];

  return (
    <div className="mx-auto max-w-[860px] space-y-5 pb-8">
      <header className="space-y-3">
        <h1 className="text-[22px] font-semibold tracking-tight">Connected Apps</h1>
        <div className="max-w-[560px]"><SegmentedControl<AppsViewTab> ariaLabel="Connected Apps section" value={activeTab} onChange={setActiveTab} options={[{ value: "apps", label: "Apps & Rules" }, { value: "agentHome", label: "Agent Home" }, { value: "activity", label: "Live Activity" }, { value: "permissions", label: "Permissions" }]} /></div>
      </header>
      <Suspense fallback={null}>
        {activeTab === "agentHome" && <AgentHomeView state={state} onOpenTaskmarket={onOpenTaskmarket} onAnnounce={onAnnounce} />}
        {activeTab === "activity" && <UnifiedActivityPanel />}
        {activeTab === "permissions" && <PermissionsCenterPanel doorPort={state.doorPort} apps={apps} doorPaused={state.doorPaused} onPreviewHud={onPreviewPermissionHud ?? (async () => {})} onGrantsChanged={onGrantsChanged} onAnnounce={onAnnounce} />}
      </Suspense>
      {activeTab === "apps" && (
        <>
          <SectionCard headingId="card-apps-heading" title="Connected Apps" className="p-5 space-y-4" actions={<button type="button" onClick={() => setConnecting({})} className="cloak-btn-secondary inline-flex items-center gap-1.5"><Plus aria-hidden="true" className="h-3.5 w-3.5" />Connect app…</button>}>
            <SubtlePanel className="flex flex-wrap items-center justify-between gap-3 p-3.5">
              <div className="flex items-start gap-2.5 min-w-0">
                {state.doorPaused ? <PauseCircle aria-hidden="true" className="mt-0.5 h-5 w-5 shrink-0 text-warn" /> : state.door.state === "open" ? <CheckCircle2 aria-hidden="true" className="mt-0.5 h-5 w-5 shrink-0 text-ok" /> : <CircleDashed aria-hidden="true" className="mt-0.5 h-5 w-5 shrink-0 text-sec" />}
                <div className="min-w-0"><div className="flex flex-wrap items-center gap-2"><span className="text-[13.5px] font-semibold">{state.doorPaused ? "Connected apps paused" : doorTitle(state.door)}</span><span className="tabular-nums text-[12px] text-sec">Today: {formatMicroUsd(state.spendSnapshot.spentTodayMicroUsd)}{state.spendPolicy.enabled ? ` / ${formatMicroUsd(state.spendPolicy.dailyLimitMicroUsd)}` : " (no daily cap)"}</span></div><p className="mt-0.5 text-[12px] text-sec">{state.doorPaused ? "New and queued Connected App requests are blocked. Local Chat stays ready." : "Only apps on this PC can connect, and every request passes Privacy Shield first."}</p></div>
              </div>
              <button type="button" onClick={() => void onSetPaused(!state.doorPaused)} className="cloak-btn-secondary inline-flex shrink-0 items-center gap-1.5">{state.doorPaused ? <><PlayCircle aria-hidden="true" className="h-3.5 w-3.5" />Resume</> : <><PauseCircle aria-hidden="true" className="h-3.5 w-3.5" />Pause apps</>}</button>
            </SubtlePanel>
            {state.door.state === "closed" && !state.doorPaused && (
              <div className="flex items-center justify-between gap-3"><p className="min-w-0 text-[12px] text-sec">{cloudStop ? (cloudStop.startAgain ? cloudStop.title : `${cloudStop.title} ${cloudStop.remedy}`) : "Cloak isn't running."}</p>{(!cloudStop || cloudStop.startAgain) && <button type="button" disabled={miscOp.isBusy("start")} className="cloak-btn-secondary inline-flex shrink-0 items-center gap-1.5" onClick={() => void miscOp.run("start", onStartCloak)}><PlayCircle aria-hidden="true" className="h-3.5 w-3.5" />{miscOp.isBusy("start") ? "Starting…" : cloudStop ? "Start Again" : "Start"}</button>}</div>
            )}
            {state.door.state === "refused" && (
              <div className="flex items-center justify-between gap-3"><p className="min-w-0 text-[12px] text-sec">{doorRefusalWords(state.door.refusal)}</p><div className="flex shrink-0 items-center gap-1.5">{state.door.refusal.kind === "portTaken" && <button type="button" className="cloak-btn-secondary" onClick={() => { setDisc((p) => ({ ...p, advanced: true })); requestAnimationFrame(() => document.getElementById("door-port-input")?.focus()); }}>Change Port…</button>}<button type="button" onClick={() => void cloakIpc.openDoorAgain()} className="cloak-btn-secondary">Try Again</button></div></div>
            )}
            {!matchedEntries.length && !orphanWiredTools.length ? (
              <p className="text-[12.5px] text-sec">No apps connected yet. Connect a detected coding agent below or create a key for any OpenAI or Anthropic app or script.</p>
            ) : (
              <div className="space-y-2">
                {matchedEntries.slice(0, appLimit).map(({ app, tool }) => {
                  const rs = resolveAppRouteStatus(app, state.securityProfile, state.defaultRoute, state.smartAutoFailover);
                  const toolWired = Boolean(tool?.wired), effPaused = state.doorPaused || app.paused;
                  const probe = openPort !== null && !effPaused ? healthMap[app.id] : undefined;
                  const health = probe?.check, probing = Boolean(probe && !health);
                  const disconnecting = Boolean(tool && wireOp.isBusy(`wire:${tool.id}`)), mcpBusy = Boolean(tool && wireOp.isBusy(`mcp:${tool.id}`)), appBusy = miscOp.isBusy(`app:${app.id}`);
                  const appGrants = grants.filter((g) => g.appId === app.id), activeGrants = effPaused ? 0 : appGrants.length, pausedGrants = effPaused ? appGrants.length : 0;
                  const canMcp = Boolean(tool && toolWired && tool.supportsContextMcp), mcpWired = Boolean(tool?.contextMcpWired);
                  const projName = app.projectId ? state.projectProfiles.find((p) => p.id === app.projectId)?.name ?? "Project" : null;
                  const summary = [projName ? `${destLabel(app, rs)} · ${projName}` : destLabel(app, rs), appSpend(app, rs), !app.localOnly && app.allowedAlternatives.length > 0 ? `+${plural(app.allowedAlternatives.length, "backup route", "backup routes")}` : null, useSummary(app)].filter(Boolean).join(" · ");
                  return (
                    <div key={app.id} className={`rounded-[10px] border p-3 space-y-2 ${effPaused ? "border-hairline bg-subtle/60" : "border-strong/70 bg-subtle"}`}>
                      <div className="flex flex-wrap items-center justify-between gap-2">
                        <div className="flex min-w-0 flex-1 items-center gap-2.5">
                          <span aria-hidden="true" className={`inline-flex h-7 w-7 shrink-0 items-center justify-center rounded-[7px] ${effPaused ? "bg-hover text-muted" : "bg-active text-ink"}`}>{tool ? <Terminal className="h-3.5 w-3.5" /> : <Cable className="h-3.5 w-3.5" />}</span>
                          <div className="flex min-w-0 flex-wrap items-center gap-1.5">
                            <span className="min-w-0 [overflow-wrap:anywhere] text-[13px] font-semibold" title={tool ? `${app.name} — ${tool.path}` : app.name}>{app.name}</span>
                            {!toolWired && <code className="font-mono-cloak text-[11px] text-muted">{app.keyPrefix}</code>}
                          </div>
                        </div>
                        <div className="flex flex-wrap shrink-0 items-center gap-1.5">
                          <button type="button" disabled={appBusy || disconnecting} aria-label={app.pinned ? `Unpin ${app.name} from the Cloak menu` : `Pin ${app.name} to the Cloak menu`} title={app.pinned ? "Remove this shortcut from the Cloak menu." : "Pin to the Cloak menu to switch private cloud on or off."} onClick={() => runAppOp(`app:${app.id}`, () => cloakIpc.setAppPinned(app.id, !app.pinned), `${app.pinned ? "Unpinned" : "Pinned"} ${app.name}`)} className="cloak-btn-secondary inline-flex items-center gap-1"><Pin aria-hidden="true" className="h-3.5 w-3.5" fill={app.pinned ? "currentColor" : "none"} />{app.pinned ? "Pinned" : "Pin"}</button>
                          <button type="button" disabled={appBusy || disconnecting} aria-label={`${app.paused ? "Resume" : "Pause"} ${app.name}`} onClick={() => runAppOp(`app:${app.id}`, () => cloakIpc.setAppPaused(app.id, !app.paused), `${app.paused ? "Resumed" : "Paused"} ${app.name}`)} className="cloak-btn-secondary inline-flex items-center gap-1">{app.paused ? <PlayCircle aria-hidden="true" className="h-3.5 w-3.5" /> : <PauseCircle aria-hidden="true" className="h-3.5 w-3.5" />}{app.paused ? "Resume" : "Pause"}</button>
                          <button type="button" disabled={disconnecting} aria-label={`Rules for ${app.name}`} onClick={() => setRulesAppId(app.id)} className="cloak-btn-secondary inline-flex items-center gap-1"><SlidersHorizontal aria-hidden="true" className="h-3.5 w-3.5" />Rules…</button>
                          {tool && toolWired ? (
                            <button type="button" disabled={disconnecting || mcpBusy} title={`Disconnects ${app.name} and restores its backed-up config.`} onClick={() => runTool(tool, false, app.id)} className="cloak-btn-secondary">{disconnecting ? "Disconnecting…" : "Disconnect"}</button>
                          ) : (
                            <button type="button" disabled={appBusy} aria-label={`Remove ${app.name}`} title="Revoke API key and remove app" onClick={() => runAppOp(`app:${app.id}`, () => cloakIpc.removeConnectedApp(app.id), `Removed ${app.name}`)} className="cloak-icon-btn inline-flex h-7 w-7 items-center justify-center rounded-[7px] text-sec hover:bg-hover hover:text-err cursor-pointer"><Trash2 aria-hidden="true" className="h-3.5 w-3.5" /></button>
                          )}
                        </div>
                      </div>
                      <div className="pl-[38px] space-y-0.5">
                        <div className="flex flex-wrap items-center gap-1.5 text-[11.5px] tabular-nums">
                          {effPaused ? (<><PauseCircle aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-warn" /><span className="text-sec">{state.doorPaused && !app.paused ? "All Connected Apps paused · requests blocked" : "Paused · requests blocked"}</span></>)
                            : health ? (
                              <>
                                {health.ok ? (
                                  <CheckCircle2 aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-ok" />
                                ) : (
                                  <AlertTriangle aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-warn" />
                                )}
                                <span className={health.ok ? "text-sec" : "text-warn"}>{healthLine(health, firewallOn)}</span>
                                {!health.ok && health.statusCode === 401 && tool && (
                                  <button
                                    type="button"
                                    disabled={disconnecting}
                                    onClick={() => runTool(tool, true)}
                                    className="cloak-btn-secondary py-0 px-2 text-[11px]"
                                  >
                                    {disconnecting ? "Reconnecting…" : "Reconnect"}
                                  </button>
                                )}
                              </>
                            )
                            : probing ? (<><RefreshCw aria-hidden="true" className="h-3 w-3 shrink-0 animate-spin text-sec" /><span className="text-sec">Checking connection…</span></>)
                            : (<><CircleDashed aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-muted" /><span className="text-sec">Waiting for Cloak Incognito</span></>)}
                          {!effPaused && openPort !== null && <button type="button" disabled={probing} aria-label={`Re-test ${app.name}`} title="Re-check connection and Firewall without spending anything." onClick={() => void probeTarget(app.id, app.id, toolWired && tool ? tool.id : null)} className="inline-flex h-5 w-5 items-center justify-center rounded text-muted hover:bg-hover hover:text-ink cursor-pointer disabled:opacity-45"><RefreshCw aria-hidden="true" className={`h-3 w-3 ${probing ? "animate-spin" : ""}`} /></button>}
                        </div>
                        <p className="text-[11.5px] tabular-nums text-sec [overflow-wrap:anywhere]">{summary}</p>
                      </div>
                      {(canMcp || activeGrants > 0 || pausedGrants > 0) && (
                        <div className="flex flex-wrap items-center justify-between gap-2 border-t border-hairline pt-2 text-[11.5px]">
                          <div className="flex flex-wrap items-center gap-2">
                            {canMcp && <span className="inline-flex items-center gap-1.5" title="Localhost Context MCP"><span aria-hidden="true" className={`h-1.5 w-1.5 rounded-full ${mcpWired ? "bg-ok" : "bg-muted/60"}`} /><span className={mcpWired ? "font-medium text-ink" : "text-sec"}>{mcpWired ? "Local Context on" : "Local Context off"}</span></span>}
                            {(activeGrants > 0 || pausedGrants > 0) && <button type="button" onClick={() => setActiveTab("permissions")} title={activeGrants > 0 ? `Active permissions for ${app.name}. Click to manage.` : "Permissions are inactive while this app or Connected Apps are paused."} className="cursor-pointer"><StatusPill tone={activeGrants > 0 ? "green" : "amber"}>{activeGrants > 0 ? plural(activeGrants, "permission", "permissions") : `${plural(pausedGrants, "permission", "permissions")} (paused)`}</StatusPill></button>}
                          </div>
                          {canMcp && tool && <button type="button" disabled={disconnecting || mcpBusy} onClick={() => toggleContextMcp(tool, mcpWired)} title={mcpWired ? "Removes Cloak’s Context MCP entry and restores the prior config." : `Connects Cloak’s localhost Context MCP into ${tool.name} with a reversible backup.`} className="cloak-btn-secondary py-0.5 px-2 text-[11.5px]">{mcpBusy ? "Updating…" : mcpWired ? "Disconnect Local Context" : "Connect Local Context"}</button>}
                        </div>
                      )}
                    </div>
                  );
                })}
                <ShowMoreFooter shown={appLimit} total={matchedEntries.length} onMore={() => setAppLimit((n) => n + 50)} />
                {orphanWiredTools.map((tool) => {
                  const busy = wireOp.isBusy(`wire:${tool.id}`), mcpBusy = wireOp.isBusy(`mcp:${tool.id}`), health = openPort !== null ? healthMap[`tool:${tool.id}`]?.check : undefined;
                  return (
                    <div key={`orphan-${tool.id}`} className="rounded-[10px] border border-strong/70 bg-subtle p-3 space-y-1.5">
                      <div className="flex flex-wrap items-center justify-between gap-2">
                        <div className="flex min-w-0 flex-1 items-center gap-2.5"><span aria-hidden="true" className="inline-flex h-7 w-7 shrink-0 items-center justify-center rounded-[7px] bg-active text-ink"><Terminal className="h-3.5 w-3.5" /></span><span className="min-w-0 [overflow-wrap:anywhere] text-[13px] font-semibold" title={tool.path}>{tool.name}</span>{!health && <span className="text-[11.5px] text-muted">{busy ? "Disconnecting…" : state.doorPaused ? "Paused" : openPort === null ? "Waiting" : "Checking…"}</span>}</div>
                        <div className="flex flex-wrap shrink-0 items-center gap-1.5">
                          {tool.supportsContextMcp && <button type="button" disabled={busy || mcpBusy} title={tool.contextMcpWired ? "Removes Cloak’s Context MCP entry." : "Connects Cloak’s localhost Context MCP."} onClick={() => toggleContextMcp(tool, Boolean(tool.contextMcpWired))} className="cloak-btn-secondary">{mcpBusy ? "Updating…" : tool.contextMcpWired ? "Disconnect Local Context" : "Connect Local Context"}</button>}
                          <button type="button" disabled={busy} onClick={() => runTool(tool, false, null)} className="cloak-btn-secondary">Disconnect</button>
                        </div>
                      </div>
                      {health && <div className={`flex items-center gap-1.5 pl-[38px] text-[11.5px] tabular-nums ${health.ok ? "text-sec" : "text-warn"}`}>{health.ok ? <CheckCircle2 aria-hidden="true" className="h-3.5 w-3.5 text-ok" /> : <AlertTriangle aria-hidden="true" className="h-3.5 w-3.5 text-warn" />}<span>{healthLine(health, firewallOn)}</span></div>}
                    </div>
                  );
                })}
              </div>
            )}

            {unconnectedTools.length > 0 && (
              <div className="space-y-2">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <h3 className="text-[12px] font-semibold text-sec">Detected on This {deviceNoun(state.platform)}</h3>
                  {supportsWsl2(state.platform) && wslTools.length > 0 && (
                    <button type="button" aria-pressed={wslOnly} onClick={() => setWslOnly((v) => !v)} className={`rounded-[5px] px-2 py-0.5 text-[11px] font-medium cursor-pointer ${wslOnly ? "bg-cta text-cta-text" : "bg-hover text-sec"}`}>WSL2 only</button>
                  )}
                </div>
                <div className="space-y-1.5">
                  {shownUnconnected.map((tool) => {
                    const busy = !tool.wsl && wireOp.isBusy(`wire:${tool.id}`);
                    return (
                      <div key={`${tool.id}:${tool.wsl}`} className="flex flex-wrap items-center justify-between gap-2 rounded-[8px] border border-hairline bg-card/70 px-3 py-2">
                        <div className="flex min-w-0 flex-1 items-center gap-2.5">
                          <Terminal aria-hidden="true" className="h-4 w-4 shrink-0 text-muted" />
                          <div className="min-w-0 flex-1">
                            <div className="flex flex-wrap items-center gap-1.5"><span className="min-w-0 [overflow-wrap:anywhere] text-[13px] font-medium" title={tool.path}>{tool.name}</span>{tool.wsl && <span className="rounded-[4px] border border-strong bg-hover px-1.5 py-0.5 text-[10px] font-semibold text-sec">WSL2</span>}</div>
                            <p className="font-mono-cloak truncate text-[11px] text-muted" title={tool.path}>{shortMiddle(tool.path, 20, 18)}</p>
                          </div>
                        </div>
                        {tool.wsl ? <button type="button" onClick={() => setConnecting({ initialName: tool.name, wsl: true })} className="cloak-btn-secondary shrink-0">Setup…</button>
                          : <button type="button" disabled={busy} onClick={() => runTool(tool, true)} className="cloak-btn-primary shrink-0">{busy ? "Connecting…" : "Connect"}</button>}
                      </div>
                    );
                  })}
                </div>
              </div>
            )}
            {lastWire && <AlertBanner tone="ok" title={lastWire.summary}><p className="font-mono-cloak text-[11.5px] text-sec [overflow-wrap:anywhere]">File: {lastWire.configPath}</p>{lastWire.launchHint && <CopySnippet value={lastWire.launchHint} label={`${lastWire.toolName} launch command`} onCopied={onAnnounce} />}</AlertBanner>}
            {lastMcp && <AlertBanner tone="ok" title={lastMcp.summary}><p className="font-mono-cloak text-[11.5px] text-sec [overflow-wrap:anywhere]">File: {lastMcp.configPath}</p></AlertBanner>}
            {wireOp.error && <p role="alert" className="text-[12.5px] text-err">{wireOp.error}</p>}

            <div className="space-y-3 border-t border-hairline pt-3">
              <CtrlRow id="default-route-select" label="Default route for Connected Apps" desc={`Limited by Allowed connections (${state.securityProfile === "localOnly" ? "Local PC only" : state.securityProfile === "anonCloud" ? "zkAPI only" : "Cloud allowed"}).`}>
                <select id="default-route-select" value={state.defaultRoute} onChange={(e) => void onSetDefaultRoute(e.target.value as DoorRoute)} className="cloak-input min-w-[190px]">{ALL_ROUTES.map((r) => { const ok = routeAllowedInProfile(r, state.securityProfile); return <option key={r} value={r} disabled={!ok}>{DOOR_ROUTE_META[r].label}{!ok ? " (not allowed)" : ""}</option>; })}</select>
              </CtrlRow>
              <Disclosure title="Model & failover" subtitle={`${state.doorModel || "Auto"} · Failover ${state.smartAutoFailover ? "on" : "off"}`} open={disc.route} onToggle={() => toggleDisc("route")}>
                <CtrlRow id="door-model-input" label="Default model" desc="For every app whose rules name no model."><input id="door-model-input" type="text" value={drafts.model} onChange={(e) => setDraft({ model: e.target.value })} onBlur={commitModel} onKeyDown={(e) => { if (e.key === "Enter") commitModel(); }} placeholder="Auto" spellCheck={false} autoComplete="off" className="cloak-input font-mono-cloak w-full sm:w-[220px]" /></CtrlRow>
                <ToggleRow title="Smart Private Cloud failover" description="If a cloud provider is busy or down, Cloak tries the next one your Allowed connections permit. Never goes beyond Local PC only or zkAPI only." checked={state.smartAutoFailover} disabled={state.securityProfile !== "privateCloud"} onChange={(next) => void onSetDefaultRoute(state.defaultRoute, next)} />
              </Disclosure>
            </div>
          </SectionCard>

          <SectionCard
            headingId="card-hermes-heading"
            title="Hermes Agent 1.0"
            className="p-5 space-y-3.5"
            actions={
              hermesActiveRouted && !state.doorPaused ? (
                <StatusPill tone="green">{miscOp.isBusy("hermes") ? "Updating…" : "Protected"}</StatusPill>
              ) : hermesProtected ? (
                <StatusPill tone="amber">
                  {miscOp.isBusy("hermes") ? "Updating…" : state.doorPaused ? "Paused" : "Model not routed"}
                </StatusPill>
              ) : (
                <span className="text-[11.5px] text-muted">
                  {miscOp.isBusy("hermes") ? "Updating…" : hermes?.detected ? "Detected" : "Not installed"}
                </span>
              )
            }
          >
            <ToggleRow
              title={
                hermesActiveRouted
                  ? "Privacy On"
                  : hermesProtected
                    ? "Provider wired (active model not routed)"
                    : "Turn on privacy for Hermes"
              }
              description={`${
                hermes?.hasDesktopApp && hermes?.hasCli
                  ? "Desktop + CLI detected"
                  : hermes?.hasDesktopApp
                    ? "Hermes Desktop detected"
                    : hermes?.hasCli
                      ? "Hermes CLI detected"
                      : "Works with Hermes Desktop 1.0 & CLI (~/.hermes/config.yaml)"
              } · Profile: ${activeHermesProf?.name ?? hermesProfile} · Reversible backup`}
              checked={hermesProtected}
              disabled={miscOp.isBusy("hermes")}
              onChange={(next) => applyHermesPrivacy(next)}
            />
            {hermesProtected && (
              <p className="text-[11.5px] text-muted">
                {[
                  hermesActiveRouted ? (state.doorPaused ? "Apps paused" : "Protected") : "Active model outside Cloak",
                  hermesCacheBadge ?? "Prompt cache preserved",
                  activeHermesProf?.contextMcpWired ? "Local Context on" : null,
                  activeHermesProf?.localAuxEnabled ? "Local background tasks ($0)" : null,
                  state.localSyncHermesMemory ? "Memory sync on" : null,
                  (hermesRemote?.activeLeases.length ?? 0) > 0 ? `Remote bridge (${hermesRemote!.activeLeases.length})` : null,
                ]
                  .filter(Boolean)
                  .join(" · ")}
              </p>
            )}
            {hermesMsg && <p className="text-[12px] text-sec">{hermesMsg}</p>}
            {miscOp.error && !miscOp.busy && <p role="alert" className="text-[12px] text-err">{miscOp.error}</p>}
            <Disclosure title="Options & Cloud Audit" open={disc.hermes} onToggle={() => toggleDisc("hermes")}>
              <div className="space-y-3">
                {hermes && hermes.profiles.length > 1 && (
                  <CtrlRow id="hermes-profile-select" label="Hermes profile" desc="Choose which Hermes profile to protect or audit.">
                    <select id="hermes-profile-select" value={hermesProfile} onChange={(e) => { const n = e.target.value; setHermesProfile(n); const p = hermes.profiles.find((x) => x.name === n); if (p?.providerWired) { setHermesLocalAux(p.localAuxEnabled); setHermesWireMcp(p.contextMcpWired); } }} className="cloak-input min-w-[170px]">
                      {hermes.profiles.map((p) => <option key={p.name} value={p.name}>{p.isActive ? `${p.name} (active)` : p.name}</option>)}
                    </select>
                  </CtrlRow>
                )}
                <ToggleRow
                  title="Keep background tasks on Local AI ($0)"
                  description="Routes Hermes context compression & session search to your local model via cloak-local-only."
                  checked={hermesLocalAux}
                  disabled={miscOp.isBusy("hermes")}
                  onChange={(next) => { setHermesLocalAux(next); if (hermesProtected) applyHermesPrivacy(true, { localAux: next }); }}
                />
                <ToggleRow
                  bordered
                  title="Local Context access"
                  description={<span title="Exposes Cloak's localhost Context MCP with per-scope approval prompts.">Lets Hermes ask for your local notes and profile with per-request approval. Never exposes wallets or keys.</span>}
                  checked={hermesWireMcp}
                  disabled={miscOp.isBusy("hermes")}
                  onChange={(next) => { setHermesWireMcp(next); if (hermesProtected) applyHermesPrivacy(true, { wireMcp: next }); }}
                />
                <ToggleRow
                  bordered
                  title="Share Cloak memory with Hermes"
                  description="Syncs USER.md and MEMORY.md locally between Cloak and Hermes."
                  checked={state.localSyncHermesMemory}
                  onChange={(localSyncHermesMemory) => void cloakIpc.updateSettings({ localSyncHermesMemory }).then(() => onRefreshAll())}
                />
                <div className="border-t border-hairline pt-3 space-y-2">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <div className="flex flex-wrap gap-2">
                      <button
                        type="button"
                        disabled={miscOp.isBusy("hermes-audit")}
                        className="cloak-btn-secondary"
                        onClick={() => void miscOp.run("hermes-audit", async () => { const r = await cloakIpc.auditHermesCloudMigration(hermesProfile); setHermesAudit(r); onAnnounce(r.summary); })}
                      >
                        {miscOp.isBusy("hermes-audit") ? "Auditing…" : "Audit Profile for Cloud Migration"}
                      </button>
                      <button
                        type="button"
                        disabled={miscOp.isBusy("hermes-export")}
                        className="cloak-btn-secondary"
                        onClick={() => void miscOp.run("hermes-export", async () => { const b = await cloakIpc.exportHermesCloudBundle(hermesProfile, true); setHermesBundle(b); onAnnounce(b.summary); })}
                      >
                        {miscOp.isBusy("hermes-export") ? "Exporting…" : "Export Scrubbed Bundle"}
                      </button>
                    </div>
                    <span className="text-[11px] text-muted">Read-only · skips .env · remote Hermes Cloud runs on Nous servers</span>
                  </div>
                  {hermesAudit && (
                    <AlertBanner tone={hermesAudit.clean ? "ok" : "warn"} title={hermesAudit.summary}>
                      {hermesAudit.findings.slice(0, 6).map((f, i) => (
                        <p key={`${f.relativePath}-${i}`} className="text-[11.5px] text-sec">• <code className="font-mono-cloak">{f.relativePath}</code>: {f.detail}</p>
                      ))}
                    </AlertBanner>
                  )}
                  {hermesBundle && (
                    <AlertBanner tone="ok" title={hermesBundle.summary} actions={<CopyButton value={hermesBundle.outputDir} label="Copy Path" ariaLabel="Copy exported bundle folder path" announceMsg="Copied bundle folder path" onAnnounce={onAnnounce} />}>
                      <p className="text-[11.5px] text-sec font-mono-cloak break-all" title={`SHA-256: ${hermesBundle.bundleSha256}`}>Saved to {hermesBundle.outputDir}</p>
                    </AlertBanner>
                  )}
                </div>
                <div className="border-t border-hairline pt-3 space-y-2">
                  <p className="text-[12.5px] font-medium">Remote &amp; Cloud Agent MCP Bridge</p>
                  <p className="text-[11.5px] text-sec">Issues a short-lived MCP-only token (<code>cloak-rmcp-…</code>) for ANY remote or cloud agent (Hermes Cloud, Cloud Codex, Cloud Claude, VPS harness) over SSH reverse tunnel or Tailscale Serve. Cannot call LLM/billing endpoints or read host paths; every call prompts Permission Center and scrubs secrets before leaving this PC.</p>
                  {hermesRemote?.blockedReason ? (
                    <p className="text-[12px] text-warn">{hermesRemote.blockedReason}</p>
                  ) : (
                    <div className="space-y-2">
                      <div className="flex flex-wrap items-center gap-2 text-[12px]">
                        <input type="text" aria-label="Remote agent label" value={hermesRemoteOpts.label} onChange={(e) => setHermesRemoteOpts((o) => ({ ...o, label: e.target.value }))} placeholder="Cloud Agent (e.g. Cloud Codex)" className="cloak-input w-44 text-[12px]" />
                        <select value={hermesRemoteOpts.ttlMinutes} onChange={(e) => setHermesRemoteOpts((o) => ({ ...o, ttlMinutes: Number(e.target.value) }))} className="cloak-input">
                          <option value={15}>15 min</option><option value={60}>1 hour</option><option value={240}>4 hours</option>
                        </select>
                        {hermesMcpCaps.map(([key, label]) => (
                          <label key={key} className="inline-flex items-center gap-1"><input type="checkbox" checked={hermesRemoteOpts[key]} onChange={(e) => setHermesRemoteOpts((o) => ({ ...o, [key]: e.target.checked }))} />{label}</label>
                        ))}
                        {!hasCapability && <span role="status" className="text-sec">Select at least one capability to issue a token.</span>}
                        <button type="button" disabled={!hasCapability || miscOp.isBusy("hermes-rmcp")} className="cloak-btn-primary" onClick={() => void miscOp.run("hermes-rmcp", async () => { const c = await cloakIpc.createHermesRemoteMcpLease({ ...hermesRemoteOpts, label: hermesRemoteOpts.label.trim() || "Cloud Agent" }); setHermesLeaseCreated(c); await refreshHermes(); onAnnounce("Issued Remote MCP Bridge token"); })}>Issue Token</button>
                      </div>
                      {hermesLeaseCreated && (
                        <div className="space-y-1.5 rounded-[8px] border border-hairline bg-input p-2.5">
                          <CopySnippet value={hermesLeaseCreated.sshTunnelCommand} label="SSH Reverse Tunnel" onCopied={onAnnounce} />
                          <CopySnippet value={hermesLeaseCreated.tailscaleServeCommand} label="Tailscale Serve" onCopied={onAnnounce} />
                          {hermesLeaseCreated.remoteMcpJsonSnippet && <CopySnippet value={hermesLeaseCreated.remoteMcpJsonSnippet} label="Remote MCP JSON (Any Agent)" onCopied={onAnnounce} />}
                          <CopySnippet value={hermesLeaseCreated.remoteHermesYamlSnippet} label="Remote YAML" onCopied={onAnnounce} />
                        </div>
                      )}
                      {(hermesRemote?.activeLeases ?? []).map((l) => (
                        <div key={l.id} className="flex items-center justify-between gap-2 text-[11.5px] text-sec">
                          <span className="font-mono-cloak">{l.label} · {l.tokenPrefix}… · {l.remainingMinutes}m left · {l.callCount} calls{l.secretsRedactedCount > 0 ? ` · ${l.secretsRedactedCount} scrubbed` : ""}</span>
                          <button type="button" className="cloak-btn-secondary" onClick={() => void miscOp.run("hermes-revoke", async () => { await cloakIpc.revokeHermesRemoteMcpLease(l.id); if (hermesLeaseCreated?.lease.id === l.id) setHermesLeaseCreated(null); await refreshHermes(); onAnnounce("Revoked Remote MCP token"); })}>Revoke</button>
                        </div>
                      ))}
                    </div>
                  )}
                </div>
              </div>
            </Disclosure>
          </SectionCard>

          <SectionCard headingId="card-firewall-heading" title="Cloak Firewall" className="p-5 space-y-4" actions={state.firewallLevel === "custom" ? (<><StatusPill tone="amber" icon={<SlidersHorizontal aria-hidden="true" className="h-3 w-3" />}>Custom</StatusPill><button type="button" onClick={() => void onApplyPreset("standard")} className="cloak-btn-secondary">Reset</button></>) : undefined}>
            {state.spendSnapshot.corruptLedgerReason && (
              <AlertBanner tone="warn" role="alert" title="Spending blocked">
                <p className="text-sec [overflow-wrap:anywhere]">Cloak could not verify your spending history ({state.spendSnapshot.corruptLedgerReason}).{state.spendSnapshot.quarantinedFile && ` The unreadable file was kept as ${state.spendSnapshot.quarantinedFile}.`} Paid cloud requests stay blocked until you reset the ledger.</p>
                <div className="flex flex-wrap gap-2 pt-1.5">{state.spendSnapshot.quarantinedFile && <button type="button" onClick={() => void cloakIpc.revealLedgerBackup().catch((e) => onAnnounce(String(e)))} className="cloak-btn-secondary">Reveal Backup</button>}<button type="button" onClick={() => setConfirmReset(true)} className="cloak-btn-primary">Reset Ledger</button></div>
              </AlertBanner>
            )}
            <SegmentedControl<FirewallPreset> ariaLabel="Cloak Firewall level" value={activePreset} onChange={(next) => void onApplyPreset(next)} options={[{ value: "standard", label: "Standard" }, { value: "strict", label: "Strict" }, { value: "paranoid", label: "Paranoid" }]} />
            <p className="text-[12.5px] text-sec">{activePreset ? FIREWALL_PRESET_META[activePreset].summary : "Your own mix of rules. Pick a preset above, or change single rules below."}</p>
            {state.firewallCustomHighlights.length > 0 && <p className="text-[12px] font-medium text-warn [overflow-wrap:anywhere]">Customizations: {state.firewallCustomHighlights.join(" · ")}</p>}
            <CtrlRow bordered label={<span title="Rewrite + Rehydration: Rewrites emails, paths, wallets, Private words, and optional Smart Masking finds into temporary in-memory placeholders ([PATH_1], [PERSON_1]) before cloud upload, then rehydrates them locally in replies (never in tool-call arguments). Raw credentials (API keys, private keys, .env secrets) are caught pre-send and never rehydrated.">Private Data Mask</span>} desc={fw.blockSecrets || fw.maskEntities ? "On · Rewrites personal details into placeholders before cloud upload and rehydrates them locally in replies; catches raw credentials pre-send. Toggle off anytime." : "Off · Cloud prompts are sent directly without placeholder rewrite/rehydration or credential checks."}>
              <Switch label="Private Data Mask" checked={fw.blockSecrets || fw.maskEntities} onChange={(on) => void onUpdateRule({ blockSecrets: on, maskEntities: on })} />
            </CtrlRow>
            <CtrlRow id="private-words-input" label="Private words" desc="Names, companies or project names, separated by commas. Cloak replaces them with placeholders before anything leaves this PC." extra={activeProject?.privateTerms.trim() ? <p className="mt-1 text-[11.5px] text-ok [overflow-wrap:anywhere]">Active project “{activeProject.name}” adds extra private words automatically.</p> : undefined}>
              <input id="private-words-input" type="text" value={drafts.words} onChange={(e) => setDraft({ words: e.target.value })} onBlur={commitWords} onKeyDown={(e) => { if (e.key === "Enter") commitWords(); }} placeholder="e.g. Acme Labs, cedar-relay, alice.eth" className="cloak-input w-full sm:w-[290px]" />
            </CtrlRow>
            <CtrlRow bordered id="daily-cap-input" label="Daily spend cap" desc={<span className="tabular-nums">Today: {formatMicroUsd(state.spendSnapshot.spentTodayMicroUsd)}{state.spendPolicy.enabled ? ` / ${formatMicroUsd(state.spendPolicy.dailyLimitMicroUsd)}` : " · Cap paused"}</span>}>
              <div className="flex items-center gap-2.5">
                {state.spendPolicy.enabled && <div className="flex items-center gap-1.5"><span className="text-[13px] text-sec">$</span><input id="daily-cap-input" type="text" inputMode="decimal" value={drafts.daily} onChange={(e) => setDraft({ daily: e.target.value })} onBlur={() => void commitSpendCap("daily", drafts.daily)} onKeyDown={(e) => { if (e.key === "Enter") void commitSpendCap("daily", drafts.daily); }} aria-label="Daily spend cap in USD" className="cloak-input font-mono-cloak tabular-nums w-[118px]" /><span className="text-[12px] text-sec">/ day</span></div>}
                <Switch label="Enable daily spend cap" checked={state.spendPolicy.enabled} onChange={(enabled) => void onUpdateSpend({ enabled })} />
              </div>
            </CtrlRow>
            {spendErr && <p role="alert" className="text-[12px] text-warn">{spendErr}</p>}
            <Disclosure title="More limits & receipts" subtitle={`This month: ${formatMicroUsd(state.spendSnapshot.spentThisMonthMicroUsd)}`} open={disc.spend} onToggle={() => toggleDisc("spend")}>
              <div className="grid gap-3 sm:grid-cols-2">
                {([["monthly-cap-input", "Monthly cap (USD)", "monthly", "50.00"], ["per-call-cap-input", "Max per request (USD)", "perCall", "0.50"]] as const).map(([id, label, kind, ph]) => <div key={id} className="space-y-1"><label htmlFor={id} className="text-[12px] font-medium block">{label}</label><div className="flex items-center gap-1.5"><span className="text-sec">$</span><input id={id} type="text" inputMode="decimal" value={drafts[kind]} onChange={(e) => setDraft({ [kind]: e.target.value })} onBlur={() => void commitSpendCap(kind, drafts[kind])} placeholder={ph} className="cloak-input font-mono-cloak tabular-nums w-[110px]" /></div></div>)}
              </div>
              <div className="space-y-1.5">
                <span className="text-[12px] font-medium block">Allowed networks</span>
                <div className="flex flex-wrap gap-1.5">{PAYMENT_NETWORKS.map(([id, label, chain]) => { const on = state.spendPolicy.allowedNetworks.includes(id); return <button key={id} type="button" aria-pressed={on} title={chain} onClick={() => { const s = new Set(state.spendPolicy.allowedNetworks); on ? s.delete(id) : s.add(id); void onUpdateSpend({ allowedNetworks: [...s] }).catch((e) => setSpendErr(errText(e))); }} className={`rounded-full px-3 py-1 text-[12px] font-medium cursor-pointer transition-colors ${on ? "bg-cta text-cta-text" : "bg-card border border-strong text-sec"}`}>{label}</button>; })}</div>
              </div>
              {state.securityProfile !== "localOnly" && <CtrlRow label="Funds"><button type="button" onClick={onOpenFunds} className="cloak-btn-secondary">Cloud AI</button></CtrlRow>}
              {state.spendSnapshot.recentReceipts.length > 0 && (
                <div className="space-y-1.5 pt-1">
                  <CtrlRow label="Receipts"><button type="button" disabled={miscOp.isBusy("spend:clear")} onClick={() => runAppOp("spend:clear", cloakIpc.clearSpendReceipts, "Receipts cleared")} className="cloak-btn-secondary">Clear Receipts</button></CtrlRow>
                  <div className="divide-y divide-hairline rounded-[6px] border border-hairline bg-card">{state.spendSnapshot.recentReceipts.slice(0, receiptLimit).map((r) => (
                    <div key={r.id} className="flex items-center justify-between gap-3 px-3 py-2 text-[12px]"><div className="min-w-0 flex-1"><p className="font-medium truncate" title={r.service}>{r.service}</p><p className="text-[11px] text-muted [overflow-wrap:anywhere]">{r.railLabel ?? `${humanizeToken(r.network, {})} · ${r.asset}`} · {r.leavesThisPc}</p></div><div className="text-right shrink-0 tabular-nums"><p className="font-semibold">{r.usageDetailSummary ?? formatMicroUsd(r.actualChargeMicroUsd ?? r.authorizedMaxMicroUsd)}</p><p className={`text-[11px] ${r.status === "ambiguous" ? "text-warn" : r.status === "failed" ? "text-err" : "text-ok"}`} title={r.costSource ? `${r.status} · ${r.costSource}` : r.status}>{humanizeToken(r.status, RECEIPT_STATUS_LABELS)}{r.costSource ? ` · ${humanizeToken(r.costSource, COST_SOURCE_LABELS)}` : ""}</p></div></div>
                  ))}</div>
                  <ShowMoreFooter shown={receiptLimit} total={state.spendSnapshot.recentReceipts.length} onMore={() => setReceiptLimit((n) => n + 50)} />
                </div>
              )}
            </Disclosure>

            <Disclosure title="Customize firewall rules" open={disc.rules} onToggle={() => toggleDisc("rules")}>
              <div className="space-y-3">
                <ToggleRow title="Catch raw credentials (Private Data Mask)" description="Pauses a cloud request when Cloak detects an API key, private key, or recovery phrase. Raw credentials are never logged or rehydrated." checked={fw.blockSecrets} onChange={(blockSecrets) => void onUpdateRule({ blockSecrets })} />
                {fw.blockSecrets && <CtrlRow bordered label="Interactive alert banner" desc="Shows a brief floating banner (Block, Scrub & Send, or Reroute Local) when a credential is caught. Automatically blocks on timeout."><div className="flex shrink-0 items-center gap-2"><button type="button" onClick={() => void onPreviewTripwire()} className="cloak-btn-secondary">Preview Alert</button><Switch label="Interactive alert banner" checked={fw.tripwireHud} onChange={(tripwireHud) => void onUpdateRule({ tripwireHud })} /></div></CtrlRow>}
                <ToggleRow bordered title="Rewrite & rehydrate personal details" description="Outbound Rewrite replaces emails, wallet addresses, ENS names, user paths, IPs, and your Private words with placeholders ([PATH_1], [PERSON_1]); Inbound Rehydration restores them locally in replies (never in tool-call arguments)." checked={fw.maskEntities} onChange={(maskEntities) => void onUpdateRule({ maskEntities })} />
                {fw.maskEntities && (
                  <div className="border-t border-hairline pt-3 space-y-2.5">
                    <ToggleRow
                      title="Local personal-details detector"
                      description={
                        <span
                          title={`On-device neural NER transformer (NewmeanPII${
                            neural?.modelVersion ? ` v${neural.modelVersion}` : ""
                          }${neural?.buildInfo ? ` · ${neural.buildInfo}` : ""}, Apache-2.0).`}
                        >
                          {neuralOfflineLocked
                            ? "Unavailable while Offline Session is active — download the 12.1 MB model when online first."
                            : `Runs a small local model (${neural?.formattedSize ?? "12.1 MB"}) on this device to mask `
                              + "people, companies, phone numbers, street addresses, IDs, financial accounts, and dates of birth. "
                              + "Downloaded only when you choose."}
                        </span>
                      }
                      checked={Boolean(state.neuralPii)}
                      disabled={neuralAct.busy || (neuralOfflineLocked && !state.neuralPii)}
                      onChange={toggleNeural}
                    />
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <div className="flex flex-wrap items-center gap-2" title={neural?.buildInfo ? `NewmeanPII v${neural.modelVersion} · ${neural.buildInfo}` : undefined}>{neuralPill[0] !== "neutral" ? <StatusPill tone={neuralPill[0]}>{neuralPill[1]}</StatusPill> : <span className="text-[11.5px] text-muted">{neuralPill[1]}</span>}</div>
                      <div className="flex flex-wrap items-center gap-2">
                        {(!neural || neural.status.state === "notDownloaded" || neural.status.state === "failed") && (
                          <button
                            type="button"
                            disabled={neuralAct.busy || state.offlineSessionEnforced}
                            title={state.offlineSessionEnforced ? "End Offline Session to download the model." : undefined}
                            onClick={() =>
                              runNeuralModel(cloakIpc.downloadNeuralPiiModel, "Smart masking model downloaded and loaded")
                            }
                            className="cloak-btn-secondary"
                          >
                            {neural?.status.state === "failed"
                              ? "Try Again"
                              : `Download ${neural?.formattedSize ?? "12.1 MB"}`}
                          </button>
                        )}
                        {neural?.isInstalledOnDisk && <button type="button" disabled={neuralAct.busy} onClick={() => runNeuralModel(cloakIpc.removeNeuralPiiModel, "Removed Smart masking model")} className="cloak-btn-secondary">Remove</button>}
                      </div>
                    </div>
                    {(neuralAct.error || neural?.status.state === "failed") && <p role="alert" className="text-[12px] text-err">{neuralAct.error ?? (neural?.status.state === "failed" ? neural.status.message : "")}</p>}
                    {state.neuralPii && (
                      <SubtlePanel className="py-2.5">
                        <CtrlRow id="neural-pii-failure-policy" label="When personal-details detector is unavailable" desc={fw.neuralPiiFailurePolicyIsBlock ? "Block cloud requests until the model is ready (default)." : <span title="Falls back to regex checks and tags responses with X-Cloak-Privacy-Mode: degraded-regex-only.">Use basic secret check only and mark responses as degraded.</span>}>
                          <select id="neural-pii-failure-policy" value={fw.neuralPiiFailurePolicyIsBlock ? "block" : "degrade"} onChange={(e) => void onUpdateRule({ neuralPiiFailurePolicyIsBlock: e.target.value === "block" })} className="cloak-input"><option value="block">Block cloud requests</option><option value="degrade">Basic secret check only</option></select>
                        </CtrlRow>
                      </SubtlePanel>
                    )}
                  </div>
                )}
                <CtrlRow bordered id="rewrite-mode-select" label="Rewrite wording" desc={paranoidLocked ? "Locked to Review before sending while Paranoid Mode is on. Rewords prompts locally and requires pre-send review." : state.securityProfile === "anonCloud" ? <span title="Reduces stylometric fingerprints before sending.">Locked ON under zkAPI only. Rephrases prompts locally to hide writing-style details.</span> : "Rephrases prompts locally while preserving code, paths, URLs, and meaning."}><select id="rewrite-mode-select" value={fw.rewriteMode} disabled={paranoidLocked} onChange={(e) => void onUpdateRule({ rewriteMode: e.target.value as FirewallRewriteMode })} className="cloak-input"><option value="review">Review before sending</option><option value="automatic" disabled={paranoidLocked}>Automatic</option><option value="off" disabled={paranoidLocked || state.securityProfile === "anonCloud"}>Off</option></select></CtrlRow>
                {cloudRules.map((r) => <ToggleRow key={r.title} bordered {...r} />)}
                <ToggleRow bordered title="Clipboard Secret Guard" description="Watches locally for newly copied API keys or private keys (skipping password managers) and offers 1-click Scrub or Clear." checked={fw.clipboardSecretGuard} onChange={(clipboardSecretGuard) => void onUpdateRule({ clipboardSecretGuard })} />
                <CtrlRow bordered label="Restore names in replies" desc="Restores recognized placeholders in replies you see. Secret values and tool-call arguments are never restored."><span className="text-[11.5px] text-muted">{fw.maskEntities ? "On" : "Off"}</span></CtrlRow>
              </div>
            </Disclosure>
            <SecretFirewallDemoCard onAnnounce={onAnnounce} />
          </SectionCard>

          <SectionCard headingId="card-activity-heading" title="Activity" className="p-5 space-y-3.5" actions={(() => { const tracked = activity.reduce((a, e) => a + (activityCostKnown(e) ? e.costMicroUsd : 0), 0), hasUnpriced = activity.some((e) => !activityCostKnown(e)); return <p className="tabular-nums text-[12px] text-sec">24h: {plural(activity.length, "request", "requests")} · {formatInt(activity.reduce((a, e) => a + e.secretsBlocked, 0))} blocked · {formatInt(activity.reduce((a, e) => a + e.entitiesMasked, 0))} masked · {hasUnpriced ? (tracked > 0 ? `${formatMicroUsd(tracked)}+ · app spend in Receipts` : "App spend in Receipts") : formatMicroUsd(tracked)}</p>; })()}>
            {!activity.length ? <p className="text-[13px] text-sec">Nothing sent yet. Requests from apps and Chat show here, kept in memory only.</p> : (
              <>
                <div className="cloak-subtle divide-y divide-hairline">{activity.slice(0, activityLimit).map((e) => (
                  <button key={e.id} type="button" onClick={() => setInspecting(e)} className="flex w-full items-center justify-between gap-3 px-3.5 py-2.5 text-left cursor-pointer transition-colors hover:bg-hover">
                    <div className="min-w-0 flex-1 space-y-0.5"><div className="flex flex-wrap items-center gap-2"><span className="min-w-0 [overflow-wrap:anywhere] text-[13px] font-medium">{e.appName}</span>{e.status === "blocked" || e.status === "scrubbed" ? <StatusPill tone={e.status === "blocked" ? "red" : "amber"} icon={e.status === "blocked" ? <ShieldAlert aria-hidden="true" className="h-3 w-3" /> : <Activity aria-hidden="true" className="h-3 w-3" />}>{e.status === "blocked" ? "Blocked" : "Scrubbed"}</StatusPill> : <span className="text-[11.5px] text-muted">Allowed</span>}<span className="min-w-0 [overflow-wrap:anywhere] text-[11.5px] text-muted">{DOOR_ROUTE_META[e.route].shortLabel} · {e.model}</span>{(e.cachedPromptTokens ?? 0) > 0 && <span className="text-[11.5px] text-muted">{e.promptTokens ? `Cache ${Math.min(100, Math.round(((e.cachedPromptTokens ?? 0) * 100) / Math.max(e.promptTokens, e.cachedPromptTokens ?? 1)))}%` : `${e.cachedPromptTokens} cached`}</span>}</div><p className="truncate text-[12px] text-sec" title={e.summary}>{e.summary}</p></div>
                    <div className="shrink-0 text-right tabular-nums" title={!activityCostKnown(e) ? "Connected-app cost is tracked under Receipts" : undefined}><p className="text-[12.5px] font-semibold">{activityCostLabel(e)}</p><p className="text-[11px] text-muted">{formatRelativeTime(e.timestamp)}</p></div>
                  </button>
                ))}</div>
                <ShowMoreFooter shown={activityLimit} total={activity.length} onMore={() => setActivityLimit((n) => n + 50)} />
              </>
            )}
          </SectionCard>

          <Disclosure title="Advanced" open={disc.advanced} onToggle={() => toggleDisc("advanced")}>
            <div className="space-y-3">
              <CtrlRow id="door-port-input" label="Port" desc={portAct.error ? <span role="alert" className="text-err">{portAct.error}</span> : "Only apps on this PC can connect."}>
                <div className="flex items-center gap-1.5">
                  <input id="door-port-input" type="text" inputMode="numeric" value={drafts.port} onChange={(e) => { setDraft({ port: e.target.value }); portAct.clearError(); }} onKeyDown={(e) => { if (e.key === "Enter") void portAct.run(); }} placeholder="8742" aria-invalid={portAct.error !== null} className="cloak-input font-mono-cloak tabular-nums w-[82px] text-right" />
                  <button type="button" disabled={drafts.port.trim() === String(state.doorPort)} onClick={() => void portAct.run()} className="cloak-btn-secondary">Save</button>
                </div>
              </CtrlRow>
              <div className="grid gap-3 sm:grid-cols-2">{[["OpenAI Base URL", `http://127.0.0.1:${state.doorPort}/v1`], ["Claude Code URL", `http://127.0.0.1:${state.doorPort}`]].map(([l, v]) => <div key={l} className="space-y-1"><span className="text-[12px] font-medium block">{l}</span><CopySnippet value={v} label={l} onCopied={onAnnounce} /></div>)}</div>
              <div className="flex flex-wrap items-center justify-between gap-2 pt-1">
                <div className="flex flex-wrap items-center gap-2 text-[12.5px]">{state.door.state === "open" ? <><span className="text-[12px] font-medium text-ok" title={`127.0.0.1:${state.door.port}`}>Listening locally</span><CopyButton value={`http://127.0.0.1:${state.door.port}`} label="Copy URL" ariaLabel="Copy local proxy URL" announceMsg="Copied local proxy URL" onAnnounce={onAnnounce} className="cloak-btn-secondary py-0.5 px-2 text-[11.5px]" /></> : state.door.state === "closed" ? <span className="text-[12px] text-muted">Closed</span> : <StatusPill tone="red" icon={<AlertTriangle aria-hidden="true" className="h-3 w-3" />}>Can&apos;t open</StatusPill>}{doorCheck && <span className="tabular-nums text-[12px] text-sec">{doorCheck.summary}</span>}</div>
                <button type="button" disabled={miscOp.isBusy("door")} className="cloak-btn-secondary inline-flex items-center gap-1.5" onClick={() => void miscOp.run("door", async () => { const c = await cloakIpc.testDoorConnection(); setDoorCheck(c); onAnnounce(c.summary); })}><RefreshCw aria-hidden="true" className={`h-3.5 w-3.5 ${miscOp.isBusy("door") ? "animate-spin" : ""}`} />{miscOp.isBusy("door") ? "Testing…" : "Test Connection"}</button>
              </div>
              {[["MCP Privacy Firewall", state.firewallLevel === "paranoid" ? "cloak mcp-proxy --read-only -- <mcp-server-command>" : "cloak mcp-proxy -- <mcp-server-command>", "MCP Privacy Firewall command"], ["Git Pre-Commit Check", "cloak scrub --install-hook", "Git Pre-Commit Check command"]].map(([t, v, l]) => <div key={t} className="space-y-1"><span className="text-[12px] font-medium block">{t}</span><CopySnippet value={v} label={l} onCopied={onAnnounce} /></div>)}
            </div>
          </Disclosure>
        </>
      )}

      <ConfirmModal open={confirmReset} title="Reset Ledger" confirmLabel="Reset & Resume" onClose={() => setConfirmReset(false)} body={`Receipts and spending totals start again from $0.00, and paid cloud requests resume.${state.spendSnapshot.quarantinedFile ? ` The unreadable file stays on this PC as ${state.spendSnapshot.quarantinedFile}.` : ""}`} onConfirm={() => { setConfirmReset(false); runAppOp("spend:reset", cloakIpc.resetSpendLedger, "Spending ledger reset"); }} />
      {connecting && <ConnectAppDialog port={state.doorPort} platform={connecting.wsl ? "linux" : state.platform} initialName={connecting.initialName} wsl={connecting.wsl} onCreated={async (n) => { await onRefreshAll(); onAnnounce(`Created a key for ${n}`); }} onAnnounce={onAnnounce} onClose={() => setConnecting(null)} />}
      {rulesApp && <AppRulesDialog key={rulesApp.id} app={rulesApp} state={state} onClose={() => setRulesAppId(null)} onSaved={async () => { await onRefreshAll(); onAnnounce(`Saved rules for ${rulesApp.name}`); }} />}
      <Modal open={Boolean(inspecting)} title="What Cloak sent" subtitle="Kept in memory only. Secrets are never included." onClose={() => setInspecting(null)}>
        {inspecting && (
          <div className="space-y-3.5 text-[13px]">
            <MetricStrip cols="grid-cols-2" items={[{ label: "Source app", value: inspecting.appName }, { label: "Route & model", value: `${DOOR_ROUTE_META[inspecting.route].label} · ${inspecting.model}` }, { label: "Destination", value: inspecting.destinationHost }, { label: "Cost", value: activityCostLabel(inspecting, true) }, { label: "Privacy", value: <span title={inspecting.privacyMode}>{formatPrivacyMode(inspecting.privacyMode)}</span> }, { label: "Signature", value: inspecting.signatureStatus ? <span title={inspecting.signatureStatus}>{humanizeToken(inspecting.signatureStatus, SIGNATURE_LABELS)}</span> : "Not applicable" }, ...((inspecting.promptTokens !== undefined || inspecting.cachedPromptTokens !== undefined) ? [{ label: "Prompt cache", value: `${(inspecting.cachedPromptTokens ?? 0).toLocaleString()} cached / ${(inspecting.promptTokens ?? 0).toLocaleString()} in` }] : [])]} />
            {inspecting.secretKinds.length > 0 && <div className="space-y-1"><span className="text-[12px] font-semibold">Secrets found</span><div className="flex flex-wrap gap-1.5">{inspecting.secretKinds.map((k) => <StatusPill key={k} tone="red">{k}</StatusPill>)}</div></div>}
            <div className="space-y-1"><span className="text-[12px] font-semibold">Redacted preview</span><pre className="font-mono-cloak max-h-64 overflow-auto whitespace-pre-wrap [overflow-wrap:anywhere] rounded-[8px] border border-hairline bg-input p-3 text-[12px]">{inspecting.redactedWirePreview}</pre></div>
            <div className="flex justify-end"><button type="button" onClick={() => setInspecting(null)} className="cloak-btn-primary">Close</button></div>
          </div>
        )}
      </Modal>
    </div>
  );
}

type Setup = "claudeCode" | "openCode" | "goose" | "openAI";
const SETUPS: Array<SegmentedOption<Setup>> = [{ value: "claudeCode", label: "Claude Code" }, { value: "openCode", label: "OpenCode" }, { value: "goose", label: "Goose" }, { value: "openAI", label: "OpenAI / Other" }];
const QUICK_NAMES = ["Claude Code", "Antigravity", "ChatGPT", "Pi", "OpenCode", "Goose"] as const;
function setupGuide(setup: Setup, baseUrl: string, key: string, platform: string) {
  const unix = platform === "linux" || platform === "macos", env = (k: string, v: string) => (unix ? `export ${k}="${v}"` : `$env:${k} = "${v}"`), sh = unix ? "Shell" : "PowerShell";
  return setup === "claudeCode" ? { title: sh, text: `${env("ANTHROPIC_BASE_URL", baseUrl)}\n${env("ANTHROPIC_API_KEY", key)}\n${env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1")}\nclaude`, note: "Starts Claude Code through Cloak, with its usage reports turned off." }
    : setup === "openCode" ? { title: "opencode.json", text: JSON.stringify({ provider: { cloak: { npm: "@ai-sdk/openai-compatible", name: "Cloak", options: { baseURL: `${baseUrl}/v1`, apiKey: key } } } }, null, 2), note: `Add to opencode.json, or to ${unix ? "~/.config/opencode/opencode.json" : "%USERPROFILE%\\.config\\opencode\\opencode.json"}, then pick the Cloak provider in OpenCode.` }
    : setup === "goose" ? { title: sh, text: `${env("GOOSE_PROVIDER", "openai")}\n${env("OPENAI_HOST", baseUrl)}\n${env("OPENAI_BASE_PATH", "v1/chat/completions")}\n${env("OPENAI_API_KEY", key)}\ngoose session`, note: "Starts Goose through Cloak. You can also enter these values in goose configure." }
    : { title: sh, text: `${env("OPENAI_BASE_URL", `${baseUrl}/v1`)}\n${env("OPENAI_API_KEY", key)}`, note: "Start the app from this window, or enter the same values in its settings. Works with Antigravity, ChatGPT, Pi, Grok Build, Hermes, Cline, Continue, Aider, Zed agents and OpenAI's libraries." };
}

function ConnectAppDialog({ port, platform, initialName = "", wsl = false, onCreated, onAnnounce, onClose }: { port: number; platform: string; initialName?: string; wsl?: boolean; onCreated: (n: string) => Promise<void>; onAnnounce: (m: string) => void; onClose: () => void }) {
  const [name, setName] = useState(initialName), [created, setCreated] = useState<CreatedAppResponse | null>(null), [setup, setSetup] = useState<Setup>("claudeCode");
  const nameRef = useRef<HTMLInputElement | null>(null), baseUrl = `http://127.0.0.1:${port}`, trimmed = name.trim();
  const act = useAsyncAction(async () => {
    const l = trimmed.toLowerCase(); setSetup(l.includes("opencode") || l.includes("open code") ? "openCode" : l.includes("goose") ? "goose" : l.includes("claude") ? "claudeCode" : "openAI");
    const res = await cloakIpc.createConnectedApp(trimmed); setCreated(res); await onCreated(res.app.name);
  }, () => nameRef.current?.focus());
  return (
    <Modal open title={created ? created.app.name : wsl ? "Set up WSL2 app" : "Connect app"} subtitle={wsl && !created ? "Creates an API key and a copyable Bash snippet to paste into your WSL2 terminal." : undefined} onClose={onClose} maxWidth="max-w-2xl">
      {created ? (
        <div className="space-y-4">
          {[["API Key", created.oneTimeApiKey, "API key", true], ["OpenAI Base URL", `${baseUrl}/v1`, "OpenAI Base URL", false]].map(([t, v, l, af]) => <div key={t as string} className="space-y-1"><span className="text-[12px] font-medium block">{t as string}</span><CopySnippet value={v as string} label={l as string} onCopied={onAnnounce} autoFocus={af as boolean} /></div>)}
          <div className="space-y-2.5"><SegmentedControl ariaLabel="Setup" options={SETUPS} value={setup} onChange={setSetup} /><div className="grid">{SETUPS.map((o) => { const g = setupGuide(o.value, baseUrl, created.oneTimeApiKey, platform); return <div key={o.value} className={`space-y-1.5 [grid-area:1/1] ${o.value === setup ? "" : "invisible"}`}><span className="text-[12px] font-semibold block">{g.title}</span><CopySnippet value={g.text} label={`${o.label} setup`} onCopied={onAnnounce} multiline /><p className="text-[11.5px] text-sec">{g.note}</p></div>; })}</div></div>
          <p className="text-[11.5px] text-sec">Copy the API key now: Cloak shows it only once. Later, press Rules… next to {created.app.name} to change where it runs or its spending limit.</p>
          <div className="flex justify-end"><button type="button" onClick={onClose} className="cloak-btn-primary">Done</button></div>
        </div>
      ) : (
        <form onSubmit={(e) => { e.preventDefault(); void act.run(); }} className="space-y-4">
          <div className="space-y-2">
            <label htmlFor="connect-app-name" className="text-[13px] font-medium block">Name</label>
            <input id="connect-app-name" ref={nameRef} type="text" maxLength={100} data-autofocus value={name} readOnly={act.busy} onChange={(e) => setName(e.target.value)} aria-invalid={act.error !== null} aria-describedby={act.error !== null ? "connect-app-problem" : undefined} className="cloak-input w-full" />
            <div role="group" aria-label="Quick names"><PresetChips options={QUICK_NAMES} selected={undefined} onSelect={setName} disabled={act.busy} /></div>
            {act.error !== null && <p id="connect-app-problem" role="alert" className="text-[12px] text-err">{act.error}</p>}
          </div>
          <ConfirmActionBar confirmLabel="Create Key" busyLabel="Creating…" busy={act.busy} disabled={!trimmed} submitType="submit" onCancel={onClose} />
        </form>
      )}
    </Modal>
  );
}

const limitValid = (raw: string) => raw.trim() === "" || parseUsdToMicro(raw) !== null;
const limitMicroUsd = (raw: string) => (raw.trim() === "" ? null : parseUsdToMicro(raw));
function AppRulesDialog({ app, state, onClose, onSaved }: { app: ConnectedAppDto; state: AppStateSnapshot; onClose: () => void; onSaved: () => Promise<void> }) {
  const ids = useId();
  const [d, setD] = useState(() => ({ localOnly: null as boolean | null, route: app.route, model: app.modelOverride ?? "", alts: new Set(app.allowedAlternatives), daily: app.dailyLimitMicroUsd !== null ? formatMicroUsdInput(app.dailyLimitMicroUsd) : "", monthly: app.monthlyLimitMicroUsd !== null ? formatMicroUsdInput(app.monthlyLimitMicroUsd) : "", perRequest: app.perRequestLimitMicroUsd !== null ? formatMicroUsdInput(app.perRequestLimitMicroUsd) : "", projectId: app.projectId ?? null, paused: app.paused }));
  const patch = (p: Partial<typeof d>) => setD((c) => ({ ...c, ...p })), allowedRoutes = ALL_ROUTES.filter((r) => routeAllowedInProfile(r, state.securityProfile)), primary = d.route ?? state.defaultRoute;
  const candidateAlts = allowedRoutes.filter((r) => r !== primary), limitsOk = limitValid(d.daily) && limitValid(d.monthly) && limitValid(d.perRequest);
  const saveAct = useAsyncAction(async () => {
    const rules: AppRulesDto = { localOnly: d.localOnly, route: d.route, modelOverride: d.model.trim(), allowedAlternatives: ALL_ROUTES.filter((r) => d.alts.has(r) && r !== primary), dailyLimitMicroUsd: limitMicroUsd(d.daily), monthlyLimitMicroUsd: limitMicroUsd(d.monthly), perRequestLimitMicroUsd: limitMicroUsd(d.perRequest), projectId: d.projectId, paused: d.paused };
    await cloakIpc.setAppRules(app.id, rules); onClose(); await onSaved();
  });
  return (
    <Modal open title={app.name} subtitle="Rules for requests this app sends through Cloak." onClose={onClose} maxWidth="max-w-xl">
      <form className="space-y-4 pt-2" onSubmit={(e) => { e.preventDefault(); if (limitsOk) void saveAct.run(); }}>
        <section aria-labelledby={`${ids}-destination`} className="space-y-3">
          <h3 id={`${ids}-destination`} className="text-[13px] font-semibold">Destination</h3>
          <ToggleRow title="Use only the local model" checked={d.localOnly ?? app.localOnly} onChange={(localOnly) => patch({ localOnly })} />
          <CtrlRow id={`${ids}-route`} label="Run with"><select id={`${ids}-route`} value={d.route ?? ""} onChange={(e) => patch({ route: e.target.value === "" ? null : (e.target.value as DoorRoute) })} className="cloak-input w-full sm:w-[260px]"><option value="">Default for all apps ({DOOR_ROUTE_META[state.defaultRoute].shortLabel})</option>{d.route !== null && !allowedRoutes.includes(d.route) && <option value={d.route}>{DOOR_ROUTE_META[d.route].label} (blocked by Security Profile)</option>}{allowedRoutes.map((r) => <option key={r} value={r}>{DOOR_ROUTE_META[r].label}</option>)}</select></CtrlRow>
          <CtrlRow id={`${ids}-model`} label="Model override"><input id={`${ids}-model`} type="text" value={d.model} onChange={(e) => patch({ model: e.target.value })} placeholder="Auto (app’s choice or default)" spellCheck={false} autoComplete="off" className="cloak-input font-mono-cloak w-full sm:w-[260px]" /></CtrlRow>
          {state.projectProfiles.length > 0 && <CtrlRow id={`${ids}-project`} label="Project profile"><select id={`${ids}-project`} value={d.projectId ?? ""} onChange={(e) => patch({ projectId: e.target.value === "" ? null : e.target.value })} className="cloak-input w-full sm:w-[260px]"><option value="">Follow active project</option>{state.projectProfiles.map((p) => <option key={p.id} value={p.id}>{p.name}</option>)}</select></CtrlRow>}
          {candidateAlts.length > 0 && (
            <div role="group" aria-labelledby={`${ids}-alternatives`} className="space-y-1.5">
              <p id={`${ids}-alternatives`} className="text-[12.5px] font-medium">Allowed alternatives (optional)</p><p className="text-[11.5px] text-sec">Used only when the main choice can’t take a request before it is sent. Secret blocks and spending limits still apply.</p>
              <div className="flex flex-wrap gap-1.5">{candidateAlts.map((alt) => { const on = d.alts.has(alt); return <button key={alt} type="button" aria-pressed={on} onClick={() => { const n = new Set(d.alts); on ? n.delete(alt) : n.add(alt); patch({ alts: n }); }} className={`rounded-full px-3 py-1 text-[12px] font-medium cursor-pointer transition-colors ${on ? "bg-cta text-cta-text" : "bg-card border border-strong text-sec"}`}>{DOOR_ROUTE_META[alt].shortLabel}</button>; })}</div>
            </div>
          )}
        </section>
        <section aria-labelledby={`${ids}-limits`} className="space-y-3 border-t border-hairline pt-4">
          <h3 id={`${ids}-limits`} className="text-[13px] font-semibold">Spending Limits</h3>
          <div className="space-y-0.5 tabular-nums text-[12.5px] text-sec"><p>{spendLine("Today", app.spentTodayMicroUsd, limitMicroUsd(d.daily), app.reservedTodayMicroUsd)}</p><p>{spendLine("This month", app.spentThisMonthMicroUsd, limitMicroUsd(d.monthly), app.reservedThisMonthMicroUsd)}</p></div>
          {([["daily", "Daily limit (USD)"], ["monthly", "Monthly limit (USD)"], ["perRequest", "Per-request limit (USD)"]] as const).map(([k, label]) => <CtrlRow key={k} id={`${ids}-${k}`} label={label}><div className="flex items-center gap-1.5"><span className="text-sec">$</span><input id={`${ids}-${k}`} type="text" inputMode="decimal" value={d[k]} onChange={(e) => patch({ [k]: e.target.value })} placeholder="Inherit global" aria-invalid={!limitValid(d[k])} className={`cloak-input font-mono-cloak tabular-nums w-[156px] ${limitValid(d[k]) ? "" : "!border-err"}`} /></div></CtrlRow>)}
          <p className="text-[11.5px] text-sec">Applies to Venice, Boundless and zkAPI, which bill your wallet. Local runs are free; NEAR bills your NEAR API key.</p>
        </section>
        <section aria-labelledby={`${ids}-pause`} className="space-y-3 border-t border-hairline pt-4">
          <h3 id={`${ids}-pause`} className="text-[13px] font-semibold">Pause</h3>
          <ToggleRow title="Pause this app" description={`Blocks new and queued requests from ${app.name} without pausing other apps or Local Chat.`} checked={d.paused} onChange={(paused) => patch({ paused })} />
        </section>
        {saveAct.error && <p role="alert" className="text-[12px] text-err">{saveAct.error}</p>}
        <div className="border-t border-hairline pt-2"><ConfirmActionBar confirmLabel="Save Rules" busy={saveAct.busy} disabled={!limitsOk} submitType="submit" onCancel={onClose} /></div>
      </form>
    </Modal>
  );
}
