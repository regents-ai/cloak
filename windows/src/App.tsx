import {
  Component, lazy, Suspense, useCallback, useEffect, useEffectEvent, useRef, useState,
  type ErrorInfo, type ReactNode,
} from "react";
import { BookOpen, Bug, Cloud, Cpu, Lock, MessageSquare, Moon, Settings, Shield, ShieldCheck, Sun } from "lucide-react";
import {
  SECURITY_PROFILE_META, type ActivityEntryDto, type AppStateSnapshot, type ConnectedAppDto,
  type ContextPermissionDecision, type DetectedCodingTool, type DiscoveredLocalServerDto, type DoorRoute,
  type FirewallPreset, type FirewallRulePatch, type Phase3RuntimeStatusDto, type ProofFreshness,
  type ProviderCredentialsStatusDto, type RagFolderDto, type ResponseEffort, type SecurityProfile,
  type SpendPolicyPatch, type StopPart, type TripwireDecision,
} from "./types/cloak";
import { cloakIpc, isTauriRuntime } from "./lib/ipc";
import { platformLabel } from "./lib/platform";
import { CloakTileLogo } from "./components/BrandMark";
import type { AppsViewTab } from "./views/AppsFirewallView";
import type { ChatOpenRequest } from "./views/ChatView";
import type { LibraryTab } from "./views/LibraryView";
import type { CommandWheelActionId } from "./lib/commandWheel";
import { useChatHistory } from "./lib/chatHistory";
import { ClipboardGuardToast } from "./components/ClipboardGuardToast";
import { chatBlockedReason, shortcutFor, type ShortcutRoute } from "./lib/shortcuts";
import { shieldedWalletIpc } from "./lib/shieldedWalletIpc";
import type { ShieldedWalletDevStatusDto } from "./types/shieldedWallet";

const GeneralView = lazy(() => import("./views/GeneralView").then((m) => ({ default: m.GeneralView })));
const AppsFirewallView = lazy(() => import("./views/AppsFirewallView").then((m) => ({ default: m.AppsFirewallView })));
const ChatView = lazy(() => import("./views/ChatView").then((m) => ({ default: m.ChatView })));
const LocalModelsView = lazy(() => import("./views/LocalModelsView").then((m) => ({ default: m.LocalModelsView })));
const PrivateCloudView = lazy(() => import("./views/PrivateCloudView").then((m) => ({ default: m.PrivateCloudView })));
const QuickBarWindow = lazy(() => import("./windows/QuickBarWindow").then((m) => ({ default: m.QuickBarWindow })));
const TrayPanelWindow = lazy(() => import("./windows/TrayPanelWindow").then((m) => ({ default: m.TrayPanelWindow })));
const TripwireHudWindow = lazy(() => import("./windows/TripwireHudWindow").then((m) => ({ default: m.TripwireHudWindow })));
const PermissionPromptHudWindow = lazy(() => import("./windows/PermissionPromptHudWindow").then((m) => ({ default: m.PermissionPromptHudWindow })));
const CommandWheelWindow = lazy(() => import("./windows/CommandWheelWindow").then((m) => ({ default: m.CommandWheelWindow })));
const WelcomeTour = lazy(() => import("./components/WelcomeTour").then((m) => ({ default: m.WelcomeTour })));
const LibraryView = lazy(() => import("./views/LibraryView"));
const WindowsWorkspaceTools = lazy(() => import("./views/WindowsWorkspaceTools"));
const WebsitesView = lazy(() => import("./views/WebsitesView"));
const ShieldedWalletView = lazy(() => import("./views/ShieldedWalletView"));
const FeedbackBugReportModal = lazy(() => import("./components/FeedbackBugReportModal"));

type NavSection = "chat" | "apps" | "local" | "websites" | "workspaceTools" | "library" | "cloud" | "shieldedWallet" | "general";

const NAV_ITEMS: Array<{ id: NavSection; label: string; icon: typeof MessageSquare }> = [
  { id: "chat", label: "Chat", icon: MessageSquare },
  { id: "apps", label: "Apps & Firewall", icon: Shield },
  { id: "library", label: "Library", icon: BookOpen },
  { id: "local", label: "Local Models", icon: Cpu },
  { id: "cloud", label: "Cloud & Funds", icon: Cloud },
  { id: "general", label: "General", icon: Settings },
];

