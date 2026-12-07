import {
  Component,
  lazy,
  Suspense,
  useCallback,
  useEffect,
  useEffectEvent,
  useRef,
  useState,
  type ErrorInfo,
  type ReactNode,
} from "react";
import {
  BookOpen,
  Cloud,
  Cpu,
  Lock,
  MessageSquare,
  Moon,
  Settings,
  Shield,
  ShieldCheck,
  Sun,
} from "lucide-react";
import {
  SECURITY_PROFILE_META,
  type ActivityEntryDto,
  type AppStateSnapshot,
  type ConnectedAppDto,
  type ContextPermissionDecision,
  type DetectedCodingTool,
  type DiscoveredLocalServerDto,
  type DoorRoute,
  type FirewallPreset,
  type FirewallRulePatch,
  type Phase3RuntimeStatusDto,
  type ProofFreshness,
  type ProviderCredentialsStatusDto,
  type RagFolderDto,
  type ResponseEffort,
  type SecurityProfile,
  type SpendPolicyPatch,
  type StopPart,
  type TripwireDecision,
} from "./types/cloak";
import { cloakIpc, isTauriRuntime } from "./lib/ipc";
import { parityIpc } from "./lib/parityIpc";
import { platformLabel } from "./lib/platform";
import { CloakTileLogo } from "./components/BrandMark";
import { GeneralView } from "./views/GeneralView";
import { AppsFirewallView, type AppsViewTab } from "./views/AppsFirewallView";
import { ChatView, type ChatOpenRequest } from "./views/ChatView";
import { useChatHistory } from "./lib/chatHistory";
import { LocalModelsView } from "./views/LocalModelsView";
import { PrivateCloudView } from "./views/PrivateCloudView";
import { QuickBarWindow } from "./windows/QuickBarWindow";
import { TrayPanelWindow } from "./windows/TrayPanelWindow";
import { TripwireHudWindow } from "./windows/TripwireHudWindow";
import { PermissionPromptHudWindow } from "./windows/PermissionPromptHudWindow";
import { CommandWheelWindow } from "./windows/CommandWheelWindow";
import type { CommandWheelActionId } from "./lib/commandWheel";
import type { LibraryTab } from "./views/LibraryView";
import { WelcomeTour } from "./components/WelcomeTour";
import { ClipboardGuardToast } from "./components/ClipboardGuardToast";
import { chatBlockedReason, shortcutFor, type ShortcutRoute } from "./lib/shortcuts";
import { shieldedWalletIpc } from "./lib/shieldedWalletIpc";
import type { ShieldedWalletDevStatusDto } from "./types/shieldedWallet";

type NavSection =
  | "chat"
  | "apps"
  | "local"
  | "websites"
  | "workspaceTools"
  | "library"
  | "cloud"
  | "shieldedWallet"
  | "general";

const LibraryView = lazy(() => import("./views/LibraryView"));
const WindowsWorkspaceTools = lazy(() => import("./views/WindowsWorkspaceTools"));
const WebsitesView = lazy(() => import("./views/WebsitesView"));
const ShieldedWalletView = lazy(() => import("./views/ShieldedWalletView"));

const NAV_ITEMS: Array<{
  id: NavSection;
  label: string;
  icon: typeof MessageSquare;
}> = [
  { id: "chat", label: "Chat", icon: MessageSquare },
  { id: "apps", label: "Apps & Firewall", icon: Shield },
  { id: "library", label: "Library", icon: BookOpen },
  { id: "local", label: "Local Models", icon: Cpu },
  { id: "cloud", label: "Cloud & Funds", icon: Cloud },
  { id: "general", label: "General", icon: Settings },
];

class AppErrorBoundary extends Component<
  { children: ReactNode },
  { error: string | null }
> {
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
        <div
          role="alert"
          className="flex h-full w-full flex-col items-center justify-center gap-3 p-6 text-center"
          style={{ background: "var(--bg-canvas)", color: "var(--text-primary)" }}
        >
          <CloakTileLogo size={36} />
          <h1 className="text-[16px] font-semibold">Something went wrong in Regents Cloak</h1>
          <p className="max-w-md text-[12.5px]" style={{ color: "var(--text-secondary)" }}>
            {this.state.error}
          </p>
          <button
            type="button"
            className="cloak-btn-primary"
            onClick={() => {
              this.setState({ error: null });
              window.location.reload();
            }}
          >
            Reload Cloak
          </button>
        </div>
      );
    }
    return this.props.children;
  }
}

