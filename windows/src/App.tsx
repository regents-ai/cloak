import { Component, lazy, Suspense, useCallback, useEffect, useEffectEvent, useRef, useState, type ErrorInfo, type ReactNode } from "react";
import { Bug, Cable, ChevronLeft, Cloud, Laptop, Lock, MessageSquare, Moon, Settings, Sun, X } from "lucide-react";
import {
  SECURITY_PROFILE_META, type ActivityEntryDto, type AppSettingsPatch, type AppStateSnapshot, type ConnectedAppDto,
  type ContextPermissionDecision, type DetectedCodingTool, type DiscoveredLocalServerDto, type DoorRoute,
  type FirewallPreset, type FirewallRulePatch, type NetworkTelemetrySnapshotDto, type Phase3RuntimeStatusDto,
  type ProviderCredentialsStatusDto, type RagFolderDto, type SecurityProfile, type SpendPolicyPatch, type StopPart,
  type TripwireDecision,
} from "./types/cloak";
import { cloakIpc, isTauriRuntime } from "./lib/ipc";
import { useTauriEvent } from "./lib/hooks";
import { platformLabel } from "./lib/platform";
import { CloakTileLogo } from "./components/BrandMark";
import type { AppsViewTab } from "./views/AppsFirewallView";
import type { ChatOpenRequest } from "./views/ChatView";
import type { CommandWheelActionId } from "./lib/commandWheel";
import { useChatHistory } from "./lib/chatHistory";
import { ClipboardGuardToast } from "./components/ClipboardGuardToast";
import { NetworkTrafficSigil } from "./components/NetworkTrafficSigil";
import { chatBlockedReason, shortcutFor, type ShortcutRoute } from "./lib/shortcuts";
import {
  OPERATIONAL_SPHERES, SETTINGS_SPHERE_META, resolveScreenRoute, sphereFullTitle,
  type CloakSphere, type CloudProviderTab, type LocalPage, type ReturnLink, type SettingsTab,
} from "./lib/navigation";

const GeneralView = lazy(() => import("./views/GeneralView").then((m) => ({ default: m.GeneralView })));
const AppsFirewallView = lazy(() => import("./views/AppsFirewallView").then((m) => ({ default: m.AppsFirewallView })));
const ChatView = lazy(() => import("./views/ChatView").then((m) => ({ default: m.ChatView })));
const LocalWorkspaceView = lazy(() => import("./views/LocalWorkspaceView"));
const PrivateCloudView = lazy(() => import("./views/PrivateCloudView").then((m) => ({ default: m.PrivateCloudView })));
const QuickBarWindow = lazy(() => import("./windows/QuickBarWindow").then((m) => ({ default: m.QuickBarWindow })));
const TrayPanelWindow = lazy(() => import("./windows/TrayPanelWindow").then((m) => ({ default: m.TrayPanelWindow })));
const TripwireHudWindow = lazy(() => import("./windows/TripwireHudWindow").then((m) => ({ default: m.TripwireHudWindow })));
const PermissionPromptHudWindow = lazy(() => import("./windows/PermissionPromptHudWindow").then((m) => ({ default: m.PermissionPromptHudWindow })));
const CommandWheelWindow = lazy(() => import("./windows/CommandWheelWindow").then((m) => ({ default: m.CommandWheelWindow })));
const WelcomeTour = lazy(() => import("./components/WelcomeTour").then((m) => ({ default: m.WelcomeTour })));
const ShieldedWalletView = lazy(() => import("./views/ShieldedWalletView"));
const FeedbackBugReportModal = lazy(() => import("./components/FeedbackBugReportModal"));

type BrowserPreviewKind = null | "quickbar" | "tripwire" | "permission" | "commandwheel";
const DRAWER_STORAGE_KEY = "sh.regents.cloak.chatDrawerOpen";
const SPHERE_ICONS: Record<CloakSphere, typeof MessageSquare> = {
  chat: MessageSquare,
  local: Laptop,
  cloud: Cloud,
  apps: Cable,
  privateFunds: Lock,
  settings: Settings,
};

function readSavedChatDrawer(): boolean {
  try {
    const raw = window.localStorage.getItem(DRAWER_STORAGE_KEY);
    return raw === null ? true : raw === "true";
  } catch {
    return true;
  }
}

class AppErrorBoundary extends Component<{ children: ReactNode }, { error: string | null }> {
  state: { error: string | null } = { error: null };
  static getDerivedStateFromError(error: Error) { return { error: error?.message || String(error) }; }
  componentDidCatch(error: Error, info: ErrorInfo) { console.error("Cloak UI error boundary caught:", error, info.componentStack); }
  render() {
    if (!this.state.error) return this.props.children;
    return (
      <div role="alert" className="flex h-full w-full flex-col items-center justify-center gap-3 p-6 text-center bg-canvas text-ink">
        <CloakTileLogo size={36} /><h1 className="text-[16px] font-semibold">Something went wrong in Regents Cloak</h1>
        <p className="max-w-md text-[12.5px] text-sec">{this.state.error}</p>
        <button type="button" className="cloak-btn-primary" onClick={() => { this.setState({ error: null }); window.location.reload(); }}>Reload Cloak</button>
      </div>
    );
  }
}