class AppErrorBoundary extends Component<{ children: ReactNode }, { error: string | null }> {
  state: { error: string | null } = { error: null };
  static getDerivedStateFromError(error: Error): { error: string } {
    return { error: error?.message || String(error) };
  }
  componentDidCatch(error: Error, info: ErrorInfo) {
    console.error("Cloak UI error boundary caught:", error, info.componentStack);
  }
  render() {
    if (this.state.error) {
      return (
        <div role="alert" className="flex h-full w-full flex-col items-center justify-center gap-3 p-6 text-center bg-canvas text-ink">
          <CloakTileLogo size={36} />
          <h1 className="text-[16px] font-semibold">Something went wrong in Regents Cloak</h1>
          <p className="max-w-md text-[12.5px] text-sec">{this.state.error}</p>
          <button type="button" className="cloak-btn-primary" onClick={() => { this.setState({ error: null }); window.location.reload(); }}>
            Reload Cloak
          </button>
        </div>
      );
    }
    return this.props.children;
  }
}

export function App() {
  const windowKind = typeof window !== "undefined" ? new URLSearchParams(window.location.search).get("window") : null;
  const content =
    windowKind === "traypanel" || windowKind === "tray" ? <TrayPanelWindow />
    : windowKind === "quickbar" ? <QuickBarWindow />
    : windowKind === "tripwire" ? <TripwireHudWindow />
    : windowKind === "permission" ? <PermissionPromptHudWindow />
    : windowKind === "commandwheel" ? <CommandWheelWindow />
    : <MainShell />;
  return <AppErrorBoundary><Suspense fallback={null}>{content}</Suspense></AppErrorBoundary>;
}

