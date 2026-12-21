import { Activity, Component, lazy, Suspense, useCallback, useEffect, useRef, useState, type ComponentType, type ErrorInfo, type ReactNode } from "react";
import { Briefcase, Bug, Cable, ChevronLeft, Cloud, Crown, Laptop, Lock, MessageSquare, Moon, Settings, Sun, UsersRound, X } from "lucide-react";
import {
  SECURITY_PROFILE_META, liveActiveGrants, type ActivityEntryDto, type AppSettingsPatch, type AppStateSnapshot, type ConnectedAppDto,
  type ContextPermissionDecision, type DetectedCodingTool, type DiscoveredLocalServerDto, type DoorRoute,
  type FirewallPreset, type FirewallRulePatch, type PermissionGrant, type Phase3RuntimeStatusDto, type ProviderCredentialsStatusDto,
  type RagFolderDto, type SecurityProfile, type SpendPolicyPatch, type StopPart, type TripwireDecision,
} from "./types/cloak";
import { cloakIpc, isTauriRuntime } from "./lib/ipc";
import { errText } from "./lib/format";
import { useDedupedEvent, useLocalStorageState, useTauriEvent, useWindowKeydown, useWindowReady } from "./lib/hooks";
import { runPhase3DaemonOp } from "./lib/phase3Daemon";
import { platformLabel } from "./lib/platform";
import { CloakTileLogo } from "./components/BrandMark";
import type { AppsViewTab } from "./views/AppsFirewallView";
import type { ChatOpenRequest } from "./views/ChatView";
import { dispatchCommandWheelAction, type CommandWheelActionId } from "./lib/commandWheel";
import { useChatHistory } from "./lib/chatHistory";
import { ClipboardGuardToast } from "./components/ClipboardGuardToast";
import { NetworkLeakToast } from "./components/NetworkLeakToast";
import { AlertBanner, CopyButton } from "./components/primitives";
import { NetworkTrafficSigil } from "./components/NetworkTrafficSigil";
import { chatBlockedReason, shortcutFor, type ShortcutRoute } from "./lib/shortcuts";
import {
  OPERATIONAL_SPHERES, SETTINGS_SPHERE_META, resolveScreenRoute, sphereFullTitle, type CloakSphere,
  type CloudProviderTab, type LocalPage, type LocalWorkTab, type RegentsSlug, type ReturnLink, type SettingsTab,
} from "./lib/navigation";

const named = <M, K extends keyof M>(load: () => Promise<M>, key: K) => lazy(() => load().then((m) => ({ default: m[key] as ComponentType<any> })));
const GeneralView = named(() => import("./views/GeneralView"), "GeneralView"), AppsFirewallView = named(() => import("./views/AppsFirewallView"), "AppsFirewallView");
const ChatView = named(() => import("./views/ChatView"), "ChatView"), LocalWorkspaceView = lazy(() => import("./views/LocalWorkspaceView"));
const PrivateCloudView = named(() => import("./views/PrivateCloudView"), "PrivateCloudView"), QuickBarWindow = named(() => import("./windows/QuickBarWindow"), "QuickBarWindow");
const TrayPanelWindow = named(() => import("./windows/TrayPanelWindow"), "TrayPanelWindow"), TripwireHudWindow = named(() => import("./windows/TripwireHudWindow"), "TripwireHudWindow");
const PermissionPromptHudWindow = named(() => import("./windows/PermissionPromptHudWindow"), "PermissionPromptHudWindow"), CommandWheelWindow = named(() => import("./windows/CommandWheelWindow"), "CommandWheelWindow");
const WelcomeTour = named(() => import("./components/WelcomeTour"), "WelcomeTour"), ShieldedWalletView = lazy(() => import("./views/ShieldedWalletView"));
const AgentsPanel = lazy(() => import("./components/AgentsPanel")), RegentsView = lazy(() => import("./views/RegentsView"));
const LocalWorkView = named(() => import("./views/LocalWorkView"), "LocalWorkView"), FeedbackBugReportModal = lazy(() => import("./components/FeedbackBugReportModal"));

type BrowserPreviewKind = null | "quickbar" | "tripwire" | "permission" | "commandwheel";
type ActiveOverlay =
  | null
  | { kind: "agents"; id?: string }
  | { kind: "preview"; preview: Exclude<BrowserPreviewKind, null> }
  | { kind: "tour" }
  | {
    kind: "bugReport";
    initialMessage?: string;
    reqId?: number;
  };
type ThemePref = "system" | "light" | "dark";
interface TabReqs {
  apps: { tab: AppsViewTab; seq: number } | null;
  local: { page: LocalPage; seq: number } | null;
  cloud: { tab: CloudProviderTab; seq: number } | null;
  localWork: { tab: LocalWorkTab; seq: number } | null;
  regents: { slug: RegentsSlug; seq: number } | null;
  settings: {
    tab: SettingsTab;
    focus?: string;
    seq: number;
  } | null;
}
const THEME_KEY = "sh.regents.cloak.theme", NARROW_MQ = "(max-width: 767px)";
const SPHERE_ICONS: Record<CloakSphere, typeof MessageSquare> = { chat: MessageSquare, local: Laptop, cloud: Cloud, apps: Cable, privateFunds: Lock, localWork: Briefcase, regents: Crown, settings: Settings };
const PROFILE_BADGE: Record<SecurityProfile, readonly [string, string]> = { localOnly: ["bg-ok", "Local"], anonCloud: ["bg-warn", "Anon"], privateCloud: ["bg-info", "All"] };
const parseTheme = (raw: string): ThemePref => (raw === "dark" || raw === "light" || raw === "system" ? raw : "system");
const matchesNarrow = () => typeof window !== "undefined" && Boolean(window.matchMedia?.(NARROW_MQ).matches);
const tauriWindowOp = (op: "close" | "minimize") => { if (isTauriRuntime()) void import("@tauri-apps/api/window").then((m) => m.getCurrentWindow()[op]()).catch(() => {}); };

class AppErrorBoundary extends Component<{ children: ReactNode }, { error: string | null }> {
  state: { error: string | null } = { error: null };
  static getDerivedStateFromError(error: Error) { return { error: error?.message || String(error) }; }
  componentDidCatch(error: Error, info: ErrorInfo) { console.error("Cloak UI error boundary caught:", error, info.componentStack); }
  render() {
    if (!this.state.error) return this.props.children;
    return <div role="alert" className="flex h-full w-full flex-col items-center justify-center gap-3 p-6 text-center bg-canvas text-ink"><CloakTileLogo size={36} /><h1 className="text-[16px] font-semibold">Something went wrong in Regents Cloak</h1><p className="max-w-md text-[12.5px] text-sec">{this.state.error}</p><button type="button" className="cloak-btn-primary" onClick={() => { this.setState({ error: null }); window.location.reload(); }}>Reload Cloak</button></div>;
  }
}

export function App() {
  const kind = typeof window !== "undefined" ? new URLSearchParams(window.location.search).get("window") : null;
  const Win = kind === "traypanel" || kind === "tray" ? TrayPanelWindow : kind === "quickbar" ? QuickBarWindow : kind === "tripwire" ? TripwireHudWindow : kind === "permission" ? PermissionPromptHudWindow : kind === "commandwheel" ? CommandWheelWindow : MainShell;
  return <AppErrorBoundary><Suspense fallback={null}><Win /></Suspense></AppErrorBoundary>;
}

