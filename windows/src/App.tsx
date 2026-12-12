import { Component, lazy, Suspense, useCallback, useEffect, useEffectEvent, useRef, useState, type ComponentType, type ErrorInfo, type ReactNode } from "react";
import { Briefcase, Bug, Cable, ChevronLeft, Cloud, Laptop, Lock, MessageSquare, Moon, Settings, Sun, X } from "lucide-react";
import {
  SECURITY_PROFILE_META, liveActiveGrants, type ActivityEntryDto, type AppSettingsPatch, type AppStateSnapshot, type ConnectedAppDto,
  type ContextPermissionDecision, type DetectedCodingTool, type DiscoveredLocalServerDto, type DoorRoute,
  type FirewallPreset, type FirewallRulePatch, type PermissionGrant, type Phase3RuntimeStatusDto, type ProviderCredentialsStatusDto,
  type RagFolderDto, type SecurityProfile, type SpendPolicyPatch, type StopPart, type TripwireDecision,
} from "./types/cloak";
import { cloakIpc, isTauriRuntime } from "./lib/ipc";
import { errText } from "./lib/format";
import { useTauriEvent, useWindowReady } from "./lib/hooks";
import { platformLabel } from "./lib/platform";
import { CloakTileLogo } from "./components/BrandMark";
import type { AppsViewTab } from "./views/AppsFirewallView";
import type { ChatOpenRequest } from "./views/ChatView";
import type { CommandWheelActionId } from "./lib/commandWheel";
import { useChatHistory } from "./lib/chatHistory";
import { ClipboardGuardToast } from "./components/ClipboardGuardToast";
import { AlertBanner } from "./components/primitives";
import { NetworkTrafficSigil } from "./components/NetworkTrafficSigil";
import { chatBlockedReason, shortcutFor, type ShortcutRoute } from "./lib/shortcuts";
import { OPERATIONAL_SPHERES, SETTINGS_SPHERE_META, resolveScreenRoute, sphereFullTitle, type CloakSphere, type CloudProviderTab, type LocalPage, type LocalWorkTab, type ReturnLink, type SettingsTab } from "./lib/navigation";

const named = <M, K extends keyof M>(load: () => Promise<M>, key: K) => lazy(() => load().then((m) => ({ default: m[key] as ComponentType<any> })));
const GeneralView = named(() => import("./views/GeneralView"), "GeneralView"), AppsFirewallView = named(() => import("./views/AppsFirewallView"), "AppsFirewallView");
const ChatView = named(() => import("./views/ChatView"), "ChatView"), LocalWorkspaceView = lazy(() => import("./views/LocalWorkspaceView"));
const PrivateCloudView = named(() => import("./views/PrivateCloudView"), "PrivateCloudView"), QuickBarWindow = named(() => import("./windows/QuickBarWindow"), "QuickBarWindow");
const TrayPanelWindow = named(() => import("./windows/TrayPanelWindow"), "TrayPanelWindow"), TripwireHudWindow = named(() => import("./windows/TripwireHudWindow"), "TripwireHudWindow");
const PermissionPromptHudWindow = named(() => import("./windows/PermissionPromptHudWindow"), "PermissionPromptHudWindow"), CommandWheelWindow = named(() => import("./windows/CommandWheelWindow"), "CommandWheelWindow");
const WelcomeTour = named(() => import("./components/WelcomeTour"), "WelcomeTour"), ShieldedWalletView = lazy(() => import("./views/ShieldedWalletView"));
const LocalWorkView = named(() => import("./views/LocalWorkView"), "LocalWorkView"), FeedbackBugReportModal = lazy(() => import("./components/FeedbackBugReportModal"));