export function App() {
  const windowKind =
    typeof window !== "undefined"
      ? new URLSearchParams(window.location.search).get("window")
      : null;

  if (windowKind === "quickbar") {
    return (
      <AppErrorBoundary>
        <QuickBarWindow />
      </AppErrorBoundary>
    );
  }
  if (windowKind === "traypanel") {
    return <TrayPanelWindow />;
  }
  if (windowKind === "tripwire") {
    return (
      <AppErrorBoundary>
        <TripwireHudWindow />
      </AppErrorBoundary>
    );
  }
  if (windowKind === "permission") {
    return (
      <AppErrorBoundary>
        <PermissionPromptHudWindow />
      </AppErrorBoundary>
    );
  }
  if (windowKind === "commandwheel") {
    return (
      <AppErrorBoundary>
        <CommandWheelWindow />
      </AppErrorBoundary>
    );
  }

  return (
    <AppErrorBoundary>
      <MainShell />
    </AppErrorBoundary>
  );
}

function MainShell() {
  const [section, setSection] = useState<NavSection>("apps");
  const [state, setState] = useState<AppStateSnapshot | null>(null);
  const [tools, setTools] = useState<DetectedCodingTool[]>([]);
  const [apps, setApps] = useState<ConnectedAppDto[]>([]);
  const [activity, setActivity] = useState<ActivityEntryDto[]>([]);
  const [localServers, setLocalServers] = useState<DiscoveredLocalServerDto[]>([]);
  const [ragFolders, setRagFolders] = useState<RagFolderDto[]>([]);
  const [credentialsStatus, setCredentialsStatus] =
    useState<ProviderCredentialsStatusDto | null>(null);
  const [phase3Status, setPhase3Status] = useState<Phase3RuntimeStatusDto | null>(
    null
  );
  const [shieldedDev, setShieldedDev] =
    useState<ShieldedWalletDevStatusDto | null>(null);
  const history = useChatHistory();
  const [theme, setTheme] = useState<"system" | "light" | "dark">("system");
  const [statusMessage, setStatusMessage] = useState("");
  const [loadError, setLoadError] = useState<string | null>(null);
  const [browserQuickBarOpen, setBrowserQuickBarOpen] = useState(false);
  const [browserTripwireOpen, setBrowserTripwireOpen] = useState(false);
  const [browserPermissionOpen, setBrowserPermissionOpen] = useState(false);
  const [browserCommandWheelOpen, setBrowserCommandWheelOpen] = useState(false);
  const [tourOpen, setTourOpen] = useState(false);
  const [checkUpdates, setCheckUpdates] = useState(false);
  const [trustProofsRequestSeq, setTrustProofsRequestSeq] = useState(0);
  const [chatRequest, setChatRequest] = useState<ChatOpenRequest | null>(null);
  const [appsTabRequest, setAppsTabRequest] = useState<{
    tab: AppsViewTab;
    seq: number;
  } | null>(null);
  const [libraryTabRequest, setLibraryTabRequest] = useState<{
    tab: LibraryTab;
    seq: number;
  } | null>(null);
  const mainRef = useRef<HTMLElement | null>(null);
  const toastTimerRef = useRef<number | null>(null);

  const announce = useCallback((msg: string) => {
    if (toastTimerRef.current !== null) {
      window.clearTimeout(toastTimerRef.current);
    }
    setStatusMessage("");
    window.requestAnimationFrame(() => {
      setStatusMessage(msg);
      toastTimerRef.current = window.setTimeout(() => {
        setStatusMessage("");
        toastTimerRef.current = null;
      }, 3200);
    });
  }, []);

  useEffect(() => {
    return () => {
      if (toastTimerRef.current !== null) {
        window.clearTimeout(toastTimerRef.current);
      }
    };
  }, []);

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
      const [snap, detected, connected, recent, servers, folders, creds, p3, swDev] =
        await Promise.all([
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
      setState(snap);
      setTools(detected);
      setApps(connected);
      setActivity(recent);
      setLocalServers(servers);
      setRagFolders(folders);
      if (creds) setCredentialsStatus(creds);
      if (p3) setPhase3Status(p3);
      if (swDev) setShieldedDev(swDev);
    } catch (err) {
      setLoadError(err instanceof Error ? err.message : String(err));
    }
  }, []);

  // Once, on the first launch, as on the Mac (`RegentsCloakApp.swift:1055`). Decided while
  // rendering, so the tour arrives with the first screen and never a moment after it.
  const [tourOffered, setTourOffered] = useState(false);
  if (state && !state.welcomed && !tourOffered) {
    setTourOffered(true);
    setTourOpen(true);
  }

  useEffect(() => {
    if (tourOffered) cloakIpc.markWelcomed().then(setState, (err) => announce(String(err)));
  }, [tourOffered, announce]);

  useEffect(() => {
    let active = true;
    void refreshAll();
    let unlisten: (() => void) | undefined;
    void cloakIpc
      .onStateChanged((snap) => {
        if (!active) return;
        setState(snap);
        void Promise.all([
          cloakIpc.detectCodingTools(),
          cloakIpc.listConnectedApps(),
          cloakIpc.listRecentActivity(),
        ])
          .then(([detected, connected, recent]) => {
            if (!active) return;
            setTools(detected);
            setApps(connected);
            setActivity(recent);
          })
          .catch(() => {});
      })
      .then((fn) => {
        if (active) unlisten = fn;
        else fn();
      });
    return () => {
      active = false;
      unlisten?.();
    };
  }, [refreshAll]);

  // The Quick Bar's Open in Chat, as on the Mac (`QuickPrompt.swift:776`).
  useEffect(() => {
    let current = true;
    let stop = () => {};
    void cloakIpc
      .onChatCompose((text) => {
        setChatRequest({ kind: "compose", text });
        setSection("chat");
      })
      .then((unlisten) => {
        if (current) stop = unlisten;
        else unlisten();
      });
    return () => {
      current = false;
      stop();
    };
  }, []);

  // The tray's screens, the tray panel's "Try a cloud model…", and Tor started or stopped
  // from the tray, as on the Mac (`Menu.swift:333`, `MenuPanel.swift:735`).
  useEffect(() => {
    let current = true;
    const stops: (() => void)[] = [];
    const keep = (unlisten: () => void) => {
      if (current) stops.push(unlisten);
      else unlisten();
    };
    void cloakIpc
      .onOpenScreen((screen) => {
        if (screen === "tour") setTourOpen(true);
        else if (screen === "updates") {
          setSection("general");
          setCheckUpdates(true);
        } else if (screen === "trust-proofs") {
          setSection("general");
          setTrustProofsRequestSeq((n) => n + 1);
        } else if (screen === "activity") {
          setSection("apps");
          setAppsTabRequest((prev) => ({ tab: "activity", seq: (prev?.seq ?? 0) + 1 }));
        } else if (screen === "voice") {
          setSection("library");
          setLibraryTabRequest((prev) => ({ tab: "voice", seq: (prev?.seq ?? 0) + 1 }));
        } else if (screen === "library") {
          setSection("library");
          setLibraryTabRequest((prev) => ({ tab: "library", seq: (prev?.seq ?? 0) + 1 }));
        } else {
          setSection(screen);
        }
      })
      .then(keep);
    void cloakIpc
      .onChatNew((route) => {
        setChatRequest({ kind: "new", route });
        setSection("chat");
      })
      .then(keep);
    void cloakIpc
      .onTorChanged(() => {
        cloakIpc.getPhase3RuntimeStatus().then(setPhase3Status, () => {});
        cloakIpc.getProviderCredentialsStatus().then(setCredentialsStatus, () => {});
      })
      .then(keep);
    return () => {
      current = false;
      stops.forEach((stop) => stop());
    };
  }, []);

  useEffect(() => {
    const root = document.documentElement;
    if (theme === "system") {
      root.removeAttribute("data-theme");
    } else {
      root.setAttribute("data-theme", theme);
    }
  }, [theme]);

  useEffect(() => {
    const label =
      section === "shieldedWallet"
        ? "Shielded Wallet"
        : NAV_ITEMS.find((n) => n.id === section)?.label ?? "Regents Cloak";
    document.title = `${label} · Regents Cloak`;
  }, [section]);

  const handleToggleShieldedWalletDev = async (enabled: boolean) => {
    try {
      const next = await shieldedWalletIpc.setDevEnabled(enabled);
      setShieldedDev(next);
      if (!next.enabled && section === "shieldedWallet") {
        setSection("general");
      }
      announce(
        next.enabled
          ? "Shielded Wallet (Dev) enabled in sidebar"
          : "Shielded Wallet (Dev) hidden"
      );
    } catch (err) {
      announce(String(err));
    }
  };

  const handleSelectProfile = async (profile: SecurityProfile) => {
    try {
      const next = await cloakIpc.setSecurityProfile(profile);
      setState(next);
      shieldedWalletIpc.devStatus().then(setShieldedDev, () => {});
      announce(`Allowed connections set to ${SECURITY_PROFILE_META[profile].title}`);
    } catch (err) {
      announce(String(err));
    }
  };

  const handleApplyPreset = async (preset: FirewallPreset) => {
    try {
      const next = await cloakIpc.applyFirewallPreset(preset);
      setState(next);
      announce(`Cloak Firewall set to ${preset}`);
    } catch (err) {
      announce(String(err));
    }
  };

  const handleUpdateRule = async (patch: FirewallRulePatch) => {
    try {
      const next = await cloakIpc.updateFirewallRule(patch);
      setState(next);
      // Boundless is ready by a different test with the Tor switch on or off.
      if (patch.tokenTor !== undefined) {
        cloakIpc.getProviderCredentialsStatus().then(setCredentialsStatus, () => {});
      }
    } catch (err) {
      announce(String(err));
    }
  };

  const handleUpdateSpend = async (patch: SpendPolicyPatch) => {
    try {
      const next = await cloakIpc.updateSpendPolicy(patch);
      setState(next);
    } catch (err) {
      announce(String(err));
    }
  };

  const handleSetPaused = async (paused: boolean) => {
    try {
      const next = await cloakIpc.setDoorPaused(paused);
      setState(next);
      announce(paused ? "Connected apps paused" : "Connected apps resumed");
    } catch (err) {
      announce(String(err));
    }
  };

  const handleSetLocalVoiceAutoSpeak = async (enabled: boolean) => {
    try {
      const next = await cloakIpc.setLocalVoiceAutoSpeak(enabled);
      setState(next);
      announce(enabled ? "New replies will be read aloud" : "New replies won’t be read aloud");
    } catch (err) {
      announce(String(err));
    }
  };

  const handleSetVeniceAllTiers = async (on: boolean) => {
    try {
      setState(await cloakIpc.setVeniceAllTiers(on));
      announce(on ? "Venice Anonymous models shown" : "Venice Anonymous models hidden");
    } catch (err) {
      announce(String(err));
    }
  };

  const handleSetProofFreshness = async (freshness: ProofFreshness) => {
    try {
      setState(await cloakIpc.setProofFreshness(freshness));
      announce("NEAR hardware check saved");
    } catch (err) {
      announce(String(err));
    }
  };

  const handleRestoreDefaults = async () => {
    try {
      setState(await cloakIpc.restoreDefaults());
      announce("Settings restored");
    } catch (err) {
      announce(String(err));
    }
    await refreshRagFolders();
  };

  const handleSetResponseEffort = async (effort: ResponseEffort) => {
    try {
      setState(await cloakIpc.setResponseEffort(effort));
    } catch (err) {
      announce(String(err));
    }
  };

  const handleSetDefaultRoute = async (route: DoorRoute, smartAutoFailover?: boolean) => {
    try {
      const next = await cloakIpc.setDefaultRoute(route, smartAutoFailover);
      setState(next);
    } catch (err) {
      announce(String(err));
    }
  };

  const handleOpenQuickBar = async () => {
    if (isTauriRuntime()) {
      try {
        await cloakIpc.toggleQuickBar();
      } catch (err) {
        announce(String(err));
      }
    } else {
      setBrowserQuickBarOpen((v) => !v);
    }
  };

  const handlePreviewTripwire = async () => {
    if (isTauriRuntime()) {
      try {
        await cloakIpc.previewTripwireHud();
      } catch (err) {
        announce(String(err));
      }
    } else {
      setBrowserTripwireOpen(true);
    }
  };

  const handlePreviewPermissionHud = async () => {
    if (isTauriRuntime()) {
      try {
        await parityIpc.previewPermissionHud();
      } catch (err) {
        announce(String(err));
      }
    } else {
      setBrowserPermissionOpen(true);
    }
  };

  const openChat = (route: ShortcutRoute | null) => {
    setChatRequest({ kind: "new", route });
    setSection("chat");
  };

  /** Ctrl+S, the Mac's Start or Pause Cloak: starts or stops the Sealed VM. */
  const handleToggleSealedVm = async () => {
    const running = phase3Status?.vmState === "running";
    // The Mac greys out Start Cloak while no cloud is allowed.
    if (!running && state?.securityProfile === "localOnly") {
      announce("The Sealed VM needs zkAPI only or Cloud allowed");
      return;
    }
    if (!running) announce("Starting the Sealed VM…");
    try {
      const next = running ? await cloakIpc.stopZkapiVm() : await cloakIpc.startZkapiVm();
      setPhase3Status(next);
      announce(running ? "Sealed VM stopped" : "Sealed VM started");
    } catch (err) {
      announce(String(err));
    }
  };

  /** Chat's Start Again beside a stop (the Mac's `Fix.start`): starts the part that stopped. */
  const handleStartAgain = async (part: StopPart) => {
    try {
      setPhase3Status(part === "tor" ? await cloakIpc.startTorDaemon() : await cloakIpc.startZkapiVm());
      announce(part === "tor" ? "Tor started" : "Sealed VM started");
    } catch (err) {
      // A stop with a name shows beside its fix again; anything else is said as it came.
      const refreshed = await cloakIpc.getPhase3RuntimeStatus();
      setPhase3Status(refreshed);
      const stop = part === "tor" ? refreshed.torStop : refreshed.vmStop;
      announce(stop ? stop.title : String(err));
    }
  };

  /** The start under way or stopping, so the next one begins after it (`Chat.canAutoStart`). */
  const cloakStarts = useRef<Promise<unknown>>(Promise.resolve());

  /**
   * Starts Tor, then the Sealed VM: Chat's start before a send that needs Cloak (the Mac's
   * `Chat.startThen`), and the Start beside a closed door in Connected Apps. Chat's Stop (`stop`)
   * starts nothing more and, once the part starting has started, stops what this start brought up,
   * the Sealed VM first, as the Mac's Pause during a start (`Chat.stopAutoStart`).
   */
  const handleStartCloak = (stop?: AbortSignal): Promise<void> => {
    const run = cloakStarts.current.then(async () => {
      let torStarted = false;
      let vmStarted = false;
      try {
        let status = await cloakIpc.getPhase3RuntimeStatus();
        if (status.torState !== "running" && !stop?.aborted) {
          status = await cloakIpc.startTorDaemon();
          torStarted = true;
        }
        if (status.vmState !== "running" && !stop?.aborted) {
          status = await cloakIpc.startZkapiVm();
          vmStarted = true;
        }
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
      case "quickBar":
        await handleOpenQuickBar();
        break;
      case "newLocalChat":
        openChat("local");
        break;
      case "newCloudChat":
        if (profile === "localOnly") {
          setSection("general");
          announce("Cloud Chat is disabled in Local only");
        } else {
          openChat(profile === "anonCloud" ? "zkapi" : "near");
        }
        break;
      case "voiceNote":
        setSection("library");
        setLibraryTabRequest((prev) => ({ tab: "voice", seq: (prev?.seq ?? 0) + 1 }));
        break;
      case "profileLocalOnly":
        await handleSelectProfile("localOnly");
        break;
      case "profileAnonOnly":
        await handleSelectProfile("anonCloud");
        break;
      case "profileAllModes":
        await handleSelectProfile("privateCloud");
        break;
      case "togglePauseApps":
        await handleSetPaused(!paused);
        break;
      case "scrubClipboard":
        try {
          const res = await cloakIpc.scrubClipboardSecrets();
          announce(
            res.scrubbedCount > 0
              ? `Scrubbed ${res.scrubbedCount} secret${res.scrubbedCount === 1 ? "" : "s"} from clipboard.`
              : "Clipboard clean — no secrets detected.",
          );
        } catch (err) {
          announce(String(err));
        }
        break;
      case "testSecretBlock":
        try {
          await parityIpc.runSecretFirewallDemo();
          setSection("apps");
          setAppsTabRequest((prev) => ({ tab: "activity", seq: (prev?.seq ?? 0) + 1 }));
          announce("Test secret blocked locally.");
        } catch (err) {
          announce(String(err));
        }
        break;
      case "liveActivity":
        setSection("apps");
        setAppsTabRequest((prev) => ({ tab: "activity", seq: (prev?.seq ?? 0) + 1 }));
        break;
      case "trustProofs":
        setSection("general");
        setTrustProofsRequestSeq((n) => n + 1);
        break;
      case "connectedApps":
        setSection("apps");
        setAppsTabRequest((prev) => ({ tab: "apps", seq: (prev?.seq ?? 0) + 1 }));
        break;
      case "cloudAndFunds":
        setSection("cloud");
        break;
      case "library":
        setSection("library");
        setLibraryTabRequest((prev) => ({ tab: "library", seq: (prev?.seq ?? 0) + 1 }));
        break;
      case "settings":
        setSection("general");
        break;
    }
  };

  const onShortcut = useEffectEvent((e: KeyboardEvent) => {
    if (e.altKey && e.shiftKey && !e.ctrlKey && !e.metaKey && e.code === "Space") {
      e.preventDefault();
      if (isTauriRuntime()) {
        void cloakIpc.toggleCommandWheel();
      } else {
        setBrowserCommandWheelOpen((v) => !v);
      }
      return;
    }
    const shortcut = shortcutFor(e);
    // An open dialog keeps the keyboard; on Chat, Chat's own Ctrl+N starts the new chat.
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

  const cycleTheme = () => {
    setTheme((prev) =>
      prev === "system" ? "dark" : prev === "dark" ? "light" : "system"
    );
  };

  if (!state) {
    if (loadError) {
      return (
        <div
          role="alert"
          className="flex h-full flex-col items-center justify-center gap-3 p-6 text-center"
          style={{ color: "var(--text-primary)" }}
        >
          <CloakTileLogo size={36} />
          <p className="text-[14px] font-semibold">Cloak couldn’t load its settings</p>
          <p className="max-w-md text-[12.5px]" style={{ color: "var(--text-secondary)" }}>
            {loadError}
          </p>
          <button
            type="button"
            className="cloak-btn-primary"
            onClick={() => {
              setLoadError(null);
              void refreshAll();
            }}
          >
            Try again
          </button>
        </div>
      );
    }
    return (
      <div className="flex h-full items-center justify-center text-[13px]" style={{ color: "var(--text-secondary)" }}>
        Loading Regents Cloak…
      </div>
    );
  }

  return (
    <div className="flex h-full w-full overflow-hidden" style={{ background: "var(--bg-canvas)" }}>
      <a href="#main-content" className="skip-link">
        Skip to main content
      </a>

      {/* Windows 11 Mica Sidebar */}
      <aside
        aria-label="Primary navigation"
        className="flex w-[180px] sm:w-[224px] shrink-0 flex-col justify-between p-3 select-none"
        style={{
          background: "var(--bg-mica)",
          borderRight: "1px solid var(--border-hairline)",
        }}
      >
        <div className="space-y-4">
          {/* Brand Header */}
          <div className="flex items-center justify-between gap-2 px-1.5 pt-1">
            <div className="flex items-center gap-2.5 min-w-0">
              <CloakTileLogo size={28} />
              <div className="min-w-0">
                <p className="truncate text-[13.5px] font-semibold tracking-tight leading-tight">
                  Regents&nbsp;Cloak
                </p>
                <p className="text-[11px] tabular-nums" style={{ color: "var(--text-muted)" }}>
                  v0.7.3 · {platformLabel(state.platform)}
                </p>
              </div>
            </div>

            <button
              type="button"
              onClick={cycleTheme}
              aria-label={`Appearance: ${theme}. Click to switch theme`}
              title={`Theme: ${theme}`}
              className="inline-flex h-7 w-7 items-center justify-center rounded-[6px] cursor-pointer transition-colors duration-150 hover:bg-[var(--bg-hover)]"
              style={{ color: "var(--text-secondary)" }}
            >
              {theme === "dark" ? (
                <Moon aria-hidden="true" className="h-3.5 w-3.5" />
              ) : (
                <Sun aria-hidden="true" className="h-3.5 w-3.5" />
              )}
            </button>
          </div>

          {/* Primary Pillars (+ dev-gated Shielded Wallet when enabled) */}
          <nav aria-label="Cloak sections" className="space-y-0.5">
            {[
              ...NAV_ITEMS.slice(0, 5),
              ...(shieldedDev?.enabled
                ? [{ id: "shieldedWallet" as const, label: "Shielded Wallet", icon: Lock }]
                : []),
              ...NAV_ITEMS.slice(5),
            ].map((item) => {
              const Icon = item.icon;
              const active = section === item.id;
              return (
                <button
                  key={item.id}
                  type="button"
                  aria-current={active ? "page" : undefined}
                  onClick={() => {
                    setSection(item.id);
                    mainRef.current?.scrollTo({ top: 0 });
                  }}
                  className="flex w-full items-center gap-2.5 rounded-[7px] px-2.5 py-2 text-[13px] font-medium cursor-pointer"
                  style={
                    active
                      ? {
                          background: "var(--bg-active)",
                          color: "var(--text-primary)",
                        }
                      : {
                          background: "transparent",
                          color: "var(--text-secondary)",
                        }
                  }
                >
                  <Icon
                    aria-hidden="true"
                    className="h-4 w-4 shrink-0"
                    style={{
                      color: active ? "var(--text-primary)" : "var(--text-muted)",
                    }}
                  />
                  <span className="truncate">{item.label}</span>
                </button>
              );
            })}
          </nav>
        </div>

        {/* Footer: Live Gateway Pill + Security Profile Badge */}
        <div
          className="rounded-[8px] p-2.5 space-y-2 text-[11.5px]"
          style={{
            background: "var(--bg-card)",
            border: "1px solid var(--border-hairline)",
          }}
        >
          <div className="flex items-center justify-between gap-1.5">
            <span className="inline-flex items-center gap-1.5 font-medium">
              <span
                aria-hidden="true"
                className="h-2 w-2 rounded-full"
                style={{
                  background: state.doorPaused
                    ? "var(--status-amber)"
                    : state.door.state === "open"
                      ? "var(--status-green)"
                      : "var(--status-red)",
                }}
              />
              <span>
                {state.doorPaused ? "Apps paused" : state.door.state === "open" ? "Apps ready" : "Apps stopped"}
              </span>
            </span>
            <code
              className="font-mono-cloak tabular-nums text-[10.5px]"
              style={{ color: "var(--text-muted)" }}
            >
              :{state.doorPort}
            </code>
          </div>

          <div
            className="flex items-center justify-between gap-1 pt-1.5 text-[11px]"
            style={{
              borderTop: "1px solid var(--border-hairline)",
              color: "var(--text-secondary)",
            }}
          >
            <span className="inline-flex items-center gap-1 truncate">
              <ShieldCheck
                aria-hidden="true"
                className="h-3.5 w-3.5 shrink-0"
                style={{ color: "var(--status-green)" }}
              />
              <span className="truncate">
                {SECURITY_PROFILE_META[state.securityProfile].title}
              </span>
            </span>
            <span
              className="shrink-0 font-semibold capitalize"
              style={{
                color:
                  state.firewallLevel === "custom"
                    ? "var(--status-amber)"
                    : "var(--text-primary)",
              }}
            >
              {state.firewallLevel}
            </span>
          </div>
        </div>
      </aside>

      {/* Main Content Area */}
      <main
        id="main-content"
        ref={mainRef}
        tabIndex={-1}
        className="min-w-0 flex-1 overflow-y-auto px-6 py-5"
      >
        {(section === "general" || section === "chat") && history.error && (
          <p role="alert" className="mb-3 text-sm">{history.error}</p>
        )}
        {section === "general" && (
          <GeneralView
            state={state}
            ragFolders={ragFolders}
            saveChatHistory={history.saving}
            historyBusy={history.busy}
            onStateUpdated={setState}
            onChangeSaveChatHistory={async (v) => {
              if (await history.change(v)) announce(v ? "New chat messages will be saved" : "Saved chat history deleted");
            }}
            onChangeLocalVoiceAutoSpeak={handleSetLocalVoiceAutoSpeak}
            onSelectProfile={handleSelectProfile}
            onSelectPreset={handleApplyPreset}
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
            state={state}
            tools={tools}
            apps={apps}
            activity={activity}
            requestedTab={appsTabRequest}
            onRefreshAll={refreshAll}
            onApplyPreset={handleApplyPreset}
            onUpdateRule={handleUpdateRule}
            onUpdateSpend={handleUpdateSpend}
            onSetPaused={handleSetPaused}
            onSetDefaultRoute={handleSetDefaultRoute}
            onPreviewTripwire={handlePreviewTripwire}
            onPreviewPermissionHud={handlePreviewPermissionHud}
            onOpenFunds={() => setSection("cloud")}
            phase3Status={phase3Status}
            onStartCloak={handleStartCloak}
            onAnnounce={announce}
          />
        )}

        {section === "library" && (
          <Suspense fallback={<p role="status">Opening Library…</p>}>
            <LibraryView
              folders={ragFolders}
              refresh={refreshRagFolders}
              localModel={state.defaultModel}
              requestedTab={libraryTabRequest}
              onOpenInChat={(text) => {
                setChatRequest({ kind: "compose", text });
                setSection("chat");
              }}
              onAnnounce={announce}
            />
          </Suspense>
        )}

        {section === "workspaceTools" && (
          <Suspense fallback={<p role="status">Opening Voice &amp; media…</p>}>
            <WindowsWorkspaceTools
              folders={ragFolders}
              onOpenInChat={(text) => {
                setChatRequest({ kind: "compose", text });
                setSection("chat");
              }}
            />
          </Suspense>
        )}

        {section === "websites" && (
          <Suspense fallback={<p role="status">Opening Websites…</p>}>
            <WebsitesView localModel={state.defaultModel} />
          </Suspense>
        )}

        {section === "chat" && (
          <ChatView
            history={history}
            state={state}
            localServers={localServers}
            ragFolders={ragFolders}
            credentialsStatus={credentialsStatus}
            phase3Status={phase3Status}
            onRefreshState={refreshAll}
            onStateUpdated={setState}
            onRefreshLocalServers={refreshLocalServers}
            onUpdateRule={handleUpdateRule}
            onSetResponseEffort={handleSetResponseEffort}
            onOpenGeneral={() => setSection("general")}
            onOpenConnectedApps={() => {
              setAppsTabRequest((prev) => ({ tab: "apps", seq: (prev?.seq ?? 0) + 1 }));
              setSection("apps");
            }}
            onOpenLiveTraffic={() => {
              setAppsTabRequest((prev) => ({ tab: "activity", seq: (prev?.seq ?? 0) + 1 }));
              setSection("apps");
            }}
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
            state={state}
            localServers={localServers}
            ragFolders={ragFolders}
            onRefreshServers={refreshLocalServers}
            onRefreshRag={refreshRagFolders}
            onStateUpdated={setState}
            onAnnounce={announce}
          />
        )}

        {section === "shieldedWallet" && shieldedDev?.enabled && (
          <Suspense fallback={<p role="status">Opening Shielded Wallet…</p>}>
            <ShieldedWalletView
              onOpenPrivateCloud={() => setSection("cloud")}
              onOpenGeneral={() => setSection("general")}
              onAnnounce={announce}
            />
          </Suspense>
        )}

        {section === "cloud" && (
          <PrivateCloudView
            state={state}
            chats={history.chats}
            phase3Status={phase3Status}
            onStateUpdated={setState}
            onPhase3StatusUpdated={setPhase3Status}
            onCredentialsUpdated={setCredentialsStatus}
            onUpdateRule={handleUpdateRule}
            onSetVeniceAllTiers={handleSetVeniceAllTiers}
            onSetProofFreshness={handleSetProofFreshness}
            onOpenGeneral={() => setSection("general")}
            onOpenChat={(chatId) => {
              history.select(chatId);
              setSection("chat");
            }}
            onAnnounce={announce}
          />
        )}
      </main>

      <ClipboardGuardToast onAnnounce={announce} />

      {/* Polite Screen-Reader & Visual Toast Status Region */}
      <div role="status" aria-live="polite" className="fixed bottom-4 right-6 z-40 pointer-events-none">
        {statusMessage && (
          <div
            className="rounded-[8px] px-3 py-1.5 text-[12px] font-medium"
            style={{
              background: "var(--cta-bg)",
              color: "var(--cta-text)",
              boxShadow: "var(--shadow-float)",
            }}
          >
            {statusMessage}
          </div>
        )}
      </div>

      {tourOpen && (
        <WelcomeTour
          state={state}
          tools={tools}
          localServers={localServers}
          boundless={Boolean(credentialsStatus?.senderSidecarAvailable)}
          onSelectProfile={handleSelectProfile}
          onOpenLocalChat={() => {
            setTourOpen(false);
            openChat("local");
          }}
          onOpen={(destination) => {
            setTourOpen(false);
            setSection(destination);
          }}
          onOpenQuickBar={() => {
            setTourOpen(false);
            void handleOpenQuickBar();
          }}
          onClose={() => setTourOpen(false)}
        />
      )}

      {/* Browser-Only Floating Previews for Quick Bar & Tripwire HUD */}
      {browserQuickBarOpen && (
        <div
          className="fixed inset-0 z-50 flex items-center justify-center p-4"
          style={{ background: "rgba(10,10,10,0.35)" }}
          onMouseDown={(e) => {
            if (e.target === e.currentTarget) setBrowserQuickBarOpen(false);
          }}
        >
          <div className="h-[420px] w-[640px] max-w-full">
            <QuickBarWindow
              onCloseBrowserPreview={() => setBrowserQuickBarOpen(false)}
            />
          </div>
        </div>
      )}

      {browserTripwireOpen && (
        <div className="fixed right-4 bottom-4 z-50 h-[170px] w-[440px] max-w-[calc(100vw-2rem)]">
          <TripwireHudWindow
            onResolvedBrowserPreview={(decision: TripwireDecision) => {
              setBrowserTripwireOpen(false);
              announce(`Tripwire decision: ${decision}`);
            }}
          />
        </div>
      )}

      {browserPermissionOpen && (
        <div className="fixed right-4 bottom-4 z-50 w-[440px] max-w-[calc(100vw-2rem)]">
          <PermissionPromptHudWindow
            onResolvedBrowserPreview={(decision: ContextPermissionDecision) => {
              setBrowserPermissionOpen(false);
              announce(
                decision.allowed
                  ? `Permission allowed (${decision.duration ?? "once"})`
                  : "Permission denied"
              );
            }}
          />
        </div>
      )}

      {browserCommandWheelOpen && (
        <div
          className="fixed inset-0 z-50 flex items-center justify-center p-4"
          style={{ background: "rgba(10,10,10,0.22)" }}
          onMouseDown={(e) => {
            if (e.target === e.currentTarget) setBrowserCommandWheelOpen(false);
          }}
        >
          <div className="h-[464px] w-[464px] max-w-full">
            <CommandWheelWindow
              onCloseBrowserPreview={() => setBrowserCommandWheelOpen(false)}
              onBrowserAction={handleBrowserWheelAction}
            />
          </div>
        </div>
      )}
    </div>
  );
}

export default App;