const RailButton = ({ label, fullTitle, shortcutHint, tooltipExtra, icon: Icon, active, badgeCount = 0, badgeTone = "ok", onClick, onDoubleClick }: {
  label: string; fullTitle: string; shortcutHint: string; tooltipExtra?: string; icon: typeof SPHERE_ICONS[CloakSphere]; active: boolean; badgeCount?: number; badgeTone?: "ok" | "warn"; onClick: () => void; onDoubleClick?: () => void;
}) => (
  <button type="button" data-testid={Icon === Crown ? "cloak.rail.regents" : undefined} aria-label={fullTitle} aria-current={active ? "page" : undefined} title={`${fullTitle} (${shortcutHint})${tooltipExtra ?? ""}`} onClick={onClick} onDoubleClick={onDoubleClick}
    className={`group relative flex w-full flex-col items-center justify-center gap-0.5 rounded-[10px] py-[7px] px-1 border cursor-pointer active:scale-[0.95] ${active ? "bg-active border-strong text-ink shadow-[0_1px_2px_rgba(0,0,0,0.06)]" : "bg-transparent border-transparent text-sec hover:bg-hover hover:text-ink"}`}>
    <span aria-hidden="true" className={`absolute left-0 top-1/2 -translate-y-1/2 h-4 w-[2.5px] rounded-full bg-cta transition-[transform,opacity] duration-150 ease-[var(--ease-out)] cloak-reduce-no-transform ${active ? "scale-y-100 opacity-100" : "scale-y-0 opacity-0"}`} />
    <span className="relative inline-flex h-[22px] w-[26px] items-center justify-center"><Icon aria-hidden="true" className={`h-[17px] w-[17px] transition-transform duration-150 ease-[var(--ease-out)] cloak-reduce-no-transform group-hover:scale-[1.06] ${active ? "text-ink" : "text-sec group-hover:text-ink"}`} strokeWidth={active ? 2 : 1.75} />{badgeCount > 0 && <span aria-hidden="true" className={`absolute -top-1 -right-2 min-w-[14px] rounded-full px-1.5 text-[9px] font-bold leading-[14px] tabular-nums text-center text-cta-text ${badgeTone === "warn" ? "bg-warn" : "bg-ok"}`}>{badgeCount > 99 ? "99+" : badgeCount}</span>}</span>
    <span className={`max-w-full truncate text-[10px] leading-tight ${active ? "font-semibold text-ink" : "font-medium text-sec group-hover:text-ink"}`}>{label}</span>
  </button>
);