function MainShell() {
  const [section, setSection] = useState<NavSection>("apps");
  const [state, setState] = useState<AppStateSnapshot | null>(null);
  const [tools, setTools] = useState<DetectedCodingTool[]>([]);
  const [apps, setApps] = useState<ConnectedAppDto[]>([]);
  const [activity, setActivity] = useState<ActivityEntryDto[]>([]);
  const [localServers, setLocalServers] = useState<DiscoveredLocalServerDto[]>([]);
  const [ragFolders, setRagFolders] = useState<RagFolderDto[]>([]);
  const [credentialsStatus, setCredentialsStatus] = useState<ProviderCredentialsStatusDto | null>(null);
  const [phase3Status, setPhase3Status] = useState<Phase3RuntimeStatusDto | null>(null);
  const [shieldedDev, setShieldedDev] = useState<ShieldedWalletDevStatusDto | null>(null);
  const history = useChatHistory();
  const [theme, setTheme] = useState<"system" | "light" | "dark">("system");
  const [statusMessage, setStatusMessage] = useState("");
  const [loadError, setLoadError] = useState<string | null>(null);
  const [browserQuickBarOpen, setBrowserQuickBarOpen] = useState(false);
  const [browserTripwireOpen, setBrowserTripwireOpen] = useState(false);
  const [browserPermissionOpen, setBrowserPermissionOpen] = useState(false);
  const [browserCommandWheelOpen, setBrowserCommandWheelOpen] = useState(false);
  const [tourOpen, setTourOpen] = useState(false);
  const [bugReportOpen, setBugReportOpen] = useState(false);
  const [checkUpdates, setCheckUpdates] = useState(false);
  const [trustProofsRequestSeq, setTrustProofsRequestSeq] = useState(0);
  const [chatRequest, setChatRequest] = useState<ChatOpenRequest | null>(null);
  const [appsTabRequest, setAppsTabRequest] = useState<{ tab: AppsViewTab; seq: number } | null>(null);
  const [libraryTabRequest, setLibraryTabRequest] = useState<{ tab: LibraryTab; seq: number } | null>(null);
  const mainRef = useRef<HTMLElement | null>(null);
  const toastTimerRef = useRef<number | null>(null);

  const announce = useCallback((msg: string) => {
    if (toastTimerRef.current !== null) window.clearTimeout(toastTimerRef.current);
    setStatusMessage("");
    window.requestAnimationFrame(() => {
      setStatusMessage(msg);
      toastTimerRef.current = window.setTimeout(() => { setStatusMessage(""); toastTimerRef.current = null; }, 3200);
    });
  }, []);

  useEffect(() => () => { if (toastTimerRef.current !== null) window.clearTimeout(toastTimerRef.current); }, []);

  const refreshLocalServers = useCallback(async () => {
    const found = await cloakIpc.discoverLocalServers();
    setLocalServers(found);
    return found;
  }, []);

  const refreshRagFolders = useCallback(async () => {
    const folders = await cloakIpc.listRagFolders();
    setRagFolders(folders);
    return folders;
  }, []);

  const refreshAll = useCallback(async () => {
    try {
      const [snap, detected, connected, recent, servers, folders, creds, p3, swDev] = await Promise.all([
        cloakIpc.getAppState(),
        cloakIpc.detectCodingTools().catch(() => [] as DetectedCodingTool[]),
        cloakIpc.listConnectedApps().catch(() => [] as ConnectedAppDto[]),
        cloakIpc.listRecentActivity().catch(() => [] as ActivityEntryDto[]),
        cloakIpc.discoverLocalServers().catch(() => [] as DiscoveredLocalServerDto[]),
        cloakIpc.listRagFolders().catch(() => [] as RagFolderDto[]),
        cloakIpc.getProviderCredentialsStatus().catch(() => null),
        cloakIpc.getPhase3RuntimeStatus().catch(() => null),
        shieldedWalletIpc.devStatus().catch(() => null),
      ]);
      setLoadError(null);
      setState(snap); setTools(detected); setApps(connected); setActivity(recent);
      setLocalServers(servers); setRagFolders(folders);
      if (creds) setCredentialsStatus(creds);
      if (p3) setPhase3Status(p3);
      if (swDev) setShieldedDev(swDev);
    } catch (err) {
      setLoadError(err instanceof Error ? err.message : String(err));
    }
  }, []);

  const [tourOffered, setTourOffered] = useState(false);
  if (state && !state.welcomed && !tourOffered) {
    setTourOffered(true);
    setTourOpen(true);
  }
  useEffect(() => {
    if (tourOffered) cloakIpc.updateSettings({ welcomed: true }).then(setState, (err) => announce(String(err)));
  }, [tourOffered, announce]);

  useEffect(() => {
    let active = true;
    void refreshAll();
    const stops: (() => void)[] = [];
    const keep = (fn: () => void) => { if (active) stops.push(fn); else fn(); };
    void cloakIpc.onStateChanged((snap) => { if (active) setState(snap); }).then(keep);
    void cloakIpc.onAppsChanged(() => {
      if (!active) return;
      void cloakIpc.listConnectedApps().then((connected) => { if (active) setApps(connected); }, () => {});
    }).then(keep);
    void cloakIpc.onActivityChanged(() => {
      if (!active) return;
      void cloakIpc.listRecentActivity().then((recent) => { if (active) setActivity(recent); }, () => {});
    }).then(keep);
    return () => { active = false; stops.forEach((s) => s()); };
  }, [refreshAll]);

  const mountedAppsRef = useRef(false);
  useEffect(() => {
    if (!mountedAppsRef.current) { mountedAppsRef.current = true; return; }
    if (section !== "apps") return;
    let active = true;
    void Promise.all([
      cloakIpc.detectCodingTools().catch(() => null),
      cloakIpc.listConnectedApps().catch(() => null),
      cloakIpc.listRecentActivity().catch(() => null),
    ]).then(([detected, connected, recent]) => {
      if (!active) return;
      if (detected) setTools(detected);
      if (connected) setApps(connected);
      if (recent) setActivity(recent);
    });
    return () => { active = false; };
  }, [section]);

  useEffect(() => {
    let current = true;
    const stops: (() => void)[] = [];
    const keep = (unlisten: () => void) => { if (current) stops.push(unlisten); else unlisten(); };
    void cloakIpc.onChatCompose((text) => { setChatRequest({ kind: "compose", text }); setSection("chat"); }).then(keep);
    void cloakIpc.onOpenScreen((screen) => {
      if (screen === "tour") setTourOpen(true);
      else if (screen === "updates") { setSection("general"); setCheckUpdates(true); }
      else if (screen === "trust-proofs") { setSection("general"); setTrustProofsRequestSeq((n) => n + 1); }
      else if (screen === "activity") { setSection("apps"); setAppsTabRequest((p) => ({ tab: "activity", seq: (p?.seq ?? 0) + 1 })); }
      else if (screen === "voice") { setSection("library"); setLibraryTabRequest((p) => ({ tab: "voice", seq: (p?.seq ?? 0) + 1 })); }
      else if (screen === "library") { setSection("library"); setLibraryTabRequest((p) => ({ tab: "library", seq: (p?.seq ?? 0) + 1 })); }
      else setSection(screen);
    }).then(keep);
    void cloakIpc.onChatNew((route) => { setChatRequest({ kind: "new", route }); setSection("chat"); }).then(keep);
    void cloakIpc.onTorChanged(() => {
      cloakIpc.getPhase3RuntimeStatus().then(setPhase3Status, () => {});
      cloakIpc.getProviderCredentialsStatus().then(setCredentialsStatus, () => {});
    }).then(keep);
    return () => { current = false; stops.forEach((s) => s()); };
  }, []);

  useEffect(() => {
    const root = document.documentElement;
    if (theme === "system") root.removeAttribute("data-theme");
    else root.setAttribute("data-theme", theme);
  }, [theme]);

  useEffect(() => {
    const label = section === "shieldedWallet" ? "Shielded Wallet" : NAV_ITEMS.find((n) => n.id === section)?.label ?? "Regents Cloak";
    document.title = `${label} · Regents Cloak`;
  }, [section]);

  const runState = async (fn: () => Promise<AppStateSnapshot>, msg?: string) => {
    try { setState(await fn()); if (msg) announce(msg); }
    catch (err) { announce(String(err)); }
  };

  const handleToggleShieldedWalletDev = async (enabled: boolean) => {
    try {
      const next = await shieldedWalletIpc.setDevEnabled(enabled);
      setShieldedDev(next);
      if (!next.enabled && section === "shieldedWallet") setSection("general");
      announce(next.enabled ? "Shielded Wallet (Dev) enabled in sidebar" : "Shielded Wallet (Dev) hidden");
    } catch (err) { announce(String(err)); }
  };

  const handleSelectProfile = async (profile: SecurityProfile) => {
    try {
      setState(await cloakIpc.setSecurityProfile(profile));
      shieldedWalletIpc.devStatus().then(setShieldedDev, () => {});
      announce(`Allowed connections set to ${SECURITY_PROFILE_META[profile].title}`);
    } catch (err) { announce(String(err)); }
  };

  const handleUpdateRule = async (patch: FirewallRulePatch) => {
    await runState(() => cloakIpc.updateFirewallRule(patch));
    if (patch.tokenTor !== undefined) cloakIpc.getProviderCredentialsStatus().then(setCredentialsStatus, () => {});
  };

  const handleRestoreDefaults = async () => {
    await runState(() => cloakIpc.restoreDefaults(), "Settings restored");
    await refreshRagFolders();
  };

  const runOrPreview = async (ipcFn: () => Promise<unknown>, fallback: () => void) => {
    if (isTauriRuntime()) {
      try { await ipcFn(); } catch (err) { announce(String(err)); }
    } else fallback();
  };

  const handleOpenQuickBar = () => runOrPreview(() => cloakIpc.toggleQuickBar(), () => setBrowserQuickBarOpen((v) => !v));
  const handlePreviewTripwire = () => runOrPreview(() => cloakIpc.previewTripwireHud(), () => setBrowserTripwireOpen(true));
  const handlePreviewPermissionHud = () => runOrPreview(() => cloakIpc.previewPermissionHud(), () => setBrowserPermissionOpen(true));
  const handleTripwireBrowserResolved = useCallback((decision: TripwireDecision) => {
    setBrowserTripwireOpen(false);
    announce(`Tripwire decision: ${decision}`);
  }, [announce]);
  const handlePermissionBrowserResolved = useCallback((d: ContextPermissionDecision) => {
    setBrowserPermissionOpen(false);
    announce(d.allowed ? `Permission allowed (${d.duration ?? "once"})` : "Permission denied");
  }, [announce]);

  const openChat = (route: ShortcutRoute | null) => {
    setChatRequest({ kind: "new", route });
    setSection("chat");
  };

  const handleToggleSealedVm = async () => {
    const running = phase3Status?.vmState === "running";
    if (!running && state?.securityProfile === "localOnly") return announce("The Sealed VM needs zkAPI only or Cloud allowed");
    if (!running) announce("Starting the Sealed VM…");
    try {
      setPhase3Status(running ? await cloakIpc.stopZkapiVm() : await cloakIpc.startZkapiVm());
      announce(running ? "Sealed VM stopped" : "Sealed VM started");
    } catch (err) { announce(String(err)); }
  };

  const handleStartAgain = async (part: StopPart) => {
    try {
      setPhase3Status(part === "tor" ? await cloakIpc.startTorDaemon() : await cloakIpc.startZkapiVm());
      announce(part === "tor" ? "Tor started" : "Sealed VM started");
    } catch (err) {
      const refreshed = await cloakIpc.getPhase3RuntimeStatus();
      setPhase3Status(refreshed);
      const stop = part === "tor" ? refreshed.torStop : refreshed.vmStop;
      announce(stop ? stop.title : String(err));
    }
  };

  const cloakStarts = useRef<Promise<unknown>>(Promise.resolve());
  const handleStartCloak = (stop?: AbortSignal): Promise<void> => {
    const run = cloakStarts.current.then(async () => {
      let torStarted = false;
      let vmStarted = false;
      try {
        let status = await cloakIpc.getPhase3RuntimeStatus();
        if (status.torState !== "running" && !stop?.aborted) { status = await cloakIpc.startTorDaemon(); torStarted = true; }
        if (status.vmState !== "running" && !stop?.aborted) { status = await cloakIpc.startZkapiVm(); vmStarted = true; }
        if (stop?.aborted) {
          if (vmStarted) status = await cloakIpc.stopZkapiVm();
          if (torStarted) status = await cloakIpc.stopTorDaemon();
        }
        setPhase3Status(status);
      } catch (err) {
        setPhase3Status(await cloakIpc.getPhase3RuntimeStatus());
        throw err;
      }
    });
    cloakStarts.current = run.catch(() => undefined);
    return run;
  };

  const handleBrowserWheelAction = async (actionId: CommandWheelActionId) => {
    const profile = state?.securityProfile ?? "privateCloud";
    const paused = state?.doorPaused ?? false;
    switch (actionId) {
      case "quickBar": await handleOpenQuickBar(); break;
      case "newLocalChat": openChat("local"); break;
      case "newCloudChat":
        if (profile === "localOnly") { setSection("general"); announce("Cloud Chat is disabled in Local only"); }
        else openChat(profile === "anonCloud" ? "zkapi" : "near");
        break;
      case "voiceNote": setSection("library"); setLibraryTabRequest((p) => ({ tab: "voice", seq: (p?.seq ?? 0) + 1 })); break;
      case "profileLocalOnly": await handleSelectProfile("localOnly"); break;
      case "profileAnonOnly": await handleSelectProfile("anonCloud"); break;
      case "profileAllModes": await handleSelectProfile("privateCloud"); break;
      case "togglePauseApps": await runState(() => cloakIpc.updateSettings({ doorPaused: !paused }), !paused ? "Connected apps paused" : "Connected apps resumed"); break;
      case "scrubClipboard":
        try {
          const r = await cloakIpc.scrubClipboardSecrets();
          announce(r.scrubbedCount > 0 ? `Scrubbed ${r.scrubbedCount} secret${r.scrubbedCount === 1 ? "" : "s"} from clipboard.` : "Clipboard clean — no secrets detected.");
        } catch (err) { announce(String(err)); }
        break;
      case "testSecretBlock":
        try {
          await cloakIpc.runSecretFirewallDemo();
          setSection("apps"); setAppsTabRequest((p) => ({ tab: "activity", seq: (p?.seq ?? 0) + 1 }));
          announce("Test secret blocked locally.");
        } catch (err) { announce(String(err)); }
        break;
      case "liveActivity": setSection("apps"); setAppsTabRequest((p) => ({ tab: "activity", seq: (p?.seq ?? 0) + 1 })); break;
      case "trustProofs": setSection("general"); setTrustProofsRequestSeq((n) => n + 1); break;
      case "connectedApps": setSection("apps"); setAppsTabRequest((p) => ({ tab: "apps", seq: (p?.seq ?? 0) + 1 })); break;
      case "cloudAndFunds": setSection("cloud"); break;
      case "library": setSection("library"); setLibraryTabRequest((p) => ({ tab: "library", seq: (p?.seq ?? 0) + 1 })); break;
      case "settings": setSection("general"); break;
    }
  };

  const onShortcut = useEffectEvent((e: KeyboardEvent) => {
    if (e.altKey && e.shiftKey && !e.ctrlKey && !e.metaKey && e.code === "Space") {
      e.preventDefault();
      if (isTauriRuntime()) void cloakIpc.toggleCommandWheel();
      else setBrowserCommandWheelOpen((v) => !v);
      return;
    }
    const shortcut = shortcutFor(e);
    if (!shortcut || !state || document.querySelector("dialog[open]")) return;
    if (shortcut.kind === "newChat" && shortcut.route === null && section === "chat") return;
    e.preventDefault();
    if (shortcut.kind === "settings") setSection("general");
    else if (shortcut.kind === "tour") setTourOpen(true);
    else if (shortcut.kind === "sealedVm") void handleToggleSealedVm();
    else {
      const blocked = shortcut.route && chatBlockedReason(shortcut.route, state.securityProfile);
      if (blocked) announce(blocked);
      else openChat(shortcut.route);
    }
  });

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => onShortcut(e);
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, []);

  if (!state) {
    return loadError ? (
      <div role="alert" className="flex h-full flex-col items-center justify-center gap-3 p-6 text-center text-ink">
        <CloakTileLogo size={36} />
        <p className="text-[14px] font-semibold">Cloak couldn’t load its settings</p>
        <p className="max-w-md text-[12.5px] text-sec">{loadError}</p>
        <button type="button" className="cloak-btn-primary" onClick={() => { setLoadError(null); void refreshAll(); }}>Try again</button>
      </div>
    ) : (
      <div className="flex h-full items-center justify-center text-[13px] text-sec">Loading Regents Cloak…</div>
    );
  }

  const navItems = [
    ...NAV_ITEMS.slice(0, 5),
    ...(shieldedDev?.enabled ? [{ id: "shieldedWallet" as const, label: "Shielded Wallet", icon: Lock }] : []),
    ...NAV_ITEMS.slice(5),
  ];

  return (
    <div className="flex h-full w-full overflow-hidden bg-canvas">
      <a href="#main-content" className="skip-link">Skip to main content</a>

      <aside aria-label="Primary navigation" className="flex w-[180px] sm:w-[224px] shrink-0 flex-col justify-between p-3 select-none bg-mica border-r border-hairline">
        <div className="space-y-4">
          <div className="flex items-center justify-between gap-2 px-1.5 pt-1">
            <div className="flex items-center gap-2.5 min-w-0">
              <CloakTileLogo size={28} />
              <div className="min-w-0">
                <p className="truncate text-[13.5px] font-semibold tracking-tight leading-tight">Regents&nbsp;Cloak</p>
                <p className="text-[11px] tabular-nums text-muted">v0.8.0 · {platformLabel(state.platform)}</p>
              </div>
            </div>
            <button type="button" onClick={() => setTheme((p) => (p === "system" ? "dark" : p === "dark" ? "light" : "system"))}
              aria-label={`Appearance: ${theme}. Click to switch theme`} title={`Theme: ${theme}`}
              className="inline-flex h-7 w-7 items-center justify-center rounded-[6px] cursor-pointer transition-colors duration-150 text-sec hover:bg-hover">
              {theme === "dark" ? <Moon aria-hidden="true" className="h-3.5 w-3.5" /> : <Sun aria-hidden="true" className="h-3.5 w-3.5" />}
            </button>
          </div>

          <nav aria-label="Cloak sections" className="space-y-0.5">
            {navItems.map((item) => {
              const Icon = item.icon;
              const active = section === item.id;
              return (
                <button key={item.id} type="button" aria-current={active ? "page" : undefined}
                  onClick={() => { setSection(item.id); mainRef.current?.scrollTo({ top: 0 }); }}
                  className={`flex w-full items-center gap-2.5 rounded-[7px] px-2.5 py-2 text-[13px] font-medium cursor-pointer ${
                    active ? "bg-active text-ink" : "bg-transparent text-sec"
                  }`}>
                  <Icon aria-hidden="true" className={`h-4 w-4 shrink-0 ${active ? "text-ink" : "text-muted"}`} />
                  <span className="truncate">{item.label}</span>
                </button>
              );
            })}
          </nav>
        </div>

        <div className="rounded-[8px] bg-card border border-hairline p-2.5 space-y-2 text-[11.5px]">
          <div className="flex items-center justify-between gap-1.5">
            <span className="inline-flex items-center gap-1.5 font-medium">
              <span aria-hidden="true" className={`h-2 w-2 rounded-full ${state.doorPaused ? "bg-warn" : state.door.state === "open" ? "bg-ok" : "bg-err"}`} />
              <span>{state.doorPaused ? "Apps paused" : state.door.state === "open" ? "Apps ready" : "Apps stopped"}</span>
            </span>
            <code className="font-mono-cloak tabular-nums text-[10.5px] text-muted">:{state.doorPort}</code>
          </div>
          <div className="flex items-center justify-between gap-1 pt-1.5 text-[11px] border-t border-hairline text-sec">
            <span className="inline-flex items-center gap-1 truncate">
              <ShieldCheck aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-ok" />
              <span className="truncate">{SECURITY_PROFILE_META[state.securityProfile].title}</span>
            </span>
            <span className={`shrink-0 font-semibold capitalize ${state.firewallLevel === "custom" ? "text-warn" : "text-ink"}`}>{state.firewallLevel}</span>
          </div>
        </div>
      </aside>

      <main id="main-content" ref={mainRef} tabIndex={-1} className="min-w-0 flex-1 overflow-y-auto px-6 py-5">
        {(section === "general" || section === "chat") && history.error && (
          <p role="alert" className="mb-3 text-sm">{history.error}</p>
        )}
        <Suspense fallback={<p role="status">Loading…</p>}>
          {section === "general" && (
            <GeneralView
              state={state} ragFolders={ragFolders} saveChatHistory={history.saving} historyBusy={history.busy}
              onStateUpdated={setState}
              onChangeSaveChatHistory={async (v) => { if (await history.change(v)) announce(v ? "New chat messages will be saved" : "Saved chat history deleted"); }}
              onChangeLocalVoiceAutoSpeak={(enabled) => void runState(() => cloakIpc.updateSettings({ localVoiceAutoSpeak: enabled }), enabled ? "New replies will be read aloud" : "New replies won’t be read aloud")}
              onSelectProfile={handleSelectProfile}
              onSelectPreset={(preset: FirewallPreset) => runState(() => cloakIpc.applyFirewallPreset(preset), `Cloak Firewall set to ${preset}`)}
              onOpenAppsFirewall={() => setSection("apps")}
              onOpenQuickBar={handleOpenQuickBar}
              onPreviewTripwire={handlePreviewTripwire}
              onRestoreDefaults={handleRestoreDefaults}
              onOpenTour={() => setTourOpen(true)}
              onAnnounce={announce}
              checkUpdates={checkUpdates}
              onUpdatesChecked={() => setCheckUpdates(false)}
              trustProofsRequestSeq={trustProofsRequestSeq}
              shieldedDev={shieldedDev}
              onToggleShieldedDev={handleToggleShieldedWalletDev}
            />
          )}
          {section === "apps" && (
            <AppsFirewallView
              state={state} tools={tools} apps={apps} activity={activity} requestedTab={appsTabRequest}
              onRefreshAll={refreshAll}
              onApplyPreset={(preset) => runState(() => cloakIpc.applyFirewallPreset(preset), `Cloak Firewall set to ${preset}`)}
              onUpdateRule={handleUpdateRule}
              onUpdateSpend={(patch: SpendPolicyPatch) => runState(() => cloakIpc.updateSpendPolicy(patch))}
              onSetPaused={(paused) => runState(() => cloakIpc.updateSettings({ doorPaused: paused }), paused ? "Connected apps paused" : "Connected apps resumed")}
              onSetDefaultRoute={(route: DoorRoute, smartAutoFailover?: boolean) => runState(() => cloakIpc.setDefaultRoute(route, smartAutoFailover))}
              onPreviewTripwire={handlePreviewTripwire}
              onPreviewPermissionHud={handlePreviewPermissionHud}
              onOpenFunds={() => setSection("cloud")}
              phase3Status={phase3Status}
              onStartCloak={handleStartCloak}
              onAnnounce={announce}
            />
          )}
          {section === "library" && (
            <LibraryView
              folders={ragFolders}
              refresh={refreshRagFolders}
              localModel={state.defaultModel}
              requestedTab={libraryTabRequest}
              onOpenInChat={(text) => { setChatRequest({ kind: "compose", text }); setSection("chat"); }}
              onAnnounce={announce}
            />
          )}
          {section === "workspaceTools" && (
            <WindowsWorkspaceTools folders={ragFolders} onOpenInChat={(text) => { setChatRequest({ kind: "compose", text }); setSection("chat"); }} />
          )}
          {section === "websites" && <WebsitesView localModel={state.defaultModel} />}
          {section === "chat" && (
            <ChatView
              history={history} state={state} localServers={localServers} ragFolders={ragFolders}
              credentialsStatus={credentialsStatus} phase3Status={phase3Status}
              onRefreshState={refreshAll} onStateUpdated={setState} onRefreshLocalServers={refreshLocalServers}
              onUpdateRule={handleUpdateRule}
              onSetResponseEffort={(effort: ResponseEffort) => runState(() => cloakIpc.updateSettings({ responseEffort: effort }))}
              onOpenGeneral={() => setSection("general")}
              onOpenConnectedApps={() => { setAppsTabRequest((prev) => ({ tab: "apps", seq: (prev?.seq ?? 0) + 1 })); setSection("apps"); }}
              onOpenLiveTraffic={() => { setAppsTabRequest((prev) => ({ tab: "activity", seq: (prev?.seq ?? 0) + 1 })); setSection("apps"); }}
              onOpenLocalModels={() => setSection("local")}
              onOpenPrivateCloud={() => setSection("cloud")}
              onStartAgain={handleStartAgain}
              onStartCloak={handleStartCloak}
              onAnnounce={announce}
              openRequest={chatRequest}
              onOpenRequestHandled={() => setChatRequest(null)}
            />
          )}
          {section === "local" && (
            <LocalModelsView
              state={state} localServers={localServers} ragFolders={ragFolders}
              onRefreshServers={refreshLocalServers} onRefreshRag={refreshRagFolders}
              onStateUpdated={setState} onAnnounce={announce}
            />
          )}
          {section === "shieldedWallet" && shieldedDev?.enabled && (
            <ShieldedWalletView onOpenPrivateCloud={() => setSection("cloud")} onOpenGeneral={() => setSection("general")} onAnnounce={announce} />
          )}
          {section === "cloud" && (
            <PrivateCloudView
              state={state} chats={history.chats} phase3Status={phase3Status}
              onStateUpdated={setState} onPhase3StatusUpdated={setPhase3Status} onCredentialsUpdated={setCredentialsStatus}
              onUpdateRule={handleUpdateRule}
              onSetVeniceAllTiers={(on) => runState(() => cloakIpc.updateSettings({ veniceAllTiers: on }), on ? "Venice Anonymous models shown" : "Venice Anonymous models hidden")}
              onSetProofFreshness={(freshness: ProofFreshness) => runState(() => cloakIpc.updateSettings({ proofFreshness: freshness }), "NEAR hardware check saved")}
              onOpenGeneral={() => setSection("general")}
              onOpenChat={(chatId) => { history.select(chatId); setSection("chat"); }}
              onAnnounce={announce}
            />
          )}
        </Suspense>
      </main>

      <ClipboardGuardToast onAnnounce={announce} />

      <div role="status" aria-live="polite" className="fixed bottom-14 right-4 z-50 pointer-events-none">
        {statusMessage && (
          <div className="rounded-[8px] bg-cta text-cta-text shadow-[var(--shadow-float)] px-3 py-1.5 text-[12px] font-medium">
            {statusMessage}
          </div>
        )}
      </div>

      {tourOpen && (
        <Suspense fallback={null}>
          <WelcomeTour
            state={state} tools={tools} localServers={localServers}
            boundless={Boolean(credentialsStatus?.senderSidecarAvailable)}
            onSelectProfile={handleSelectProfile}
            onOpenLocalChat={() => { setTourOpen(false); openChat("local"); }}
            onOpen={(dest) => { setTourOpen(false); setSection(dest); }}
            onOpenQuickBar={() => { setTourOpen(false); void handleOpenQuickBar(); }}
            onClose={() => setTourOpen(false)}
          />
        </Suspense>
      )}

      {browserQuickBarOpen && (
        <div className="fixed inset-0 z-50 flex items-center justify-center p-4 bg-black/35"
          onMouseDown={(e) => { if (e.target === e.currentTarget) setBrowserQuickBarOpen(false); }}>
          <div className="h-[420px] w-[640px] max-w-full">
            <Suspense fallback={null}><QuickBarWindow onCloseBrowserPreview={() => setBrowserQuickBarOpen(false)} /></Suspense>
          </div>
        </div>
      )}

      {browserTripwireOpen && (
        <div className="fixed right-4 bottom-4 z-50 h-[170px] w-[440px] max-w-[calc(100vw-2rem)]">
          <Suspense fallback={null}>
            <TripwireHudWindow onResolvedBrowserPreview={handleTripwireBrowserResolved} />
          </Suspense>
        </div>
      )}

      {browserPermissionOpen && (
        <div className="fixed right-4 bottom-4 z-50 w-[440px] max-w-[calc(100vw-2rem)]">
          <Suspense fallback={null}>
            <PermissionPromptHudWindow onResolvedBrowserPreview={handlePermissionBrowserResolved} />
          </Suspense>
        </div>
      )}
      <button
        type="button"
        onClick={() => setBugReportOpen(true)}
        aria-label="Feedback & Bug Report"
        title="Feedback & Bug Report"
        className="fixed right-4 bottom-4 z-40 inline-flex h-8 w-8 items-center justify-center rounded-full border border-strong bg-card/95 text-sec shadow-[var(--shadow-float)] backdrop-blur hover:bg-hover hover:text-ink transition-colors cursor-pointer"
      >
        <Bug aria-hidden="true" className="h-4 w-4" />
      </button>

      {bugReportOpen && (
        <Suspense fallback={null}>
          <FeedbackBugReportModal
            open={bugReportOpen}
            version="0.9.0"
            currentScreenLabel={NAV_ITEMS.find((n) => n.id === section)?.label ?? section}
            onClose={() => setBugReportOpen(false)}
            onAnnounce={announce}
          />
        </Suspense>
      )}

      {browserCommandWheelOpen && (
        <div className="fixed inset-0 z-50 flex items-center justify-center p-4 bg-black/20"
          onMouseDown={(e) => { if (e.target === e.currentTarget) setBrowserCommandWheelOpen(false); }}>
          <div className="h-[464px] w-[464px] max-w-full">
            <Suspense fallback={null}>
              <CommandWheelWindow onCloseBrowserPreview={() => setBrowserCommandWheelOpen(false)} onBrowserAction={handleBrowserWheelAction} />
            </Suspense>
          </div>
        </div>
      )}
    </div>
  );
}

export default App;