export function App() {
  const kind = typeof window !== "undefined" ? new URLSearchParams(window.location.search).get("window") : null;
  const content = kind === "traypanel" || kind === "tray" ? <TrayPanelWindow /> : kind === "quickbar" ? <QuickBarWindow />
    : kind === "tripwire" ? <TripwireHudWindow /> : kind === "permission" ? <PermissionPromptHudWindow />
    : kind === "commandwheel" ? <CommandWheelWindow /> : <MainShell />;
  return <AppErrorBoundary><Suspense fallback={null}>{content}</Suspense></AppErrorBoundary>;
}

function RailButton({
  label, fullTitle, shortcutHint, icon: Icon, active, badgeCount = 0, badgeTone = "ok", onClick,
}: {
  label: string; fullTitle: string; shortcutHint: string; icon: typeof MessageSquare;
  active: boolean; badgeCount?: number; badgeTone?: "ok" | "warn"; onClick: () => void;
}) {
  return (
    <button
      type="button"
      aria-label={fullTitle}
      aria-current={active ? "page" : undefined}
      title={`${fullTitle} (${shortcutHint})`}
      onClick={onClick}
      className={`group relative flex w-full flex-col items-center justify-center gap-0.5 rounded-[10px] py-[7px] px-1 border transition-colors duration-150 cursor-pointer ${
        active
          ? "bg-active border-strong text-ink"
          : "bg-transparent border-transparent text-sec hover:bg-hover hover:text-ink"
      }`}
    >
      <span className="relative inline-flex h-[22px] w-[26px] items-center justify-center">
        <Icon aria-hidden="true" className={`h-[17px] w-[17px] ${active ? "text-ink" : "text-sec group-hover:text-ink"}`} strokeWidth={active ? 2 : 1.75} />
        {badgeCount > 0 && (
          <span
            aria-hidden="true"
            className={`absolute -top-1 -right-1.5 min-w-[14px] rounded-full px-1 text-[9px] font-bold leading-[14px] tabular-nums text-center ${
              badgeTone === "warn" ? "bg-warn text-white" : "bg-ok text-white"
            }`}
          >
            {Math.min(badgeCount, 99)}
          </span>
        )}
      </span>
      <span className={`max-w-full truncate text-[10px] leading-tight ${active ? "font-semibold text-ink" : "font-medium text-sec group-hover:text-ink"}`}>
        {label}
      </span>
    </button>
  );
}