type BrowserPreviewKind = null | "quickbar" | "tripwire" | "permission" | "commandwheel";
type ActiveOverlay = null | { kind: "preview"; preview: Exclude<BrowserPreviewKind, null> } | { kind: "tour" } | { kind: "bugReport" };
type ThemePref = "system" | "light" | "dark";
interface TabReqs { apps: { tab: AppsViewTab; seq: number } | null; local: { page: LocalPage; seq: number } | null; cloud: { tab: CloudProviderTab; seq: number } | null; localWork: { tab: LocalWorkTab; seq: number } | null; settings: { tab: SettingsTab; seq: number } | null; }
const THEME_KEY = "sh.regents.cloak.theme";
const SPHERE_ICONS: Record<CloakSphere, typeof MessageSquare> = { chat: MessageSquare, local: Laptop, cloud: Cloud, apps: Cable, privateFunds: Lock, localWork: Briefcase, settings: Settings };
const readSavedTheme = (): ThemePref => { try { const r = window.localStorage.getItem(THEME_KEY); return r === "dark" || r === "light" || r === "system" ? r : "system"; } catch { return "system"; } };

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
  label: string; fullTitle: string; shortcutHint: string; tooltipExtra?: string; icon: typeof MessageSquare; active: boolean; badgeCount?: number; badgeTone?: "ok" | "warn"; onClick: () => void; onDoubleClick?: () => void;
}) => (
  <button type="button" aria-label={fullTitle} aria-current={active ? "page" : undefined} title={`${fullTitle} (${shortcutHint})${tooltipExtra ?? ""}`} onClick={onClick} onDoubleClick={onDoubleClick}
    className={`group relative flex w-full flex-col items-center justify-center gap-0.5 rounded-[10px] py-[7px] px-1 border cursor-pointer active:scale-[0.95] ${active ? "bg-active border-strong text-ink shadow-[0_1px_2px_rgba(0,0,0,0.06)]" : "bg-transparent border-transparent text-sec hover:bg-hover hover:text-ink"}`}>
    <span aria-hidden="true" className={`absolute left-0 top-1/2 -translate-y-1/2 h-4 w-[2.5px] rounded-full bg-cta transition-[transform,opacity] duration-150 ease-[var(--ease-out)] cloak-reduce-no-transform ${active ? "scale-y-100 opacity-100" : "scale-y-0 opacity-0"}`} />
    <span className="relative inline-flex h-[22px] w-[26px] items-center justify-center"><Icon aria-hidden="true" className={`h-[17px] w-[17px] transition-transform duration-150 ease-[var(--ease-out)] cloak-reduce-no-transform group-hover:scale-[1.06] ${active ? "text-ink" : "text-sec group-hover:text-ink"}`} strokeWidth={active ? 2 : 1.75} />{badgeCount > 0 && <span aria-hidden="true" className={`absolute -top-1 -right-2 min-w-[14px] rounded-full px-1.5 text-[9px] font-bold leading-[14px] tabular-nums text-center text-cta-text ${badgeTone === "warn" ? "bg-warn" : "bg-ok"}`}>{badgeCount > 99 ? "99+" : badgeCount}</span>}</span>
    <span className={`max-w-full truncate text-[10px] leading-tight ${active ? "font-semibold text-ink" : "font-medium text-sec group-hover:text-ink"}`}>{label}</span>
  </button>
);