function MainShell() {
  const [isNarrowViewport, setIsNarrowViewport] = useState(matchesNarrow);
  const [sphere, setSphere] = useState<CloakSphere>("chat"), [returnLink, setReturnLink] = useState<ReturnLink | null>(null), [chatDrawerOpen, setChatDrawerOpen] = useState(() => !matchesNarrow());
  const sphereRef = useRef<CloakSphere>(sphere);
  sphereRef.current = sphere;
  const enteredChatOnClickRef = useRef(false);
  useEffect(() => {
    const mq = typeof window !== "undefined" ? window.matchMedia?.(NARROW_MQ) : null;
    if (!mq) return;
    const onChange = (e: MediaQueryListEvent) => { setIsNarrowViewport(e.matches); setChatDrawerOpen(!e.matches); };
    mq.addEventListener?.("change", onChange);
    return () => mq.removeEventListener?.("change", onChange);
  }, []);
  const [state, setState] = useState<AppStateSnapshot | null>(null), [tools, setTools] = useState<DetectedCodingTool[]>([]), [apps, setApps] = useState<ConnectedAppDto[]>([]), [grants, setGrants] = useState<PermissionGrant[]>([]), [activity, setActivity] = useState<ActivityEntryDto[]>([]);
  const [localServers, setLocalServers] = useState<DiscoveredLocalServerDto[]>([]), [ragFolders, setRagFolders] = useState<RagFolderDto[]>([]), [credentialsStatus, setCredentialsStatus] = useState<ProviderCredentialsStatusDto | null>(null), [phase3Status, setPhase3Status] = useState<Phase3RuntimeStatusDto | null>(null), [torBusy, setTorBusy] = useState(false), [unlockingCreds, setUnlockingCreds] = useState(false);
  const history = useChatHistory(), [theme, setTheme] = useLocalStorageState<ThemePref>(THEME_KEY, "system", parseTheme), [statusMessage, setStatusMessage] = useState(""), [loadError, setLoadError] = useState<string | null>(null);
  const [activeOverlay, setActiveOverlay] = useState<ActiveOverlay>(null), [checkUpdates, setCheckUpdates] = useState(false);
  const bugReportReqRef = useRef(0);
  const openBugReport = useCallback((initialMessage?: string) => {
    setActiveOverlay({ kind: "bugReport", initialMessage, reqId: ++bugReportReqRef.current });
  }, []);
  const preview: BrowserPreviewKind = activeOverlay?.kind === "preview" ? activeOverlay.preview : null;
  const tourOpen = activeOverlay?.kind === "tour", bugReportOpen = activeOverlay?.kind === "bugReport";
  const [trustProofsRequestSeq, setTrustProofsRequestSeq] = useState(0), [phonePairRequestSeq, setPhonePairRequestSeq] = useState(0), [chatRequest, setChatRequest] = useState<ChatOpenRequest | null>(null);
  const [tabReqs, setTabReqs] = useState<TabReqs>({ apps: null, local: null, cloud: null, localWork: null, regents: null, settings: null });
  const [privateFundsRail, setPrivateFundsRail] = useState<
    "evm" | "zcash" | "aztec" | "monerium" | "tacit" | "gnosisVpn" | null
  >(() => {
    if (!import.meta.env.DEV || typeof window === "undefined") return null;
    const param = new URLSearchParams(window.location.search).get("rail");
    return param === "zcash"
      || param === "aztec"
      || param === "monerium"
      || param === "tacit"
      || param === "gnosisVpn"
      ? param
      : null;
  });
  const selectPrivateFundsRail = (
    rail?: "evm" | "zcash" | "aztec" | "monerium" | "tacit" | "gnosisVpn",
  ) => {
    setPrivateFundsRail(document.hidden ? null : rail ?? null);
  };
  useEffect(() => {
    const clearHiddenSelection = () => {
      if (document.hidden) setPrivateFundsRail(null);
    };
    clearHiddenSelection();
    document.addEventListener("visibilitychange", clearHiddenSelection);
    return () => document.removeEventListener("visibilitychange", clearHiddenSelection);
  }, []);
  const [visitedRegents, setVisitedRegents] = useState(false);
  const inRegents = sphere === "regents", agentsOpen = activeOverlay?.kind === "agents";
  const openAgents = (id?: string) => setActiveOverlay({ kind: "agents", id });
  const mainRef = useRef<HTMLElement | null>(null), toastTimerRef = useRef<number | null>(null), toastRafRef = useRef<number | null>(null), cloakStarts = useRef<Promise<unknown>>(Promise.resolve());
  const tourOfferedRef = useRef(false), dedupeCompose = useDedupedEvent<string>(600), dedupeNewChat = useDedupedEvent<DoorRoute>(600);

  const navigateTo = useCallback((
    next: CloakSphere,
    opts?: {
      returnTo?: ReturnLink | null;
      localPage?: LocalPage;
      cloudTab?: CloudProviderTab;
      appsTab?: AppsViewTab;
      localWorkTab?: LocalWorkTab;
      regentsSlug?: RegentsSlug;
      settingsTab?: SettingsTab;
      settingsFocus?: string;
      ensureChatDrawer?: boolean;
    },
  ) => {
    const enteringChat = next === "chat" && sphereRef.current !== "chat";
    if ((enteringChat || (next === "chat" && opts?.ensureChatDrawer)) && !isNarrowViewport) setChatDrawerOpen(true);
    if (next === "regents") setVisitedRegents(true);
    if (next !== "privateFunds" || sphereRef.current === "privateFunds") setPrivateFundsRail(null);
    setSphere(next);
    setReturnLink(opts?.returnTo ?? null);
    if (opts && (opts.localPage || opts.cloudTab || opts.appsTab || opts.localWorkTab
      || opts.regentsSlug || opts.settingsTab || opts.settingsFocus)) {
      setTabReqs((p) => ({
        apps: opts.appsTab ? { tab: opts.appsTab, seq: (p.apps?.seq ?? 0) + 1 } : p.apps, local: opts.localPage ? { page: opts.localPage, seq: (p.local?.seq ?? 0) + 1 } : p.local,
        cloud: opts.cloudTab ? { tab: opts.cloudTab, seq: (p.cloud?.seq ?? 0) + 1 } : p.cloud, localWork: opts.localWorkTab ? { tab: opts.localWorkTab, seq: (p.localWork?.seq ?? 0) + 1 } : p.localWork,
        regents: opts.regentsSlug ? { slug: opts.regentsSlug, seq: (p.regents?.seq ?? 0) + 1 } : p.regents,
        settings: opts.settingsTab || opts.settingsFocus ? { tab: opts.settingsTab ?? "preferences", focus: opts.settingsFocus, seq: (p.settings?.seq ?? 0) + 1 } : p.settings,
      }));
    }
    if (!opts?.settingsFocus) mainRef.current?.scrollTo({ top: 0 });
  }, [isNarrowViewport]);
  const toggleChatDrawer = useCallback(() => { setChatDrawerOpen((prev) => !prev); }, []);
  const announce = useCallback((msg: string) => {
    if (toastRafRef.current !== null) window.cancelAnimationFrame(toastRafRef.current);
    if (toastTimerRef.current !== null) window.clearTimeout(toastTimerRef.current);
    setStatusMessage("");
    toastRafRef.current = window.requestAnimationFrame(() => { toastRafRef.current = null; setStatusMessage(msg); toastTimerRef.current = window.setTimeout(() => { setStatusMessage(""); toastTimerRef.current = null; }, 3200); });
  }, []);
  useEffect(() => () => { if (toastRafRef.current !== null) window.cancelAnimationFrame(toastRafRef.current); if (toastTimerRef.current !== null) window.clearTimeout(toastTimerRef.current); }, []);

  const refreshLocalServers = useCallback(async () => { const f = await cloakIpc.discoverLocalServers(); setLocalServers(f); return f; }, []);
  const refreshRagFolders = useCallback(async () => { const f = await cloakIpc.listRagFolders(); setRagFolders(f); return f; }, []);
  const refreshGrants = useCallback(() => { void cloakIpc.listPermissionGrants().then(setGrants, () => {}); }, []);
  const hydrateApps = useCallback(async () => { const [d, c, g, r] = await Promise.all([cloakIpc.detectCodingTools().catch(() => null), cloakIpc.listConnectedApps().catch(() => null), cloakIpc.listPermissionGrants().catch(() => null), cloakIpc.listRecentActivity().catch(() => null)]); if (d) setTools(d); if (c) setApps(c); if (g) setGrants(g); if (r) setActivity(r); }, []);
  const hydrateSecondary = useCallback(async (isActive: () => boolean = () => true) => {
    const [creds, p3, folders, connected, permGrants] = await Promise.all([cloakIpc.getProviderCredentialsStatus().catch(() => null), cloakIpc.getPhase3RuntimeStatus().catch(() => null), cloakIpc.listRagFolders().catch(() => null), cloakIpc.listConnectedApps().catch(() => null), cloakIpc.listPermissionGrants().catch(() => null)]);
    if (!isActive()) return;
    if (creds) setCredentialsStatus(creds); if (p3) setPhase3Status(p3); if (folders) setRagFolders(folders); if (connected) setApps(connected); if (permGrants) setGrants(permGrants);
  }, []);
  const refreshAll = useCallback(async () => { try { const [snap] = await Promise.all([cloakIpc.getAppState(), hydrateSecondary(), hydrateApps()]); setLoadError(null); setState(snap); } catch (err) { setLoadError(errText(err)); } }, [hydrateSecondary, hydrateApps]);

  useEffect(() => {
    if (!state || state.welcomed || tourOfferedRef.current) return;
    tourOfferedRef.current = true;
    setActiveOverlay({ kind: "tour" });
    void cloakIpc.updateSettings({ welcomed: true }).then(setState, (err) => announce(String(err)));
  }, [state, announce]);
  useEffect(() => {
    let active = true;
    cloakIpc.getAppState().then((snap) => { if (!active) return; setLoadError(null); setState(snap); window.setTimeout(() => { if (active) void hydrateSecondary(() => active); }, 0); }, (err) => { if (active) setLoadError(errText(err)); });
    return () => { active = false; };
  }, [hydrateSecondary]);

  const onListenerReady = useWindowReady("main", 7, cloakIpc.windowReady);
  useTauriEvent(cloakIpc.onStateChanged, setState, onListenerReady);
  const prevCredsLockedRef = useRef<boolean | undefined>(undefined);
  useEffect(() => {
    const locked = Boolean(state?.credentialsLocked);
    if (prevCredsLockedRef.current === true && !locked) {
      void cloakIpc.getProviderCredentialsStatus().then(setCredentialsStatus, () => {});
    }
    prevCredsLockedRef.current = locked;
  }, [state?.credentialsLocked]);
  useTauriEvent(cloakIpc.onAppsChanged, () => { cloakIpc.listConnectedApps().then(setApps, () => {}); cloakIpc.listPermissionGrants().then(setGrants, () => {}); cloakIpc.detectCodingTools().then(setTools, () => {}); }, onListenerReady);
  useTauriEvent(cloakIpc.onActivityChanged, () => { cloakIpc.listRecentActivity().then(setActivity, () => {}); }, onListenerReady);
  useEffect(() => { if (sphere === "apps") void hydrateApps(); else if (sphere === "local") void refreshLocalServers().catch(() => {}); }, [sphere, hydrateApps, refreshLocalServers]);
  useEffect(() => { if (tourOpen) { void hydrateApps(); void refreshLocalServers().catch(() => {}); } }, [tourOpen, hydrateApps, refreshLocalServers]);
  const openResolvedScreen = useCallback((screen: string) => {
    const dest = resolveScreenRoute(screen);
    if (!dest) return;
    if (dest.openTour) { setActiveOverlay({ kind: "tour" }); return; }
    navigateTo(dest.sphere, {
      localPage: dest.localPage, cloudTab: dest.cloudTab, appsTab: dest.appsTab,
      localWorkTab: dest.localWorkTab, regentsSlug: dest.regentsSlug, settingsTab: dest.settingsTab,
    });
    if (dest.checkUpdates) setCheckUpdates(true);
    if (dest.openTrustProofs) setTrustProofsRequestSeq((n) => n + 1);
  }, [navigateTo]);
  useTauriEvent(cloakIpc.onChatCompose, (text) => {
    if (dedupeCompose(text)) { setChatRequest({ kind: "compose", text }); navigateTo("chat"); }
  }, onListenerReady);
  useTauriEvent(cloakIpc.onChatNew, (route) => {
    if (dedupeNewChat(route)) { setChatRequest({ kind: "new", route }); navigateTo("chat"); }
  }, onListenerReady);
  useTauriEvent(cloakIpc.onTorChanged, () => { cloakIpc.getPhase3RuntimeStatus().then(setPhase3Status, () => {}); cloakIpc.getProviderCredentialsStatus().then(setCredentialsStatus, () => {}); }, onListenerReady);
  useTauriEvent(cloakIpc.onOpenScreen, openResolvedScreen, onListenerReady);
  useEffect(() => {
    const root = document.documentElement;
    root.dataset.themePref = theme;
    if (theme !== "system") { root.dataset.theme = theme; return; }
    const mq = window.matchMedia?.("(prefers-color-scheme: dark)");
    const apply = () => { root.dataset.theme = mq?.matches ? "dark" : "light"; };
    apply();
    mq?.addEventListener?.("change", apply);
    return () => mq?.removeEventListener?.("change", apply);
  }, [theme]);
  useEffect(() => { document.title = `${sphere === "privateFunds" ? "Cloak Private Funds" : sphereFullTitle(sphere)} · Regents Cloak`; }, [sphere]);

  const runState = async (fn: () => Promise<AppStateSnapshot>, msg?: string) => { try { setState(await fn()); if (msg) announce(msg); } catch (err) { announce(String(err)); } };
  const handleUpdateSettings = (patch: AppSettingsPatch, msg?: string) => runState(() => cloakIpc.updateSettings(patch), msg);
  const handleSelectProfile = (profile: SecurityProfile) => runState(() => cloakIpc.setSecurityProfile(profile), `Allowed connections set to ${SECURITY_PROFILE_META[profile].title}`);
  const handleToggleParanoidMode = (enabled: boolean) => runState(() => cloakIpc.setParanoidMode(enabled), enabled ? "Paranoid Mode enabled — Anonymous Cloud (Tor), Cover Traffic, and Prompt Rewriting locked on" : "Paranoid Mode disabled — previous connection settings restored");
  const handleUpdateRule = async (patch: FirewallRulePatch) => { await runState(() => cloakIpc.updateFirewallRule(patch)); if (patch.tokenTor !== undefined) cloakIpc.getProviderCredentialsStatus().then(setCredentialsStatus, () => {}); };
  const runOrPreview = async (ipcFn: () => Promise<unknown>, kind: Exclude<BrowserPreviewKind, null>, toggle = false) => {
    if (isTauriRuntime()) { try { await ipcFn(); } catch (err) { announce(String(err)); } }
    else setActiveOverlay((cur) => (toggle && cur?.kind === "preview" && cur.preview === kind ? null : { kind: "preview", preview: kind }));
  };
  const handleOpenQuickBar = () => runOrPreview(() => cloakIpc.toggleQuickBar(), "quickbar", true);
  const handlePreviewTripwire = () => runOrPreview(() => cloakIpc.previewTripwireHud(), "tripwire");
  const handlePreviewPermissionHud = () => runOrPreview(() => cloakIpc.previewPermissionHud(), "permission");
  const handleTripwireResolved = useCallback((d: TripwireDecision) => { setActiveOverlay(null); announce(`Tripwire decision: ${d}`); }, [announce]);
  const handlePermissionResolved = useCallback((d: ContextPermissionDecision) => { setActiveOverlay(null); announce(d.allowed ? `Permission allowed (${d.duration ?? "once"})` : "Permission denied"); }, [announce]);
  const openChat = (route: ShortcutRoute | null) => { setChatRequest({ kind: "new", route }); navigateTo("chat", { ensureChatDrawer: true }); };
  const openCompose = (text: string, route?: DoorRoute, returnTo?: ReturnLink, source?: "taskmarket") => { setChatRequest({ kind: "compose", text, route, source }); navigateTo("chat", { ensureChatDrawer: true, returnTo }); };
  const goSettings = (from: CloakSphere, label = sphereFullTitle(from), settingsFocus = "settings-connections") => navigateTo("settings", { settingsTab: "preferences", settingsFocus, returnTo: { sphere: from, label } });
  const openPhonePairing = useCallback(() => { navigateTo("settings", { settingsTab: "preferences", settingsFocus: "settings-phone-companion", returnTo: { sphere, label: sphereFullTitle(sphere) } }); setPhonePairRequestSeq((n) => n + 1); }, [navigateTo, sphere]);

  const runDaemonOp = async (part: StopPart, action: "start" | "stop") => {
    const res = await runPhase3DaemonOp(part, action);
    if (res.status) setPhase3Status(res.status);
    announce(res.message);
  };
  const toggleDaemon = async (part: StopPart) => {
    if (part === "tor" && torBusy) return;
    const running = (part === "tor" ? phase3Status?.torState : phase3Status?.vmState) === "running";
    if (!running && state?.securityProfile === "localOnly") {
      return announce(`${part === "tor" ? "Tor" : "The Sealed VM"} needs Anonymous Cloud or Cloud allowed`);
    }
    if (part === "tor") setTorBusy(true);
    else if (!running) announce("Starting the Sealed VM…");
    try { await runDaemonOp(part, running ? "stop" : "start"); }
    finally { if (part === "tor") setTorBusy(false); }
  };
  const handleStartAgain = (part: StopPart) => runDaemonOp(part, "start");
  const handleRetryUnlockCredentials = async () => {
    if (unlockingCreds) return;
    setUnlockingCreds(true);
    try {
      setState(await cloakIpc.retryUnlockCredentials());
      cloakIpc.getProviderCredentialsStatus().then(setCredentialsStatus, () => {});
      announce("Saved wallets and API keys unlocked");
    } catch (err) {
      announce(errText(err));
    } finally {
      setUnlockingCreds(false);
    }
  };
  const handleStartCloak = (stop?: AbortSignal): Promise<void> => {
    const run = cloakStarts.current.then(async () => {
      let torStarted = false, vmStarted = false;
      try {
        let status = await cloakIpc.getPhase3RuntimeStatus();
        if (status.torState !== "running" && !stop?.aborted) { status = await cloakIpc.startTorDaemon(); torStarted = true; }
        if (status.vmState !== "running" && !stop?.aborted) { status = await cloakIpc.startZkapiVm(); vmStarted = true; }
        if (stop?.aborted) { if (vmStarted) status = await cloakIpc.stopZkapiVm(); if (torStarted) status = await cloakIpc.stopTorDaemon(); }
        setPhase3Status(status);
      } catch (err) { setPhase3Status(await cloakIpc.getPhase3RuntimeStatus()); throw err; }
    });
    cloakStarts.current = run.catch(() => undefined); return run;
  };

  const handleBrowserWheelAction = (actionId: CommandWheelActionId) => dispatchCommandWheelAction(
    actionId,
    { profile: state?.securityProfile ?? "privateCloud", appsPaused: state?.doorPaused ?? false,
      offline: state?.offlineSessionEnforced ?? false },
    {
      openScreen: openResolvedScreen, openQuickBar: handleOpenQuickBar, openNewChat: openChat,
      onCloudChatBlocked: () => announce(state?.offlineSessionEnforced
        ? "Cloud Chat is disabled while Offline Session is active" : "Cloud Chat is disabled in Local only"),
      setProfile: handleSelectProfile,
      togglePauseApps: (doorPaused) => handleUpdateSettings({ doorPaused }, doorPaused ? "Connected apps paused" : "Connected apps resumed"),
      scrubClipboard: () => cloakIpc.scrubClipboardSecrets().then((r) => announce(r.scrubbedCount > 0 ? `Scrubbed ${r.scrubbedCount} secret${r.scrubbedCount === 1 ? "" : "s"} from clipboard.` : "Clipboard clean — no secrets detected."), (err) => announce(String(err))),
    },
  );

  useWindowKeydown((e) => {
    if (e.altKey && e.shiftKey && !e.ctrlKey && !e.metaKey && e.code === "Space") { e.preventDefault(); void runOrPreview(() => cloakIpc.toggleCommandWheel(), "commandwheel", true); return; }
    if (e.key === "Escape" && !document.querySelector("dialog[open]") && activeOverlay) { e.preventDefault(); setActiveOverlay(null); return; }
    const sc = shortcutFor(e);
    if (!sc || !state) return;
    if (sc.kind === "close") {
      if (document.querySelector("dialog[open]")) return;
      e.preventDefault();
      if (activeOverlay) setActiveOverlay(null); else tauriWindowOp("close");
      return;
    }
    if (document.querySelector("dialog[open]") || (sc.kind === "newChat" && sc.route === null && sphere === "chat")) return;
    if (sc.kind === "minimize") { e.preventDefault(); tauriWindowOp("minimize"); return; }
    if (sc.kind === "find") {
      const target = document.querySelector<HTMLInputElement>('input[type="search"], input[placeholder*="Search" i]');
      if (target) { e.preventDefault(); target.focus(); target.select(); }
      return;
    }
    if (sc.kind === "back") {
      if (returnLink) { e.preventDefault(); navigateTo(returnLink.sphere, { localPage: returnLink.localPage, localWorkTab: returnLink.localWorkTab, cloudTab: returnLink.cloudTab, returnTo: null }); }
      else if (sphere === "cloud") { e.preventDefault(); navigateTo("cloud", { cloudTab: "wallets" }); }
      return;
    }
    e.preventDefault();
    if (sc.kind === "settings") navigateTo("settings", { settingsTab: "preferences" });
    else if (sc.kind === "sphere") navigateTo(sc.sphere);
    else if (sc.kind === "toggleChatDrawer") { if (sphere !== "chat") navigateTo("chat", { ensureChatDrawer: true }); else toggleChatDrawer(); }
    else if (sc.kind === "tour") setActiveOverlay({ kind: "tour" });
    else if (sc.kind === "sealedVm") void toggleDaemon("vm");
    else { const blocked = sc.route && chatBlockedReason(sc.route, state.securityProfile); if (blocked) announce(blocked); else openChat(sc.route); }
  });

  if (!state) return loadError ? <div role="alert" className="flex h-full flex-col items-center justify-center gap-3 p-6 text-center text-ink"><CloakTileLogo size={36} /><p className="text-[14px] font-semibold">Cloak couldn’t load its settings</p><p className="max-w-md text-[12.5px] text-sec">{loadError}</p><button type="button" className="cloak-btn-primary" onClick={() => { setLoadError(null); void refreshAll(); }}>Try again</button></div> : <div className="flex h-full items-center justify-center text-[13px] text-sec">Loading Regents Cloak…</div>;

  const [profileDotClass, profileShortLabel] = PROFILE_BADGE[state.securityProfile];
  const liveGrantCount = liveActiveGrants(grants, apps, state.doorPaused).length;
  const firewallLabel = state.firewallLevel.charAt(0).toUpperCase() + state.firewallLevel.slice(1);
  const statusTooltip = `Allowed connections: ${SECURITY_PROFILE_META[state.securityProfile].title} · ${state.doorPaused ? "Apps paused" : state.door.state === "open" ? `Apps ready (:${state.doorPort})` : "Apps stopped"} · Protection: ${firewallLabel}`;

  return (
    <div className="flex h-full w-full overflow-hidden bg-canvas">
      <a href="#main-content" className="skip-link">Skip to main content</a>
      <aside aria-label="Primary navigation" className="flex w-[72px] shrink-0 flex-col items-center justify-between overflow-y-auto px-1.5 py-3 select-none bg-mica border-e border-hairline">
        <div className="flex w-full flex-col items-center gap-3">
          <div className="flex flex-col items-center gap-0.5 pt-0.5" title={`Regents Cloak v0.11.0 · ${platformLabel(state.platform)}`}><CloakTileLogo size={26} /></div>
          <nav aria-label="Cloak sections" className="flex w-full flex-col gap-1">{OPERATIONAL_SPHERES.map((item) => <RailButton key={item.id} label={item.railLabel} fullTitle={item.fullTitle} shortcutHint={item.shortcutHint} tooltipExtra={item.id === "chat" ? " · Double-click to toggle threads" : undefined} icon={SPHERE_ICONS[item.id]} active={sphere === item.id} badgeCount={item.id === "apps" ? liveGrantCount : 0} badgeTone="ok" onClick={() => { if (item.id === "chat") { enteredChatOnClickRef.current = sphereRef.current !== "chat"; navigateTo("chat"); } else { enteredChatOnClickRef.current = false; navigateTo(item.id); } }} onDoubleClick={item.id === "chat" ? () => { if (enteredChatOnClickRef.current) { enteredChatOnClickRef.current = false; if (!isNarrowViewport) setChatDrawerOpen(true); } else { toggleChatDrawer(); } } : undefined} />)}</nav>
        </div>
        <div className="flex w-full flex-col items-center gap-2 pt-2">
          <button type="button" onClick={() => navigateTo("settings", { settingsTab: "preferences", settingsFocus: "settings-connections" })} aria-label={statusTooltip} title={statusTooltip} className="inline-flex items-center gap-1 rounded-full bg-subtle px-2 py-0.5 text-[9.5px] font-medium text-sec cursor-pointer transition-colors hover:bg-hover hover:text-ink"><span aria-hidden="true" className={`h-1.5 w-1.5 shrink-0 rounded-full ${profileDotClass}`} /><span>{profileShortLabel}</span></button>
          <button type="button" onClick={() => setTheme((p) => (p === "system" ? "dark" : p === "dark" ? "light" : "system"))} aria-label={`Appearance: ${theme}. Click to switch theme`} title={`Theme: ${theme}`} className="inline-flex h-7 w-7 items-center justify-center rounded-[7px] cursor-pointer transition-colors duration-150 text-sec hover:bg-hover hover:text-ink">{theme === "dark" ? <Moon aria-hidden="true" className="h-3.5 w-3.5" /> : <Sun aria-hidden="true" className="h-3.5 w-3.5" />}</button>
          <RailButton label={SETTINGS_SPHERE_META.railLabel} fullTitle={SETTINGS_SPHERE_META.fullTitle} shortcutHint={SETTINGS_SPHERE_META.shortcutHint} icon={SPHERE_ICONS.settings} active={sphere === "settings"} onClick={() => navigateTo("settings", { settingsTab: "preferences" })} />
        </div>
      </aside>

      <div className="flex min-w-0 flex-1 flex-col overflow-hidden">
        <header
          className={
            "flex min-h-[38px] min-w-0 shrink-0 items-center justify-between gap-2 sm:gap-3 "
            + "border-b border-hairline bg-mica/70 px-3 sm:px-4 py-1"
          }
        >
          <div className="flex min-w-0 items-center gap-2">
            {returnLink ? <><button type="button" title={`Return to ${returnLink.label}`} onClick={() => navigateTo(returnLink.sphere, { localPage: returnLink.localPage, localWorkTab: returnLink.localWorkTab, cloudTab: returnLink.cloudTab, returnTo: null })} className="cloak-btn-secondary inline-flex min-w-0 max-w-full items-center gap-1 py-0.5 text-[12px]"><ChevronLeft aria-hidden="true" className="h-3.5 w-3.5 shrink-0 rtl:rotate-180" /><span className="truncate">Return to {returnLink.label}</span></button><button type="button" onClick={() => setReturnLink(null)} aria-label="Dismiss return bar" className="inline-flex h-6 w-6 shrink-0 items-center justify-center rounded-[6px] text-muted hover:bg-hover hover:text-ink cursor-pointer"><X aria-hidden="true" className="h-3.5 w-3.5" /></button></>
              : <span className="truncate text-[12px] font-semibold text-sec">{sphere === "privateFunds" ? "Cloak Private Funds" : sphereFullTitle(sphere)}</span>}
          </div>
          <div className="flex min-w-0 shrink-0 items-center gap-1.5 sm:gap-2">
            <button
              type="button"
              data-testid="cloak.agents.open"
              onClick={() => openAgents()}
              aria-haspopup="dialog"
              aria-label={sphere === "apps" ? "Pair agent" : "Agents"}
              title="Pair an agent or check its status"
              className={
                (sphere === "apps" ? "cloak-btn-primary" : "cloak-btn-secondary")
                + " inline-flex shrink-0 items-center gap-1.5 px-2 sm:px-3"
              }
            >
              <UsersRound aria-hidden="true" size={15} />
              <span className="hidden min-[420px]:inline">
                {sphere === "apps" ? "Pair agent" : "Agents"}
              </span>
            </button>
            <NetworkTrafficSigil
              torRunning={phase3Status?.torState === "running"}
              torStarting={torBusy || phase3Status?.torState === "bootstrapping"}
              canStartTor={state.securityProfile !== "localOnly"}
              onToggleTor={() => void toggleDaemon("tor")}
              onOpenSecuritySettings={() => navigateTo("settings", { settingsTab: "preferences", settingsFocus: "settings-connections" })}
              onReportBug={openBugReport}
              onAnnounce={announce}
            /></div>
        </header>

        <main id="main-content" ref={mainRef} tabIndex={-1} className="min-w-0 flex-1 overflow-y-auto px-6 py-5">
          {state.configLoadError && (
            <AlertBanner tone="err" role="alert" className="mb-4" title="Settings file unreadable — running in Local PC only mode" actions={<>{state.quarantinedConfigPath && <CopyButton value={state.quarantinedConfigPath} label="Copy backup path" onAnnounce={announce} />}<button type="button" className="cloak-btn-primary" onClick={() => void runState(() => cloakIpc.acknowledgeCorruptConfig(), "Acknowledged unreadable settings")}>Acknowledge &amp; Resume</button></>}>
              <p className="text-sec">{state.configLoadError}{state.quarantinedConfigPath ? ` A backup copy was saved at ${state.quarantinedConfigPath}.` : ""}</p>
            </AlertBanner>
          )}
          {state.credentialsLocked && (
            <AlertBanner tone="warn" role="alert" className="mb-4" title="Saved wallets & API keys are locked" actions={<button type="button" disabled={unlockingCreds} className="cloak-btn-primary" onClick={() => void handleRetryUnlockCredentials()}>{unlockingCreds ? "Unlocking…" : "Retry Unlock"}</button>}>
              <p className="text-sec">Cloak kept your saved wallets and API keys untouched because it couldn’t unlock them yet. Unlock your system keyring, then retry.{state.credentialsLockedReason ? ` (${state.credentialsLockedReason})` : ""}</p>
            </AlertBanner>
          )}
          {(sphere === "settings" || sphere === "chat") && history.error && <p role="alert" className="mb-3 text-sm">{history.error}</p>}
          <Suspense fallback={<p role="status">Loading…</p>}>
            {sphere === "settings" && <GeneralView state={state} phase3Status={phase3Status} requestedTab={tabReqs.settings} saveChatHistory={history.saving} historyBusy={history.busy} onStateUpdated={setState} onPhase3StatusUpdated={setPhase3Status} onUpdateSettings={handleUpdateSettings} onUpdateRule={handleUpdateRule} onChangeSaveChatHistory={async (v: boolean) => { if (await history.change(v)) announce(v ? "New chat messages will be saved" : "Saved chat history deleted"); }} onSelectProfile={handleSelectProfile} onToggleParanoidMode={handleToggleParanoidMode} onOpenLocalModels={() => navigateTo("local", { localPage: "models", returnTo: { sphere: "settings", label: "Settings" } })} onSelectPreset={(preset: FirewallPreset) => runState(() => cloakIpc.applyFirewallPreset(preset), `Cloak Firewall set to ${preset}`)} onOpenAppsFirewall={() => navigateTo("apps", { appsTab: "apps", returnTo: { sphere: "settings", label: "Settings" } })} onOpenQuickBar={handleOpenQuickBar} onPreviewTripwire={handlePreviewTripwire} onRestoreDefaults={async () => { await runState(() => cloakIpc.restoreDefaults(), "Settings restored"); await refreshRagFolders(); }} onOpenTour={() => setActiveOverlay({ kind: "tour" })} onOpenFunds={() => navigateTo("cloud", { cloudTab: "wallets", returnTo: { sphere: "settings", label: "Settings" } })} onOpenPrivateFunds={(rail?: "evm" | "zcash") => { selectPrivateFundsRail(rail); navigateTo("privateFunds", { returnTo: { sphere: "settings", label: "Settings" } }); }} onAnnounce={announce} checkUpdates={checkUpdates} onUpdatesChecked={() => setCheckUpdates(false)} trustProofsRequestSeq={trustProofsRequestSeq} phonePairRequestSeq={phonePairRequestSeq} />}
            {sphere === "apps" && (
              <AppsFirewallView
                state={state}
                tools={tools}
                apps={apps}
                activity={activity}
                grants={grants}
                requestedTab={tabReqs.apps}
                onRefreshAll={refreshAll}
                onGrantsChanged={refreshGrants}
                onApplyPreset={(preset: FirewallPreset) =>
                  runState(() => cloakIpc.applyFirewallPreset(preset), `Cloak Firewall set to ${preset}`)
                }
                onUpdateRule={handleUpdateRule}
                onUpdateSpend={(patch: SpendPolicyPatch) => runState(() => cloakIpc.updateSpendPolicy(patch))}
                onSetPaused={(doorPaused: boolean) =>
                  handleUpdateSettings(
                    { doorPaused },
                    doorPaused ? "Connected apps paused" : "Connected apps resumed",
                  )
                }
                onSetDefaultRoute={(route: DoorRoute, smartAutoFailover?: boolean) =>
                  runState(() => cloakIpc.setDefaultRoute(route, smartAutoFailover))
                }
                onPreviewTripwire={handlePreviewTripwire}
                onPreviewPermissionHud={handlePreviewPermissionHud}
                onOpenFunds={() =>
                  navigateTo("cloud", {
                    cloudTab: "wallets",
                    returnTo: { sphere: "apps", label: "Connected Apps" },
                  })
                }
                onOpenTaskmarket={() =>
                  navigateTo("localWork", {
                    localWorkTab: "taskmarket",
                    returnTo: { sphere: "apps", label: "Agent Home" },
                  })
                }
                onOpenVisa={() =>
                  navigateTo("localWork", {
                    localWorkTab: "visa",
                    returnTo: { sphere: "apps", label: "Agent Home" },
                  })
                }
                phase3Status={phase3Status}
                onStartCloak={handleStartCloak}
                onAnnounce={announce}
              />
            )}
            {sphere === "local" && <LocalWorkspaceView state={state} localServers={localServers} folders={ragFolders} liveGrantCount={liveGrantCount} refreshServers={refreshLocalServers} refreshFolders={refreshRagFolders} requestedPage={tabReqs.local} onStateUpdated={setState} onUpdateSettings={handleUpdateSettings} onOpenInChat={openCompose} onOpenAppsTab={(tab: AppsViewTab) => navigateTo("apps", { appsTab: tab, returnTo: { sphere: "local", localPage: "overview", label: "Local" } })} onOpenLocalChat={() => openChat("local")} onAnnounce={announce} />}
            {sphere === "chat" && <ChatView history={history} state={state} localServers={localServers} ragFolders={ragFolders} credentialsStatus={credentialsStatus} phase3Status={phase3Status} drawerOpen={chatDrawerOpen} drawerOverlay={isNarrowViewport} onToggleDrawer={toggleChatDrawer} onRefreshState={refreshAll} onStateUpdated={setState} onRefreshLocalServers={refreshLocalServers} onUpdateRule={handleUpdateRule} onUpdateSettings={handleUpdateSettings} onToggleParanoidMode={handleToggleParanoidMode} onOpenGeneral={() => goSettings("chat", "Chat")} onOpenConnectedApps={() => navigateTo("apps", { appsTab: "apps", returnTo: { sphere: "chat", label: "Chat" } })} onOpenLiveTraffic={() => navigateTo("apps", { appsTab: "activity", returnTo: { sphere: "chat", label: "Chat" } })} onOpenLocalModels={() => navigateTo("local", { localPage: "models", returnTo: { sphere: "chat", label: "Chat" } })} onOpenPrivateCloud={(tab?: CloudProviderTab) => navigateTo("cloud", { cloudTab: tab ?? "wallets", returnTo: { sphere: "chat", label: "Chat" } })} onOpenPhonePairing={openPhonePairing} onStartAgain={handleStartAgain} onStartCloak={handleStartCloak} onAnnounce={announce} openRequest={chatRequest} onOpenRequestHandled={() => setChatRequest(null)} />}
            {sphere === "privateFunds" && (
              <ShieldedWalletView
                platform={state.platform}
                torRunning={phase3Status?.torState === "running"}
                secretBacking={state.secretBacking}
                termsAccepted={Boolean(state.anonFundsTermsAccepted)}
                termsAcceptedAt={state.anonFundsTermsAcceptedAt ?? null}
                rail={privateFundsRail}
                onSelectRail={selectPrivateFundsRail}
                onStateUpdated={setState}
                isVisible={sphere === "privateFunds"}
                securityProfile={state.securityProfile}
                offlineSessionEnforced={Boolean(state.offlineSessionEnforced)}
                onOpenPrivateCloud={() =>
                  navigateTo("cloud", {
                    cloudTab: "zkapi",
                    returnTo: { sphere: "privateFunds", label: "Private Funds" },
                  })
                }
                onStartTor={() => void handleStartAgain("tor")}
                onOpenGeneral={() => goSettings("privateFunds", "Private Funds")}
                onAnnounce={announce}
              />
            )}
            {sphere === "localWork" && <LocalWorkView state={state} phase3Status={phase3Status} requestedTab={tabReqs.localWork} chatAvailable={!history.busy} setTab={(localWorkTab: LocalWorkTab) => navigateTo("localWork", { localWorkTab })}
              onOpenGeneral={() => goSettings("localWork", "Local Work")} onOpenFunds={() => navigateTo("privateFunds", { returnTo: { sphere: "localWork", localWorkTab: tabReqs.localWork?.tab, label: "Local Work" } })}
              onOpenApps={() => navigateTo("apps", {
                appsTab: "apps", returnTo: { sphere: "localWork", localWorkTab: tabReqs.localWork?.tab, label: "Local Work" },
              })}
              onOpenModels={() => navigateTo("local", {
                localPage: "models", returnTo: { sphere: "localWork", localWorkTab: tabReqs.localWork?.tab, label: "Local Work" },
              })}
              onOpenCloud={() => navigateTo("cloud", {
                cloudTab: "wallets", returnTo: { sphere: "localWork", localWorkTab: tabReqs.localWork?.tab, label: "Local Work" },
              })}
              onOpenLocalModels={() => navigateTo("local", {
                localPage: "models",
                returnTo: {
                  sphere: "localWork",
                  localWorkTab: tabReqs.localWork?.tab ?? "taskmarket",
                  label: "Taskmarket",
                },
              })}
              onDisableOfflineSession={() => {
                void handleUpdateSettings(
                  { offlineSessionEnforced: false },
                  "Offline Session turned off",
                );
              }}
              onSwitchToCloudAllowed={() => { void handleSelectProfile("privateCloud"); }}
              onOpenInChat={(text: string, source?: "taskmarket") => {
                const workTab = tabReqs.localWork?.tab ?? (source === "taskmarket" ? "taskmarket" : undefined);
                const returnTo: ReturnLink | undefined = workTab === "arkhai"
                  ? { sphere: "localWork", localWorkTab: "arkhai", label: "Arkhai SCM" }
                  : workTab === "bio"
                    ? { sphere: "localWork", localWorkTab: "bio", label: "Bio & Molecule" }
                    : workTab === "yukon"
                      ? { sphere: "localWork", localWorkTab: "yukon", label: "Yukon" }
                      : workTab === "visa"
                        ? { sphere: "localWork", localWorkTab: "visa", label: "Visa" }
                        : workTab === "taskmarket" || source === "taskmarket"
                          ? { sphere: "localWork", localWorkTab: "taskmarket", label: "Taskmarket" }
                          : undefined;
                openCompose(text, "local", returnTo, source);
              }} onStartTor={() => { void handleStartAgain("tor"); }} onAnnounce={announce} />}
            {visitedRegents && <Activity mode={inRegents ? "visible" : "hidden"}>
              <RegentsView
                key={state.activeProjectId} state={state} torRunning={phase3Status?.torState === "running"}
                agentsOpen={agentsOpen} requestedSlug={tabReqs.regents} onOpenAgents={openAgents}
                onOpenModels={() => navigateTo("local", { localPage: "models", returnTo: { sphere: "regents", label: "Regents" } })}
                onOpenPhone={openPhonePairing} onAsk={(text) => openCompose(text, "local", { sphere: "regents", label: "Regents" })}
                onAnnounce={announce}
              />
            </Activity>}
            {sphere === "cloud" && <PrivateCloudView state={state} chats={history.chats} phase3Status={phase3Status} requestedTab={tabReqs.cloud} onStateUpdated={setState} onPhase3StatusUpdated={setPhase3Status} onCredentialsUpdated={setCredentialsStatus} onUpdateRule={handleUpdateRule} onSetVeniceAllTiers={(veniceAllTiers: boolean) => handleUpdateSettings({ veniceAllTiers })} onSetProofFreshness={(proofFreshness: AppSettingsPatch["proofFreshness"]) => handleUpdateSettings({ proofFreshness })} onSelectProfile={handleSelectProfile} onOpenGeneral={() => goSettings("cloud", "Cloud AI")} onOpenSecretsBroker={() => navigateTo("local", { localPage: "secretsBroker", returnTo: { sphere: "cloud", label: "Cloud AI" } })} onOpenPearlWorkspace={() => navigateTo("localWork", { localWorkTab: "pearl", returnTo: { sphere: "cloud", label: "Cloud AI" } })} onOpenChat={(chatId: string) => { history.select(chatId); navigateTo("chat"); }} onAnnounce={announce} />}
          </Suspense>
        </main>
      </div>

      {agentsOpen && <Suspense fallback={null}>
        <AgentsPanel state={state} torRunning={phase3Status?.torState === "running"} initialId={activeOverlay.id} key={state.activeProjectId} onClose={() => setActiveOverlay(null)} onStartTor={() => void handleStartAgain("tor")} onOpenConnections={() => navigateTo("settings", { settingsTab: "preferences", settingsFocus: "settings-connections", returnTo: { sphere, label: sphereFullTitle(sphere) } })} onOpenApps={(appsTab) => {
          setActiveOverlay(null);
          navigateTo("apps", { appsTab, returnTo: sphere === "apps" ? returnLink : { sphere, label: sphereFullTitle(sphere) } });
        }} />
      </Suspense>}

      <div className="fixed right-4 top-12 z-50 flex flex-col items-end gap-2.5 pointer-events-none">
        <NetworkLeakToast onReportBug={openBugReport} onAnnounce={announce} />
        <ClipboardGuardToast onAnnounce={announce} />
      </div>
      <div role="status" aria-live="polite" className="fixed bottom-14 end-4 z-50 max-w-[min(420px,calc(100vw-2rem))] pointer-events-none">{statusMessage && <div className="pointer-events-auto select-text rounded-[8px] bg-cta text-cta-text shadow-[var(--shadow-float)] px-3 py-1.5 text-[12px] font-medium [overflow-wrap:anywhere]">{statusMessage}</div>}</div>
      {tourOpen && <Suspense fallback={null}><WelcomeTour state={state} tools={tools} localServers={localServers} boundless={Boolean(credentialsStatus?.senderSidecarAvailable)} onSelectProfile={handleSelectProfile} onOpenLocalChat={() => { setActiveOverlay(null); openChat("local"); }} onOpenNearChat={() => { setActiveOverlay(null); openChat("near"); }} onOpen={(dest: CloakSphere) => { setActiveOverlay(null); navigateTo(dest); }} onOpenPhonePairing={() => { setActiveOverlay(null); openPhonePairing(); }} onOpenQuickBar={() => { setActiveOverlay(null); void handleOpenQuickBar(); }} onClose={() => setActiveOverlay(null)} /></Suspense>}
      {(preview === "quickbar" || preview === "commandwheel") && (
        <div
          className={`fixed inset-0 z-50 flex items-center justify-center p-4 ${preview === "quickbar" ? "bg-black/35" : "bg-black/20"}`}
          onMouseDown={(e) => { if (e.target === e.currentTarget) setActiveOverlay(null); }}
        >
          <div className={preview === "quickbar" ? "h-[420px] w-[640px] max-w-full" : "h-[504px] w-[504px] max-w-full"}>
            <Suspense fallback={null}>
              {preview === "quickbar"
                ? <QuickBarWindow onCloseBrowserPreview={() => setActiveOverlay(null)} />
                : <CommandWheelWindow onCloseBrowserPreview={() => setActiveOverlay(null)} onBrowserAction={handleBrowserWheelAction} />}
            </Suspense>
          </div>
        </div>
      )}
      {(preview === "tripwire" || preview === "permission") && <div className="fixed end-4 bottom-4 z-50 w-[440px] max-w-[calc(100vw-2rem)] max-h-[calc(100vh-2rem)]"><Suspense fallback={null}>{preview === "tripwire" ? <TripwireHudWindow onResolvedBrowserPreview={handleTripwireResolved} /> : <PermissionPromptHudWindow onResolvedBrowserPreview={handlePermissionResolved} />}</Suspense></div>}
      <button
        type="button"
        onClick={() => openBugReport()}
        aria-label="Feedback & Bug Report"
        title="Feedback & Bug Report"
        className={
          "cloak-icon-btn fixed end-4 bottom-4 z-40 inline-flex h-8 w-8 items-center justify-center "
          + "rounded-full border border-strong bg-card/95 text-sec shadow-[var(--shadow-float)] "
          + "backdrop-blur hover:border-ink/30 hover:text-ink cursor-pointer"
        }
      >
        <Bug aria-hidden="true" className="h-4 w-4" />
      </button>
      {bugReportOpen && (
        <Suspense fallback={null}>
          <FeedbackBugReportModal
            key={activeOverlay?.kind === "bugReport" ? (activeOverlay.reqId ?? 0) : 0}
            open={bugReportOpen}
            version="0.11.0"
            currentScreenLabel={sphereFullTitle(sphere)}
            initialMessage={activeOverlay?.kind === "bugReport" ? activeOverlay.initialMessage : undefined}
            onClose={() => setActiveOverlay(null)}
            onAnnounce={announce}
          />
        </Suspense>
      )}
    </div>
  );
}
export default App;