function MainShell() {
  const [sphere, setSphere] = useState<CloakSphere>("chat"), [returnLink, setReturnLink] = useState<ReturnLink | null>(null);
  const [chatDrawerOpen, setChatDrawerOpen] = useState<boolean>(readSavedChatDrawer);
  const [state, setState] = useState<AppStateSnapshot | null>(null);
  const [tools, setTools] = useState<DetectedCodingTool[]>([]), [apps, setApps] = useState<ConnectedAppDto[]>([]), [activity, setActivity] = useState<ActivityEntryDto[]>([]);
  const [localServers, setLocalServers] = useState<DiscoveredLocalServerDto[]>([]), [ragFolders, setRagFolders] = useState<RagFolderDto[]>([]);
  const [credentialsStatus, setCredentialsStatus] = useState<ProviderCredentialsStatusDto | null>(null), [phase3Status, setPhase3Status] = useState<Phase3RuntimeStatusDto | null>(null);
  const [netTelemetry, setNetTelemetry] = useState<NetworkTelemetrySnapshotDto | null>(null);
  const history = useChatHistory();
  const [theme, setTheme] = useState<"system" | "light" | "dark">("system"), [statusMessage, setStatusMessage] = useState(""), [loadError, setLoadError] = useState<string | null>(null);
  const [preview, setPreview] = useState<BrowserPreviewKind>(null), [tourOpen, setTourOpen] = useState(false), [bugReportOpen, setBugReportOpen] = useState(false);
  const [checkUpdates, setCheckUpdates] = useState(false), [trustProofsRequestSeq, setTrustProofsRequestSeq] = useState(0), [phonePairRequestSeq, setPhonePairRequestSeq] = useState(0);
  const [chatRequest, setChatRequest] = useState<ChatOpenRequest | null>(null);
  const [appsTabRequest, setAppsTabRequest] = useState<{ tab: AppsViewTab; seq: number } | null>(null);
  const [localPageRequest, setLocalPageRequest] = useState<{ page: LocalPage; seq: number } | null>(null);
  const [cloudTabRequest, setCloudTabRequest] = useState<{ tab: CloudProviderTab; seq: number } | null>(null);
  const [settingsTabRequest, setSettingsTabRequest] = useState<{ tab: SettingsTab; seq: number } | null>(null);
  const mainRef = useRef<HTMLElement | null>(null), toastTimerRef = useRef<number | null>(null);

  const navigateTo = useCallback((next: CloakSphere, opts?: {
    returnTo?: ReturnLink | null; localPage?: LocalPage; cloudTab?: CloudProviderTab; appsTab?: AppsViewTab; settingsTab?: SettingsTab;
  }) => {
    setSphere(next);
    setReturnLink(opts?.returnTo ?? null);
    if (opts?.localPage) setLocalPageRequest((p) => ({ page: opts.localPage!, seq: (p?.seq ?? 0) + 1 }));
    if (opts?.cloudTab) setCloudTabRequest((p) => ({ tab: opts.cloudTab!, seq: (p?.seq ?? 0) + 1 }));
    if (opts?.appsTab) setAppsTabRequest((p) => ({ tab: opts.appsTab!, seq: (p?.seq ?? 0) + 1 }));
    if (opts?.settingsTab) setSettingsTabRequest((p) => ({ tab: opts.settingsTab!, seq: (p?.seq ?? 0) + 1 }));
    mainRef.current?.scrollTo({ top: 0 });
  }, []);

  const followReturnLink = useCallback(() => {
    if (!returnLink) return;
    const link = returnLink;
    navigateTo(link.sphere, { localPage: link.localPage, returnTo: null });
  }, [returnLink, navigateTo]);

  const toggleChatDrawer = useCallback(() => {
    setChatDrawerOpen((prev) => {
      const next = !prev;
      try { window.localStorage.setItem(DRAWER_STORAGE_KEY, String(next)); } catch { /* ignore */ }
      return next;
    });
  }, []);

  const announce = useCallback((msg: string) => {
    if (toastTimerRef.current !== null) window.clearTimeout(toastTimerRef.current);
    setStatusMessage("");
    window.requestAnimationFrame(() => { setStatusMessage(msg); toastTimerRef.current = window.setTimeout(() => { setStatusMessage(""); toastTimerRef.current = null; }, 3200); });
  }, []);
  useEffect(() => () => { if (toastTimerRef.current !== null) window.clearTimeout(toastTimerRef.current); }, []);
  const refreshLocalServers = useCallback(async () => { const f = await cloakIpc.discoverLocalServers(); setLocalServers(f); return f; }, []);
  const refreshRagFolders = useCallback(async () => { const f = await cloakIpc.listRagFolders(); setRagFolders(f); return f; }, []);

  const refreshAll = useCallback(async () => {
    try {
      const [snap, detected, connected, recent, servers, folders, creds, p3] = await Promise.all([
        cloakIpc.getAppState(), cloakIpc.detectCodingTools().catch(() => [] as DetectedCodingTool[]), cloakIpc.listConnectedApps().catch(() => [] as ConnectedAppDto[]),
        cloakIpc.listRecentActivity().catch(() => [] as ActivityEntryDto[]), cloakIpc.discoverLocalServers().catch(() => [] as DiscoveredLocalServerDto[]),
        cloakIpc.listRagFolders().catch(() => [] as RagFolderDto[]), cloakIpc.getProviderCredentialsStatus().catch(() => null),
        cloakIpc.getPhase3RuntimeStatus().catch(() => null),
      ]);
      setLoadError(null); setState(snap); setTools(detected); setApps(connected); setActivity(recent); setLocalServers(servers); setRagFolders(folders);
      if (creds) setCredentialsStatus(creds); if (p3) setPhase3Status(p3);
    } catch (err) { setLoadError(err instanceof Error ? err.message : String(err)); }
  }, []);

  const [tourOffered, setTourOffered] = useState(false);
  if (state && !state.welcomed && !tourOffered) { setTourOffered(true); setTourOpen(true); }
  useEffect(() => { if (tourOffered) cloakIpc.updateSettings({ welcomed: true }).then(setState, (err) => announce(String(err))); }, [tourOffered, announce]);
  useEffect(() => { void refreshAll(); cloakIpc.getNetworkTelemetry().then(setNetTelemetry, () => {}); }, [refreshAll]);

  useTauriEvent(cloakIpc.onStateChanged, setState);
  useTauriEvent(cloakIpc.onNetworkTelemetry, setNetTelemetry);
  useTauriEvent(cloakIpc.onAppsChanged, () => { cloakIpc.listConnectedApps().then(setApps, () => {}); });
  useTauriEvent(cloakIpc.onActivityChanged, () => { cloakIpc.listRecentActivity().then(setActivity, () => {}); });
  const mountedAppsRef = useRef(false);
  useEffect(() => {
    if (!mountedAppsRef.current) { mountedAppsRef.current = true; return; }
    if (sphere !== "apps") return;
    let active = true;
    void Promise.all([cloakIpc.detectCodingTools().catch(() => null), cloakIpc.listConnectedApps().catch(() => null), cloakIpc.listRecentActivity().catch(() => null)])
      .then(([d, c, r]) => { if (!active) return; if (d) setTools(d); if (c) setApps(c); if (r) setActivity(r); });
    return () => { active = false; };
  }, [sphere]);
  useTauriEvent(cloakIpc.onChatCompose, (text) => { setChatRequest({ kind: "compose", text }); navigateTo("chat"); });
  useTauriEvent(cloakIpc.onChatNew, (route) => { setChatRequest({ kind: "new", route }); navigateTo("chat"); });
  useTauriEvent(cloakIpc.onTorChanged, () => {
    cloakIpc.getPhase3RuntimeStatus().then(setPhase3Status, () => {});
    cloakIpc.getProviderCredentialsStatus().then(setCredentialsStatus, () => {});
  });

  useTauriEvent(cloakIpc.onOpenScreen, (screen) => {
    const dest = resolveScreenRoute(screen);
    if (!dest) return;
    if (dest.openTour) { setTourOpen(true); return; }
    navigateTo(dest.sphere, { localPage: dest.localPage, cloudTab: dest.cloudTab, appsTab: dest.appsTab, settingsTab: dest.settingsTab });
    if (dest.checkUpdates) setCheckUpdates(true);
    if (dest.openTrustProofs) setTrustProofsRequestSeq((n) => n + 1);
  });

  useEffect(() => {
    const root = document.documentElement; root.dataset.themePref = theme;
    root.dataset.theme = theme === "system" ? (window.matchMedia?.("(prefers-color-scheme: dark)").matches ? "dark" : "light") : theme;
  }, [theme]);
  useEffect(() => {
    document.title = `${sphere === "privateFunds" ? "Cloak Private Funds" : sphereFullTitle(sphere)} · Regents Cloak`;
  }, [sphere]);

  const runState = async (fn: () => Promise<AppStateSnapshot>, msg?: string) => { try { setState(await fn()); if (msg) announce(msg); } catch (err) { announce(String(err)); } };
  const handleUpdateSettings = (patch: AppSettingsPatch, msg?: string) => runState(() => cloakIpc.updateSettings(patch), msg);
  const handleSelectProfile = async (profile: SecurityProfile) => { await runState(() => cloakIpc.setSecurityProfile(profile), `Allowed connections set to ${SECURITY_PROFILE_META[profile].title}`); };
  const handleUpdateRule = async (patch: FirewallRulePatch) => { await runState(() => cloakIpc.updateFirewallRule(patch)); if (patch.tokenTor !== undefined) cloakIpc.getProviderCredentialsStatus().then(setCredentialsStatus, () => {}); };
  const handleRestoreDefaults = async () => { await runState(() => cloakIpc.restoreDefaults(), "Settings restored"); await refreshRagFolders(); };
  const runOrPreview = async (ipcFn: () => Promise<unknown>, kind: Exclude<BrowserPreviewKind, null>, toggle = false) => {
    if (isTauriRuntime()) { try { await ipcFn(); } catch (err) { announce(String(err)); } } else setPreview((cur) => (toggle && cur === kind ? null : kind));
  };
  const handleOpenQuickBar = () => runOrPreview(() => cloakIpc.toggleQuickBar(), "quickbar", true);
  const handlePreviewTripwire = () => runOrPreview(() => cloakIpc.previewTripwireHud(), "tripwire");
  const handlePreviewPermissionHud = () => runOrPreview(() => cloakIpc.previewPermissionHud(), "permission");
  const handleTripwireBrowserResolved = useCallback((d: TripwireDecision) => { setPreview(null); announce(`Tripwire decision: ${d}`); }, [announce]);
  const handlePermissionBrowserResolved = useCallback((d: ContextPermissionDecision) => { setPreview(null); announce(d.allowed ? `Permission allowed (${d.duration ?? "once"})` : "Permission denied"); }, [announce]);
  const openChat = (route: ShortcutRoute | null) => { setChatRequest({ kind: "new", route }); navigateTo("chat"); };
  const openPhonePairing = useCallback(() => {
    navigateTo("settings", { settingsTab: "preferences", returnTo: { sphere, label: sphereFullTitle(sphere) } });
    setPhonePairRequestSeq((n) => n + 1);
  }, [navigateTo, sphere]);

  const handleToggleSealedVm = async () => {
    const running = phase3Status?.vmState === "running";
    if (!running && state?.securityProfile === "localOnly") return announce("The Sealed VM needs zkAPI only or Cloud allowed");
    if (!running) announce("Starting the Sealed VM…");
    try { setPhase3Status(running ? await cloakIpc.stopZkapiVm() : await cloakIpc.startZkapiVm()); announce(running ? "Sealed VM stopped" : "Sealed VM started"); }
    catch (err) { announce(String(err)); }
  };
  const handleStartAgain = async (part: StopPart) => {
    try { setPhase3Status(part === "tor" ? await cloakIpc.startTorDaemon() : await cloakIpc.startZkapiVm()); announce(part === "tor" ? "Tor started" : "Sealed VM started"); }
    catch (err) { const r = await cloakIpc.getPhase3RuntimeStatus(); setPhase3Status(r); const s = part === "tor" ? r.torStop : r.vmStop; announce(s ? s.title : String(err)); }
  };
  const cloakStarts = useRef<Promise<unknown>>(Promise.resolve());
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
    switch (actionId) {
      case "quickBar": await handleOpenQuickBar(); break;
      case "newLocalChat": openChat("local"); break;
      case "newCloudChat": if (profile === "localOnly") { navigateTo("settings", { settingsTab: "preferences" }); announce("Cloud Chat is disabled in Local only"); } else openChat(profile === "anonCloud" ? "zkapi" : "near"); break;
      case "voiceNote": navigateTo("local", { localPage: "voice" }); break;
      case "profileLocalOnly": await handleSelectProfile("localOnly"); break;
      case "profileAnonOnly": await handleSelectProfile("anonCloud"); break;
      case "profileAllModes": await handleSelectProfile("privateCloud"); break;
      case "togglePauseApps": await handleUpdateSettings({ doorPaused: !paused }, !paused ? "Connected apps paused" : "Connected apps resumed"); break;
      case "scrubClipboard": try { const r = await cloakIpc.scrubClipboardSecrets(); announce(r.scrubbedCount > 0 ? `Scrubbed ${r.scrubbedCount} secret${r.scrubbedCount === 1 ? "" : "s"} from clipboard.` : "Clipboard clean — no secrets detected."); } catch (err) { announce(String(err)); } break;
      case "testSecretBlock": try { await cloakIpc.runSecretFirewallDemo(); navigateTo("apps", { appsTab: "activity" }); announce("Test secret blocked locally."); } catch (err) { announce(String(err)); } break;
      case "liveActivity": navigateTo("apps", { appsTab: "activity" }); break;
      case "trustProofs": navigateTo("settings", { settingsTab: "status" }); setTrustProofsRequestSeq((n) => n + 1); break;
      case "connectedApps": navigateTo("apps", { appsTab: "apps" }); break;
      case "cloudAndFunds": navigateTo("cloud", { cloudTab: "wallets" }); break;
      case "library": navigateTo("local", { localPage: "library" }); break;
      case "settings": navigateTo("settings", { settingsTab: "preferences" }); break;
    }
  };

  const onShortcut = useEffectEvent((e: KeyboardEvent) => {
    if (e.altKey && e.shiftKey && !e.ctrlKey && !e.metaKey && e.code === "Space") { e.preventDefault(); void runOrPreview(() => cloakIpc.toggleCommandWheel(), "commandwheel", true); return; }
    const shortcut = shortcutFor(e);
    if (!shortcut || !state || document.querySelector("dialog[open]") || (shortcut.kind === "newChat" && shortcut.route === null && sphere === "chat")) return;
    e.preventDefault();
    if (shortcut.kind === "settings") navigateTo("settings", { settingsTab: "preferences" });
    else if (shortcut.kind === "sphere") navigateTo(shortcut.sphere);
    else if (shortcut.kind === "toggleChatDrawer") { if (sphere !== "chat") navigateTo("chat"); toggleChatDrawer(); }
    else if (shortcut.kind === "tour") setTourOpen(true);
    else if (shortcut.kind === "sealedVm") void handleToggleSealedVm();
    else { const blocked = shortcut.route && chatBlockedReason(shortcut.route, state.securityProfile); if (blocked) announce(blocked); else openChat(shortcut.route); }
  });
  useEffect(() => { const fn = (e: KeyboardEvent) => onShortcut(e); window.addEventListener("keydown", fn); return () => window.removeEventListener("keydown", fn); }, []);

  if (!state) {
    return loadError ? (
      <div role="alert" className="flex h-full flex-col items-center justify-center gap-3 p-6 text-center text-ink">
        <CloakTileLogo size={36} /><p className="text-[14px] font-semibold">Cloak couldn’t load its settings</p>
        <p className="max-w-md text-[12.5px] text-sec">{loadError}</p>
        <button type="button" className="cloak-btn-primary" onClick={() => { setLoadError(null); void refreshAll(); }}>Try again</button>
      </div>
    ) : <div className="flex h-full items-center justify-center text-[13px] text-sec">Loading Regents Cloak…</div>;
  }

  const profileDotClass = state.securityProfile === "localOnly" ? "bg-ok" : state.securityProfile === "anonCloud" ? "bg-warn" : "bg-info";
  const doorSummary = state.doorPaused ? "Apps paused" : state.door.state === "open" ? `Apps ready (:${state.doorPort})` : "Apps stopped";
  const statusTooltip = `Security Profile: ${SECURITY_PROFILE_META[state.securityProfile].title} · ${doorSummary} · Firewall: ${state.firewallLevel}`;

  return (
    <div className="flex h-full w-full overflow-hidden bg-canvas">
      <a href="#main-content" className="skip-link">Skip to main content</a>
      <aside aria-label="Primary navigation" className="flex w-[72px] shrink-0 flex-col items-center justify-between px-1.5 py-3 select-none bg-mica border-r border-hairline">
        <div className="flex w-full flex-col items-center gap-3">
          <div className="flex flex-col items-center gap-0.5 pt-0.5" title={`Regents Cloak v0.9.4 · ${platformLabel(state.platform)}`}>
            <CloakTileLogo size={26} />
          </div>
          <nav aria-label="Cloak sections" className="flex w-full flex-col gap-1">
            {OPERATIONAL_SPHERES.map((item) => (
              <RailButton
                key={item.id}
                label={item.railLabel}
                fullTitle={item.fullTitle}
                shortcutHint={item.shortcutHint}
                icon={SPHERE_ICONS[item.id]}
                active={sphere === item.id}
                badgeCount={item.id === "apps" ? apps.length : 0}
                badgeTone={state.doorPaused ? "warn" : "ok"}
                onClick={() => navigateTo(item.id)}
              />
            ))}
          </nav>
        </div>

        <div className="flex w-full flex-col items-center gap-2 pt-2">
          <button
            type="button"
            onClick={() => navigateTo("settings", { settingsTab: "status" })}
            aria-label={statusTooltip}
            title={statusTooltip}
            className="inline-flex h-6 w-6 items-center justify-center rounded-full cursor-pointer transition-colors hover:bg-hover"
          >
            <span aria-hidden="true" className={`h-2 w-2 rounded-full ${profileDotClass}`} />
          </button>
          <button
            type="button"
            onClick={() => setTheme((p) => (p === "system" ? "dark" : p === "dark" ? "light" : "system"))}
            aria-label={`Appearance: ${theme}. Click to switch theme`}
            title={`Theme: ${theme}`}
            className="inline-flex h-7 w-7 items-center justify-center rounded-[7px] cursor-pointer transition-colors duration-150 text-sec hover:bg-hover hover:text-ink"
          >
            {theme === "dark" ? <Moon aria-hidden="true" className="h-3.5 w-3.5" /> : <Sun aria-hidden="true" className="h-3.5 w-3.5" />}
          </button>
          <RailButton
            label={SETTINGS_SPHERE_META.railLabel}
            fullTitle={SETTINGS_SPHERE_META.fullTitle}
            shortcutHint={SETTINGS_SPHERE_META.shortcutHint}
            icon={SPHERE_ICONS.settings}
            active={sphere === "settings"}
            onClick={() => navigateTo("settings", { settingsTab: "preferences" })}
          />
        </div>
      </aside>

      <div className="flex min-w-0 flex-1 flex-col overflow-hidden">
        <header className="flex h-[38px] shrink-0 items-center justify-between gap-3 border-b border-hairline bg-mica/70 px-4">
          <div className="flex min-w-0 items-center gap-2">
            {returnLink ? (
              <>
                <button type="button" onClick={followReturnLink} className="cloak-btn-secondary inline-flex items-center gap-1 py-0.5 text-[12px]">
                  <ChevronLeft aria-hidden="true" className="h-3.5 w-3.5" />
                  <span>Return to {returnLink.label}</span>
                </button>
                <button type="button" onClick={() => setReturnLink(null)} aria-label="Dismiss return bar" className="inline-flex h-6 w-6 items-center justify-center rounded-[6px] text-muted hover:bg-hover hover:text-ink cursor-pointer">
                  <X aria-hidden="true" className="h-3.5 w-3.5" />
                </button>
              </>
            ) : (
              <span className="truncate text-[12px] font-semibold text-sec">{sphere === "privateFunds" ? "Cloak Private Funds" : sphereFullTitle(sphere)}</span>
            )}
          </div>
          <div className="flex shrink-0 items-center gap-2">
            <NetworkTrafficSigil telemetry={netTelemetry} onOpenSecuritySettings={() => navigateTo("settings", { settingsTab: "preferences" })} onAnnounce={announce} />
          </div>
        </header>

        <main id="main-content" ref={mainRef} tabIndex={-1} className="min-w-0 flex-1 overflow-y-auto px-6 py-5">
          {(sphere === "settings" || sphere === "chat") && history.error && <p role="alert" className="mb-3 text-sm">{history.error}</p>}
          <Suspense fallback={<p role="status">Loading…</p>}>
            {sphere === "settings" && (
              <GeneralView
                state={state}
                phase3Status={phase3Status}
                requestedTab={settingsTabRequest}
                saveChatHistory={history.saving}
                historyBusy={history.busy}
                onStateUpdated={setState}
                onPhase3StatusUpdated={setPhase3Status}
                onUpdateSettings={handleUpdateSettings}
                onUpdateRule={handleUpdateRule}
                onChangeSaveChatHistory={async (v) => { if (await history.change(v)) announce(v ? "New chat messages will be saved" : "Saved chat history deleted"); }}
                onSelectProfile={handleSelectProfile}
                onSelectPreset={(preset: FirewallPreset) => runState(() => cloakIpc.applyFirewallPreset(preset), `Cloak Firewall set to ${preset}`)}
                onOpenAppsFirewall={() => navigateTo("apps", { appsTab: "apps", returnTo: { sphere: "settings", label: "Settings" } })}
                onOpenQuickBar={handleOpenQuickBar}
                onPreviewTripwire={handlePreviewTripwire}
                onRestoreDefaults={handleRestoreDefaults}
                onOpenTour={() => setTourOpen(true)}
                onAnnounce={announce}
                checkUpdates={checkUpdates}
                onUpdatesChecked={() => setCheckUpdates(false)}
                trustProofsRequestSeq={trustProofsRequestSeq}
                phonePairRequestSeq={phonePairRequestSeq}
              />
            )}
            {sphere === "apps" && (
              <AppsFirewallView
                state={state}
                tools={tools}
                apps={apps}
                activity={activity}
                requestedTab={appsTabRequest}
                onRefreshAll={refreshAll}
                onApplyPreset={(preset) => runState(() => cloakIpc.applyFirewallPreset(preset), `Cloak Firewall set to ${preset}`)}
                onUpdateRule={handleUpdateRule}
                onUpdateSpend={(patch: SpendPolicyPatch) => runState(() => cloakIpc.updateSpendPolicy(patch))}
                onSetPaused={(doorPaused) => handleUpdateSettings({ doorPaused }, doorPaused ? "Connected apps paused" : "Connected apps resumed")}
                onSetDefaultRoute={(route: DoorRoute, smartAutoFailover?: boolean) => runState(() => cloakIpc.setDefaultRoute(route, smartAutoFailover))}
                onPreviewTripwire={handlePreviewTripwire}
                onPreviewPermissionHud={handlePreviewPermissionHud}
                onOpenFunds={() => navigateTo("cloud", { cloudTab: "wallets", returnTo: { sphere: "apps", label: "Connected Apps" } })}
                phase3Status={phase3Status}
                onStartCloak={handleStartCloak}
                onAnnounce={announce}
              />
            )}
            {sphere === "local" && (
              <LocalWorkspaceView
                state={state}
                localServers={localServers}
                folders={ragFolders}
                refreshServers={refreshLocalServers}
                refreshFolders={refreshRagFolders}
                requestedPage={localPageRequest}
                onStateUpdated={setState}
                onUpdateSettings={handleUpdateSettings}
                onOpenInChat={(text) => { setChatRequest({ kind: "compose", text }); navigateTo("chat"); }}
                onOpenAppsTab={(tab) => navigateTo("apps", { appsTab: tab, returnTo: { sphere: "local", localPage: "overview", label: "Local" } })}
                onAnnounce={announce}
              />
            )}
            {sphere === "chat" && (
              <ChatView
                history={history}
                state={state}
                localServers={localServers}
                ragFolders={ragFolders}
                credentialsStatus={credentialsStatus}
                phase3Status={phase3Status}
                drawerOpen={chatDrawerOpen}
                onToggleDrawer={toggleChatDrawer}
                onRefreshState={refreshAll}
                onStateUpdated={setState}
                onRefreshLocalServers={refreshLocalServers}
                onUpdateRule={handleUpdateRule}
                onUpdateSettings={handleUpdateSettings}
                onOpenGeneral={() => navigateTo("settings", { settingsTab: "preferences", returnTo: { sphere: "chat", label: "Chat" } })}
                onOpenConnectedApps={() => navigateTo("apps", { appsTab: "apps", returnTo: { sphere: "chat", label: "Chat" } })}
                onOpenLiveTraffic={() => navigateTo("apps", { appsTab: "activity", returnTo: { sphere: "chat", label: "Chat" } })}
                onOpenLocalModels={() => navigateTo("local", { localPage: "models", returnTo: { sphere: "chat", label: "Chat" } })}
                onOpenPrivateCloud={() => navigateTo("cloud", { cloudTab: "wallets", returnTo: { sphere: "chat", label: "Chat" } })}
                onOpenPhonePairing={openPhonePairing}
                onStartAgain={handleStartAgain}
                onStartCloak={handleStartCloak}
                onAnnounce={announce}
                openRequest={chatRequest}
                onOpenRequestHandled={() => setChatRequest(null)}
              />
            )}
            {sphere === "privateFunds" && (
              <ShieldedWalletView
                platform={state.platform}
                termsAccepted={Boolean(state.anonFundsTermsAccepted)}
                termsAcceptedAt={state.anonFundsTermsAcceptedAt ?? null}
                onStateUpdated={setState}
                onOpenPrivateCloud={() => navigateTo("cloud", { cloudTab: "zkapi", returnTo: { sphere: "privateFunds", label: "Private Funds" } })}
                onOpenGeneral={() => navigateTo("settings", { settingsTab: "preferences", returnTo: { sphere: "privateFunds", label: "Private Funds" } })}
                onAnnounce={announce}
              />
            )}
            {sphere === "cloud" && (
              <PrivateCloudView
                state={state}
                chats={history.chats}
                phase3Status={phase3Status}
                requestedTab={cloudTabRequest}
                onStateUpdated={setState}
                onPhase3StatusUpdated={setPhase3Status}
                onCredentialsUpdated={setCredentialsStatus}
                onUpdateRule={handleUpdateRule}
                onSetVeniceAllTiers={(veniceAllTiers) => handleUpdateSettings({ veniceAllTiers })}
                onSetProofFreshness={(proofFreshness) => handleUpdateSettings({ proofFreshness })}
                onOpenGeneral={() => navigateTo("settings", { settingsTab: "preferences", returnTo: { sphere: "cloud", label: "Cloud & Credits" } })}
                onOpenChat={(chatId) => { history.select(chatId); navigateTo("chat"); }}
                onAnnounce={announce}
              />
            )}
          </Suspense>
        </main>
      </div>

      <ClipboardGuardToast onAnnounce={announce} />
      <div role="status" aria-live="polite" className="fixed bottom-14 right-4 z-50 pointer-events-none">{statusMessage && <div className="rounded-[8px] bg-cta text-cta-text shadow-[var(--shadow-float)] px-3 py-1.5 text-[12px] font-medium">{statusMessage}</div>}</div>
      {tourOpen && <Suspense fallback={null}><WelcomeTour state={state} tools={tools} localServers={localServers} boundless={Boolean(credentialsStatus?.senderSidecarAvailable)} onSelectProfile={handleSelectProfile} onOpenLocalChat={() => { setTourOpen(false); openChat("local"); }} onOpen={(dest) => { setTourOpen(false); navigateTo(dest); }} onOpenPhonePairing={() => { setTourOpen(false); openPhonePairing(); }} onOpenQuickBar={() => { setTourOpen(false); void handleOpenQuickBar(); }} onClose={() => setTourOpen(false)} /></Suspense>}
      {(preview === "quickbar" || preview === "commandwheel") && (
        <div className={`fixed inset-0 z-50 flex items-center justify-center p-4 ${preview === "quickbar" ? "bg-black/35" : "bg-black/20"}`} onMouseDown={(e) => { if (e.target === e.currentTarget) setPreview(null); }}>
          <div className={preview === "quickbar" ? "h-[420px] w-[640px] max-w-full" : "h-[464px] w-[464px] max-w-full"}>
            <Suspense fallback={null}>{preview === "quickbar" ? <QuickBarWindow onCloseBrowserPreview={() => setPreview(null)} /> : <CommandWheelWindow onCloseBrowserPreview={() => setPreview(null)} onBrowserAction={handleBrowserWheelAction} />}</Suspense>
          </div>
        </div>
      )}
      {(preview === "tripwire" || preview === "permission") && (
        <div className={`fixed right-4 bottom-4 z-50 w-[440px] max-w-[calc(100vw-2rem)] ${preview === "tripwire" ? "h-[170px]" : ""}`}>
          <Suspense fallback={null}>
            {preview === "tripwire" ? <TripwireHudWindow onResolvedBrowserPreview={handleTripwireBrowserResolved} />
              : <PermissionPromptHudWindow onResolvedBrowserPreview={handlePermissionBrowserResolved} />}
          </Suspense>
        </div>
      )}
      <button type="button" onClick={() => setBugReportOpen(true)} aria-label="Feedback & Bug Report" title="Feedback & Bug Report" className="fixed right-4 bottom-4 z-40 inline-flex h-8 w-8 items-center justify-center rounded-full border border-strong bg-card/95 text-sec shadow-[var(--shadow-float)] backdrop-blur hover:bg-hover hover:text-ink transition-colors cursor-pointer"><Bug aria-hidden="true" className="h-4 w-4" /></button>
      {bugReportOpen && <Suspense fallback={null}><FeedbackBugReportModal open={bugReportOpen} version="0.9.4" currentScreenLabel={sphereFullTitle(sphere)} onClose={() => setBugReportOpen(false)} onAnnounce={announce} /></Suspense>}
    </div>
  );
}
export default App;