function MainShell() {
  const [isNarrowViewport, setIsNarrowViewport] = useState(() => typeof window !== "undefined" && Boolean(window.matchMedia?.("(max-width: 767px)").matches));
  const [sphere, setSphere] = useState<CloakSphere>("chat"), [returnLink, setReturnLink] = useState<ReturnLink | null>(null), [chatDrawerOpen, setChatDrawerOpen] = useState(() => !(typeof window !== "undefined" && window.matchMedia?.("(max-width: 767px)").matches));
  const sphereRef = useRef<CloakSphere>(sphere);
  sphereRef.current = sphere;
  const enteredChatOnClickRef = useRef(false);
  useEffect(() => {
    const mq = typeof window !== "undefined" ? window.matchMedia?.("(max-width: 767px)") : null;
    if (!mq) return;
    const onChange = (e: MediaQueryListEvent) => { setIsNarrowViewport(e.matches); setChatDrawerOpen(!e.matches); };
    mq.addEventListener?.("change", onChange);
    return () => mq.removeEventListener?.("change", onChange);
  }, []);
  const [state, setState] = useState<AppStateSnapshot | null>(null), [tools, setTools] = useState<DetectedCodingTool[]>([]), [apps, setApps] = useState<ConnectedAppDto[]>([]), [grants, setGrants] = useState<PermissionGrant[]>([]), [activity, setActivity] = useState<ActivityEntryDto[]>([]);
  const [localServers, setLocalServers] = useState<DiscoveredLocalServerDto[]>([]), [ragFolders, setRagFolders] = useState<RagFolderDto[]>([]), [credentialsStatus, setCredentialsStatus] = useState<ProviderCredentialsStatusDto | null>(null), [phase3Status, setPhase3Status] = useState<Phase3RuntimeStatusDto | null>(null), [torBusy, setTorBusy] = useState(false);
  const history = useChatHistory(), [theme, setTheme] = useState<ThemePref>(readSavedTheme), [statusMessage, setStatusMessage] = useState(""), [loadError, setLoadError] = useState<string | null>(null);
  const [activeOverlay, setActiveOverlay] = useState<ActiveOverlay>(null), [checkUpdates, setCheckUpdates] = useState(false);
  const preview: BrowserPreviewKind = activeOverlay?.kind === "preview" ? activeOverlay.preview : null;
  const tourOpen = activeOverlay?.kind === "tour", bugReportOpen = activeOverlay?.kind === "bugReport";
  const [trustProofsRequestSeq, setTrustProofsRequestSeq] = useState(0), [phonePairRequestSeq, setPhonePairRequestSeq] = useState(0), [chatRequest, setChatRequest] = useState<ChatOpenRequest | null>(null);
  const [tabReqs, setTabReqs] = useState<TabReqs>({ apps: null, local: null, cloud: null, localWork: null, settings: null });
  const mainRef = useRef<HTMLElement | null>(null), toastTimerRef = useRef<number | null>(null), toastRafRef = useRef<number | null>(null), cloakStarts = useRef<Promise<unknown>>(Promise.resolve());
  const tourOfferedRef = useRef(false), lastComposeRef = useRef<{ text: string; at: number } | null>(null), lastNewChatRef = useRef<{ route: DoorRoute; at: number } | null>(null);

  const navigateTo = useCallback((next: CloakSphere, opts?: { returnTo?: ReturnLink | null; localPage?: LocalPage; cloudTab?: CloudProviderTab; appsTab?: AppsViewTab; localWorkTab?: LocalWorkTab; settingsTab?: SettingsTab; ensureChatDrawer?: boolean }) => {
    const enteringChat = next === "chat" && sphereRef.current !== "chat";
    if ((enteringChat || (next === "chat" && opts?.ensureChatDrawer)) && !isNarrowViewport) setChatDrawerOpen(true);
    setSphere(next); setReturnLink(opts?.returnTo ?? null);
    if (opts && (opts.localPage || opts.cloudTab || opts.appsTab || opts.localWorkTab || opts.settingsTab)) {
      setTabReqs((p) => ({
        apps: opts.appsTab ? { tab: opts.appsTab, seq: (p.apps?.seq ?? 0) + 1 } : p.apps, local: opts.localPage ? { page: opts.localPage, seq: (p.local?.seq ?? 0) + 1 } : p.local,
        cloud: opts.cloudTab ? { tab: opts.cloudTab, seq: (p.cloud?.seq ?? 0) + 1 } : p.cloud, localWork: opts.localWorkTab ? { tab: opts.localWorkTab, seq: (p.localWork?.seq ?? 0) + 1 } : p.localWork,
        settings: opts.settingsTab ? { tab: opts.settingsTab, seq: (p.settings?.seq ?? 0) + 1 } : p.settings,
      }));
    }
    mainRef.current?.scrollTo({ top: 0 });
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
  useTauriEvent(cloakIpc.onAppsChanged, () => { cloakIpc.listConnectedApps().then(setApps, () => {}); cloakIpc.listPermissionGrants().then(setGrants, () => {}); cloakIpc.detectCodingTools().then(setTools, () => {}); }, onListenerReady);
  useTauriEvent(cloakIpc.onActivityChanged, () => { cloakIpc.listRecentActivity().then(setActivity, () => {}); }, onListenerReady);
  useEffect(() => { if (sphere === "apps") void hydrateApps(); else if (sphere === "local") void refreshLocalServers().catch(() => {}); }, [sphere, hydrateApps, refreshLocalServers]);
  useEffect(() => { if (tourOpen) { void hydrateApps(); void refreshLocalServers().catch(() => {}); } }, [tourOpen, hydrateApps, refreshLocalServers]);
  useTauriEvent(cloakIpc.onChatCompose, (text) => {
    const now = performance.now(), prev = lastComposeRef.current;
    if (prev && prev.text === text && now - prev.at < 600) return;
    lastComposeRef.current = { text, at: now };
    setChatRequest({ kind: "compose", text }); navigateTo("chat");
  }, onListenerReady);
  useTauriEvent(cloakIpc.onChatNew, (route) => {
    const now = performance.now(), prev = lastNewChatRef.current;
    if (prev && prev.route === route && now - prev.at < 600) return;
    lastNewChatRef.current = { route, at: now };
    setChatRequest({ kind: "new", route }); navigateTo("chat");
  }, onListenerReady);
  useTauriEvent(cloakIpc.onTorChanged, () => { cloakIpc.getPhase3RuntimeStatus().then(setPhase3Status, () => {}); cloakIpc.getProviderCredentialsStatus().then(setCredentialsStatus, () => {}); }, onListenerReady);
  useTauriEvent(cloakIpc.onOpenScreen, (screen) => {
    const dest = resolveScreenRoute(screen); if (!dest) return;
    if (dest.openTour) { setActiveOverlay({ kind: "tour" }); return; }
    navigateTo(dest.sphere, { localPage: dest.localPage, cloudTab: dest.cloudTab, appsTab: dest.appsTab, localWorkTab: dest.localWorkTab, settingsTab: dest.settingsTab });
    if (dest.checkUpdates) setCheckUpdates(true); if (dest.openTrustProofs) setTrustProofsRequestSeq((n) => n + 1);
  }, onListenerReady);
  useEffect(() => {
    try { window.localStorage.setItem(THEME_KEY, theme); } catch { /* ignore */ }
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
  const openCompose = (text: string, route?: DoorRoute, returnTo?: ReturnLink) => { setChatRequest({ kind: "compose", text, ...(route ? { route } : {}) }); navigateTo("chat", { ensureChatDrawer: true, returnTo }); };
  const goSettings = (from: CloakSphere, label = sphereFullTitle(from)) => navigateTo("settings", { settingsTab: "preferences", returnTo: { sphere: from, label } });
  const openPhonePairing = useCallback(() => { navigateTo("settings", { settingsTab: "preferences", returnTo: { sphere, label: sphereFullTitle(sphere) } }); setPhonePairRequestSeq((n) => n + 1); }, [navigateTo, sphere]);

  const handleToggleTor = async () => {
    if (torBusy) return;
    const running = phase3Status?.torState === "running";
    if (!running && state?.securityProfile === "localOnly") return announce("Tor needs zkAPI only or Cloud allowed");
    setTorBusy(true);
    try { const next = running ? await cloakIpc.stopTorDaemon() : await cloakIpc.startTorDaemon(); setPhase3Status(next); announce(running ? "Tor stopped" : "Tor started"); }
    catch (err) { const r = await cloakIpc.getPhase3RuntimeStatus().catch(() => null); if (r) setPhase3Status(r); announce(r?.torStop ? r.torStop.title : errText(err)); }
    finally { setTorBusy(false); }
  };
  const handleToggleSealedVm = async () => {
    const running = phase3Status?.vmState === "running";
    if (!running && state?.securityProfile === "localOnly") return announce("The Sealed VM needs zkAPI only or Cloud allowed");
    if (!running) announce("Starting the Sealed VM…");
    try { setPhase3Status(running ? await cloakIpc.stopZkapiVm() : await cloakIpc.startZkapiVm()); announce(running ? "Sealed VM stopped" : "Sealed VM started"); } catch (err) { announce(String(err)); }
  };
  const handleStartAgain = async (part: StopPart) => {
    try { setPhase3Status(part === "tor" ? await cloakIpc.startTorDaemon() : await cloakIpc.startZkapiVm()); announce(part === "tor" ? "Tor started" : "Sealed VM started"); }
    catch (err) { const r = await cloakIpc.getPhase3RuntimeStatus(); setPhase3Status(r); const s = part === "tor" ? r.torStop : r.vmStop; announce(s ? s.title : String(err)); }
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

  const handleBrowserWheelAction = async (actionId: CommandWheelActionId) => {
    const profile = state?.securityProfile ?? "privateCloud", paused = state?.doorPaused ?? false;
    await ({
      quickBar: handleOpenQuickBar, newLocalChat: () => openChat("local"), voiceNote: () => navigateTo("local", { localPage: "voice" }),
      newCloudChat: () => { if (profile === "localOnly") { navigateTo("settings", { settingsTab: "preferences" }); announce("Cloud Chat is disabled in Local only"); } else openChat(profile === "anonCloud" ? "zkapi" : "near"); },
      profileLocalOnly: () => handleSelectProfile("localOnly"), profileAnonOnly: () => handleSelectProfile("anonCloud"), profileAllModes: () => handleSelectProfile("privateCloud"),
      togglePauseApps: () => handleUpdateSettings({ doorPaused: !paused }, !paused ? "Connected apps paused" : "Connected apps resumed"),
      scrubClipboard: async () => { try { const r = await cloakIpc.scrubClipboardSecrets(); announce(r.scrubbedCount > 0 ? `Scrubbed ${r.scrubbedCount} secret${r.scrubbedCount === 1 ? "" : "s"} from clipboard.` : "Clipboard clean — no secrets detected."); } catch (err) { announce(String(err)); } },
      testSecretBlock: async () => { try { await cloakIpc.runSecretFirewallDemo(); navigateTo("apps", { appsTab: "activity" }); announce("Test secret blocked locally."); } catch (err) { announce(String(err)); } },
      liveActivity: () => navigateTo("apps", { appsTab: "activity" }), trustProofs: () => { navigateTo("settings", { settingsTab: "status" }); setTrustProofsRequestSeq((n) => n + 1); },
      connectedApps: () => navigateTo("apps", { appsTab: "apps" }), cloudAndFunds: () => navigateTo("cloud", { cloudTab: "wallets" }), library: () => navigateTo("local", { localPage: "library" }), settings: () => navigateTo("settings", { settingsTab: "preferences" }),
    } as Record<CommandWheelActionId, () => void | Promise<void>>)[actionId]();
  };

  const onShortcut = useEffectEvent((e: KeyboardEvent) => {
    if (e.altKey && e.shiftKey && !e.ctrlKey && !e.metaKey && e.code === "Space") { e.preventDefault(); void runOrPreview(() => cloakIpc.toggleCommandWheel(), "commandwheel", true); return; }
    if (e.key === "Escape" && !document.querySelector("dialog[open]") && activeOverlay) {
      e.preventDefault(); setActiveOverlay(null); return;
    }
    const sc = shortcutFor(e);
    if (!sc || !state) return;
    if (sc.kind === "close") {
      if (document.querySelector("dialog[open]")) return;
      e.preventDefault();
      if (activeOverlay) { setActiveOverlay(null); return; }
      if (isTauriRuntime()) void import("@tauri-apps/api/window").then((m) => m.getCurrentWindow().close()).catch(() => {});
      return;
    }
    if (document.querySelector("dialog[open]") || (sc.kind === "newChat" && sc.route === null && sphere === "chat")) return;
    if (sc.kind === "minimize") {
      e.preventDefault();
      if (isTauriRuntime()) void import("@tauri-apps/api/window").then((m) => m.getCurrentWindow().minimize()).catch(() => {});
      return;
    }
    if (sc.kind === "find") {
      const target = document.querySelector<HTMLInputElement>('input[type="search"], input[placeholder*="Search" i]');
      if (target) { e.preventDefault(); target.focus(); target.select(); }
      return;
    }
    if (sc.kind === "back") {
      if (returnLink) { e.preventDefault(); navigateTo(returnLink.sphere, { localPage: returnLink.localPage, returnTo: null }); return; }
      if (sphere === "cloud") { e.preventDefault(); navigateTo("cloud", { cloudTab: "wallets" }); return; }
      return;
    }
    e.preventDefault();
    if (sc.kind === "settings") navigateTo("settings", { settingsTab: "preferences" });
    else if (sc.kind === "sphere") navigateTo(sc.sphere);
    else if (sc.kind === "toggleChatDrawer") { if (sphere !== "chat") { navigateTo("chat", { ensureChatDrawer: true }); } else { toggleChatDrawer(); } }
    else if (sc.kind === "tour") setActiveOverlay({ kind: "tour" });
    else if (sc.kind === "sealedVm") void handleToggleSealedVm();
    else { const blocked = sc.route && chatBlockedReason(sc.route, state.securityProfile); if (blocked) announce(blocked); else openChat(sc.route); }
  });
  useEffect(() => { const fn = (e: KeyboardEvent) => onShortcut(e); window.addEventListener("keydown", fn); return () => window.removeEventListener("keydown", fn); }, []);

  if (!state) return loadError ? <div role="alert" className="flex h-full flex-col items-center justify-center gap-3 p-6 text-center text-ink"><CloakTileLogo size={36} /><p className="text-[14px] font-semibold">Cloak couldn’t load its settings</p><p className="max-w-md text-[12.5px] text-sec">{loadError}</p><button type="button" className="cloak-btn-primary" onClick={() => { setLoadError(null); void refreshAll(); }}>Try again</button></div> : <div className="flex h-full items-center justify-center text-[13px] text-sec">Loading Regents Cloak…</div>;

  const profileDotClass = state.securityProfile === "localOnly" ? "bg-ok" : state.securityProfile === "anonCloud" ? "bg-warn" : "bg-info";
  const profileShortLabel = state.securityProfile === "localOnly" ? "Local" : state.securityProfile === "anonCloud" ? "Anon" : "All";
  const liveGrantCount = liveActiveGrants(grants, apps, state.doorPaused).length;
  const statusTooltip = `Security Profile: ${SECURITY_PROFILE_META[state.securityProfile].title} · ${state.doorPaused ? "Apps paused" : state.door.state === "open" ? `Apps ready (:${state.doorPort})` : "Apps stopped"} · Firewall: ${state.firewallLevel}`;

  return (
    <div className="flex h-full w-full overflow-hidden bg-canvas">
      <a href="#main-content" className="skip-link">Skip to main content</a>
      <aside aria-label="Primary navigation" className="flex w-[72px] shrink-0 flex-col items-center justify-between overflow-y-auto px-1.5 py-3 select-none bg-mica border-e border-hairline">
        <div className="flex w-full flex-col items-center gap-3">
          <div className="flex flex-col items-center gap-0.5 pt-0.5" title={`Regents Cloak v0.10.10 · ${platformLabel(state.platform)}`}><CloakTileLogo size={26} /></div>
          <nav aria-label="Cloak sections" className="flex w-full flex-col gap-1">{OPERATIONAL_SPHERES.map((item) => <RailButton key={item.id} label={item.railLabel} fullTitle={item.fullTitle} shortcutHint={item.shortcutHint} tooltipExtra={item.id === "chat" ? " · Double-click to toggle threads" : undefined} icon={SPHERE_ICONS[item.id]} active={sphere === item.id} badgeCount={item.id === "apps" ? liveGrantCount : 0} badgeTone="ok" onClick={() => { if (item.id === "chat") { enteredChatOnClickRef.current = sphereRef.current !== "chat"; navigateTo("chat"); } else { enteredChatOnClickRef.current = false; navigateTo(item.id); } }} onDoubleClick={item.id === "chat" ? () => { if (enteredChatOnClickRef.current) { enteredChatOnClickRef.current = false; if (!isNarrowViewport) setChatDrawerOpen(true); } else { toggleChatDrawer(); } } : undefined} />)}</nav>
        </div>
        <div className="flex w-full flex-col items-center gap-2 pt-2">
          <button type="button" onClick={() => navigateTo("settings", { settingsTab: "preferences" })} aria-label={statusTooltip} title={statusTooltip} className="inline-flex items-center gap-1 rounded-full bg-subtle px-2 py-0.5 text-[9.5px] font-medium text-sec cursor-pointer transition-colors hover:bg-hover hover:text-ink"><span aria-hidden="true" className={`h-1.5 w-1.5 shrink-0 rounded-full ${profileDotClass}`} /><span>{profileShortLabel}</span></button>
          <button type="button" onClick={() => setTheme((p) => (p === "system" ? "dark" : p === "dark" ? "light" : "system"))} aria-label={`Appearance: ${theme}. Click to switch theme`} title={`Theme: ${theme}`} className="inline-flex h-7 w-7 items-center justify-center rounded-[7px] cursor-pointer transition-colors duration-150 text-sec hover:bg-hover hover:text-ink">{theme === "dark" ? <Moon aria-hidden="true" className="h-3.5 w-3.5" /> : <Sun aria-hidden="true" className="h-3.5 w-3.5" />}</button>
          <RailButton label={SETTINGS_SPHERE_META.railLabel} fullTitle={SETTINGS_SPHERE_META.fullTitle} shortcutHint={SETTINGS_SPHERE_META.shortcutHint} icon={SPHERE_ICONS.settings} active={sphere === "settings"} onClick={() => navigateTo("settings", { settingsTab: "preferences" })} />
        </div>
      </aside>

      <div className="flex min-w-0 flex-1 flex-col overflow-hidden">
        <header className="flex min-h-[38px] shrink-0 items-center justify-between gap-3 border-b border-hairline bg-mica/70 px-4 py-1">
          <div className="flex min-w-0 items-center gap-2">
            {returnLink ? <><button type="button" title={`Return to ${returnLink.label}`} onClick={() => navigateTo(returnLink.sphere, { localPage: returnLink.localPage, returnTo: null })} className="cloak-btn-secondary inline-flex min-w-0 max-w-full items-center gap-1 py-0.5 text-[12px]"><ChevronLeft aria-hidden="true" className="h-3.5 w-3.5 shrink-0 rtl:rotate-180" /><span className="truncate">Return to {returnLink.label}</span></button><button type="button" onClick={() => setReturnLink(null)} aria-label="Dismiss return bar" className="inline-flex h-6 w-6 shrink-0 items-center justify-center rounded-[6px] text-muted hover:bg-hover hover:text-ink cursor-pointer"><X aria-hidden="true" className="h-3.5 w-3.5" /></button></>
              : <span className="truncate text-[12px] font-semibold text-sec">{sphere === "privateFunds" ? "Cloak Private Funds" : sphereFullTitle(sphere)}</span>}
          </div>
          <div className="flex shrink-0 items-center gap-2"><NetworkTrafficSigil torRunning={phase3Status?.torState === "running"} torStarting={torBusy || phase3Status?.torState === "bootstrapping"} canStartTor={state.securityProfile !== "localOnly"} onToggleTor={() => void handleToggleTor()} onOpenSecuritySettings={() => navigateTo("settings", { settingsTab: "preferences" })} onAnnounce={announce} /></div>
        </header>

        <main id="main-content" ref={mainRef} tabIndex={-1} className="min-w-0 flex-1 overflow-y-auto px-6 py-5">
          {state.configLoadError && (
            <AlertBanner tone="err" role="alert" className="mb-4" title="Settings file unreadable — running fail-closed (Local PC only)" actions={<button type="button" className="cloak-btn-primary" onClick={() => void runState(() => cloakIpc.acknowledgeCorruptConfig(), "Acknowledged unreadable settings")}>Acknowledge &amp; Resume</button>}>
              <p className="text-sec">{state.configLoadError}{state.quarantinedConfigPath ? ` Backup kept at ${state.quarantinedConfigPath}.` : ""}</p>
            </AlertBanner>
          )}
          {(sphere === "settings" || sphere === "chat") && history.error && <p role="alert" className="mb-3 text-sm">{history.error}</p>}
          <Suspense fallback={<p role="status">Loading…</p>}>
            {sphere === "settings" && <GeneralView state={state} phase3Status={phase3Status} requestedTab={tabReqs.settings} saveChatHistory={history.saving} historyBusy={history.busy} onStateUpdated={setState} onPhase3StatusUpdated={setPhase3Status} onUpdateSettings={handleUpdateSettings} onUpdateRule={handleUpdateRule} onChangeSaveChatHistory={async (v: boolean) => { if (await history.change(v)) announce(v ? "New chat messages will be saved" : "Saved chat history deleted"); }} onSelectProfile={handleSelectProfile} onSelectPreset={(preset: FirewallPreset) => runState(() => cloakIpc.applyFirewallPreset(preset), `Cloak Firewall set to ${preset}`)} onOpenAppsFirewall={() => navigateTo("apps", { appsTab: "apps", returnTo: { sphere: "settings", label: "Settings" } })} onOpenQuickBar={handleOpenQuickBar} onPreviewTripwire={handlePreviewTripwire} onRestoreDefaults={async () => { await runState(() => cloakIpc.restoreDefaults(), "Settings restored"); await refreshRagFolders(); }} onOpenTour={() => setActiveOverlay({ kind: "tour" })} onOpenFunds={() => navigateTo("cloud", { cloudTab: "wallets", returnTo: { sphere: "settings", label: "Settings" } })} onOpenPrivateFunds={() => navigateTo("privateFunds", { returnTo: { sphere: "settings", label: "Settings" } })} onAnnounce={announce} checkUpdates={checkUpdates} onUpdatesChecked={() => setCheckUpdates(false)} trustProofsRequestSeq={trustProofsRequestSeq} phonePairRequestSeq={phonePairRequestSeq} />}
            {sphere === "apps" && <AppsFirewallView state={state} tools={tools} apps={apps} activity={activity} grants={grants} requestedTab={tabReqs.apps} onRefreshAll={refreshAll} onGrantsChanged={refreshGrants} onApplyPreset={(preset: FirewallPreset) => runState(() => cloakIpc.applyFirewallPreset(preset), `Cloak Firewall set to ${preset}`)} onUpdateRule={handleUpdateRule} onUpdateSpend={(patch: SpendPolicyPatch) => runState(() => cloakIpc.updateSpendPolicy(patch))} onSetPaused={(doorPaused: boolean) => handleUpdateSettings({ doorPaused }, doorPaused ? "Connected apps paused" : "Connected apps resumed")} onSetDefaultRoute={(route: DoorRoute, smartAutoFailover?: boolean) => runState(() => cloakIpc.setDefaultRoute(route, smartAutoFailover))} onPreviewTripwire={handlePreviewTripwire} onPreviewPermissionHud={handlePreviewPermissionHud} onOpenFunds={() => navigateTo("cloud", { cloudTab: "wallets", returnTo: { sphere: "apps", label: "Connected Apps" } })} phase3Status={phase3Status} onStartCloak={handleStartCloak} onAnnounce={announce} />}
            {sphere === "local" && <LocalWorkspaceView state={state} localServers={localServers} folders={ragFolders} liveGrantCount={liveGrantCount} refreshServers={refreshLocalServers} refreshFolders={refreshRagFolders} requestedPage={tabReqs.local} onStateUpdated={setState} onUpdateSettings={handleUpdateSettings} onOpenInChat={openCompose} onOpenAppsTab={(tab: AppsViewTab) => navigateTo("apps", { appsTab: tab, returnTo: { sphere: "local", localPage: "overview", label: "Local" } })} onOpenLocalChat={() => openChat("local")} onAnnounce={announce} />}
            {sphere === "chat" && <ChatView history={history} state={state} localServers={localServers} ragFolders={ragFolders} credentialsStatus={credentialsStatus} phase3Status={phase3Status} drawerOpen={chatDrawerOpen} drawerOverlay={isNarrowViewport} onToggleDrawer={toggleChatDrawer} onRefreshState={refreshAll} onStateUpdated={setState} onRefreshLocalServers={refreshLocalServers} onUpdateRule={handleUpdateRule} onUpdateSettings={handleUpdateSettings} onOpenGeneral={() => goSettings("chat", "Chat")} onOpenConnectedApps={() => navigateTo("apps", { appsTab: "apps", returnTo: { sphere: "chat", label: "Chat" } })} onOpenLiveTraffic={() => navigateTo("apps", { appsTab: "activity", returnTo: { sphere: "chat", label: "Chat" } })} onOpenLocalModels={() => navigateTo("local", { localPage: "models", returnTo: { sphere: "chat", label: "Chat" } })} onOpenPrivateCloud={(tab?: CloudProviderTab) => navigateTo("cloud", { cloudTab: tab ?? "wallets", returnTo: { sphere: "chat", label: "Chat" } })} onOpenPhonePairing={openPhonePairing} onStartAgain={handleStartAgain} onStartCloak={handleStartCloak} onAnnounce={announce} openRequest={chatRequest} onOpenRequestHandled={() => setChatRequest(null)} />}
            {sphere === "privateFunds" && <ShieldedWalletView platform={state.platform} secretBacking={state.secretBacking} termsAccepted={Boolean(state.anonFundsTermsAccepted)} termsAcceptedAt={state.anonFundsTermsAcceptedAt ?? null} onStateUpdated={setState} onOpenPrivateCloud={() => navigateTo("cloud", { cloudTab: "zkapi", returnTo: { sphere: "privateFunds", label: "Private Funds" } })} onStartTor={() => void handleStartAgain("tor")} onOpenGeneral={() => goSettings("privateFunds", "Private Funds")} onAnnounce={announce} />}
            {sphere === "localWork" && <LocalWorkView state={state} phase3Status={phase3Status} requestedTab={tabReqs.localWork} chatAvailable={!history.busy} setTab={(localWorkTab: LocalWorkTab) => navigateTo("localWork", { localWorkTab })}
              onOpenGeneral={() => goSettings("localWork", "Local Work")} onOpenFunds={() => navigateTo("privateFunds", { returnTo: { sphere: "localWork", label: "Local Work" } })} onOpenInChat={(text: string) => openCompose(text, "local", tabReqs.localWork?.tab === "arkhai" ? { sphere: "localWork", label: "Arkhai SCM" } : undefined)} onStartTor={() => { void handleStartAgain("tor"); }} onAnnounce={announce} />}
            {sphere === "cloud" && <PrivateCloudView state={state} chats={history.chats} phase3Status={phase3Status} requestedTab={tabReqs.cloud} onStateUpdated={setState} onPhase3StatusUpdated={setPhase3Status} onCredentialsUpdated={setCredentialsStatus} onUpdateRule={handleUpdateRule} onSetVeniceAllTiers={(veniceAllTiers: boolean) => handleUpdateSettings({ veniceAllTiers })} onSetProofFreshness={(proofFreshness: AppSettingsPatch["proofFreshness"]) => handleUpdateSettings({ proofFreshness })} onSelectProfile={handleSelectProfile} onOpenGeneral={() => goSettings("cloud", "Cloud AI")} onOpenSecretsBroker={() => navigateTo("local", { localPage: "secretsBroker", returnTo: { sphere: "cloud", label: "Cloud AI" } })} onOpenChat={(chatId: string) => { history.select(chatId); navigateTo("chat"); }} onAnnounce={announce} />}
          </Suspense>
        </main>
      </div>

      <ClipboardGuardToast onAnnounce={announce} />
      <div role="status" aria-live="polite" className="fixed bottom-14 end-4 z-50 max-w-[min(420px,calc(100vw-2rem))] pointer-events-none">{statusMessage && <div className="rounded-[8px] bg-cta text-cta-text shadow-[var(--shadow-float)] px-3 py-1.5 text-[12px] font-medium [overflow-wrap:anywhere]">{statusMessage}</div>}</div>
      {tourOpen && <Suspense fallback={null}><WelcomeTour state={state} tools={tools} localServers={localServers} boundless={Boolean(credentialsStatus?.senderSidecarAvailable)} onSelectProfile={handleSelectProfile} onOpenLocalChat={() => { setActiveOverlay(null); openChat("local"); }} onOpenNearChat={() => { setActiveOverlay(null); openChat("near"); }} onOpen={(dest: CloakSphere) => { setActiveOverlay(null); navigateTo(dest); }} onOpenPhonePairing={() => { setActiveOverlay(null); openPhonePairing(); }} onOpenQuickBar={() => { setActiveOverlay(null); void handleOpenQuickBar(); }} onClose={() => setActiveOverlay(null)} /></Suspense>}
      {(preview === "quickbar" || preview === "commandwheel") && <div className={`fixed inset-0 z-50 flex items-center justify-center p-4 ${preview === "quickbar" ? "bg-black/35" : "bg-black/20"}`} onMouseDown={(e) => { if (e.target === e.currentTarget) setActiveOverlay(null); }}><div className={preview === "quickbar" ? "h-[420px] w-[640px] max-w-full" : "h-[464px] w-[464px] max-w-full"}><Suspense fallback={null}>{preview === "quickbar" ? <QuickBarWindow onCloseBrowserPreview={() => setActiveOverlay(null)} /> : <CommandWheelWindow onCloseBrowserPreview={() => setActiveOverlay(null)} onBrowserAction={handleBrowserWheelAction} />}</Suspense></div></div>}
      {(preview === "tripwire" || preview === "permission") && <div className="fixed end-4 bottom-4 z-50 w-[440px] max-w-[calc(100vw-2rem)] max-h-[calc(100vh-2rem)]"><Suspense fallback={null}>{preview === "tripwire" ? <TripwireHudWindow onResolvedBrowserPreview={handleTripwireResolved} /> : <PermissionPromptHudWindow onResolvedBrowserPreview={handlePermissionResolved} />}</Suspense></div>}
      <button type="button" onClick={() => setActiveOverlay({ kind: "bugReport" })} aria-label="Feedback & Bug Report" title="Feedback & Bug Report" className="cloak-icon-btn fixed end-4 bottom-4 z-40 inline-flex h-8 w-8 items-center justify-center rounded-full border border-strong bg-card/95 text-sec shadow-[var(--shadow-float)] backdrop-blur hover:border-ink/30 hover:text-ink cursor-pointer"><Bug aria-hidden="true" className="h-4 w-4" /></button>
      {bugReportOpen && <Suspense fallback={null}><FeedbackBugReportModal open={bugReportOpen} version="0.10.10" currentScreenLabel={sphereFullTitle(sphere)} onClose={() => setActiveOverlay(null)} onAnnounce={announce} /></Suspense>}
    </div>
  );
}
export default App;
