import type { KeyboardEvent as ReactKeyboardEvent } from "react";
import type { DoorRoute, SecurityProfile } from "../types/cloak";

export type CloakSphere = "chat" | "local" | "cloud" | "apps" | "privateFunds" | "localWork" | "regents" | "settings";
export type OperationalSphere = Exclude<CloakSphere, "settings">;
export type LocalWorkTab = "darkbloom" | "antseed" | "taskmarket" | "arkhai" | "yukon" | "pearl";
export const LOCAL_WORK_TABS: readonly LocalWorkTab[] = ["darkbloom", "antseed", "taskmarket", "arkhai", "yukon", "pearl"];
export type LocalPillar = "models" | "swarm" | "files" | "voiceMedia" | "inboxProfile" | "secretsBroker" | "offlinePacks";
export type LocalPage = "models" | "swarm" | "library" | "websites" | "voice" | "inbox" | "aiProfile" | "memoryProjects" | "secretsBroker" | "datasets" | "archive" | "localAccess" | "overview";
export type CloudProviderTab =
  | "wallets" | "near" | "phala" | "boundless" | "venice" | "surplus" | "pearl"
  | "prime_inference" | "openrouter" | "engy" | "deepinfra" | "akashml"
  | "malibu" | "chutes" | "orbio" | "opengradient" | "zkapi";
export type SettingsTab = "preferences" | "status" | "advanced" | "feedback";
export const REGENTS_SLUGS = [
  "gallery",
  "today",
  "keyfleet",
  "patchbay",
  "siwa",
  "autolaunch",
  "techtree",
  "chainagent",
  "defend",
  "protocol",
  "mobile",
] as const;
export type RegentsSlug = (typeof REGENTS_SLUGS)[number];
export interface ReturnLink { sphere: CloakSphere; localPage?: LocalPage; localWorkTab?: LocalWorkTab; cloudTab?: CloudProviderTab; label: string; }
export interface SphereMeta { id: CloakSphere; railLabel: string; fullTitle: string; shortcutHint: string; }
export interface ScreenDestination {
  sphere: CloakSphere;
  localPage?: LocalPage;
  cloudTab?: CloudProviderTab;
  appsTab?: "apps" | "agentHome" | "activity" | "permissions";
  localWorkTab?: LocalWorkTab;
  regentsSlug?: RegentsSlug;
  settingsTab?: SettingsTab;
  openTrustProofs?: boolean;
  openTour?: boolean;
  checkUpdates?: boolean;
}

export const OPERATIONAL_SPHERES: readonly SphereMeta[] = (
  [
    ["chat", "Chat", "Chat", "Ctrl+Alt+1"], ["local", "Local", "Local", "Ctrl+Alt+2"],
    ["cloud", "Cloud", "Cloud AI", "Ctrl+Alt+3"], ["apps", "Apps", "Connected Apps", "Ctrl+Alt+4"],
    ["privateFunds", "Private", "Private Funds", "Ctrl+Alt+5"], ["localWork", "Work", "Local Work", "Ctrl+Alt+6"],
    ["regents", "Regents", "Regents", "Ctrl+Alt+7"],
  ] as const
).map(([id, railLabel, fullTitle, shortcutHint]) => ({ id, railLabel, fullTitle, shortcutHint }));

export const SETTINGS_SPHERE_META: SphereMeta = { id: "settings", railLabel: "Settings", fullTitle: "Settings", shortcutHint: "Ctrl+," };

export const sphereFullTitle = (sphere: CloakSphere): string =>
  sphere === "settings" ? SETTINGS_SPHERE_META.fullTitle : (OPERATIONAL_SPHERES.find((s) => s.id === sphere)?.fullTitle ?? "Regents Cloak");

export const updatesPausedTitle = (profile: SecurityProfile): string =>
  profile === "localOnly" ? "Updates paused in Local-only Mode" : profile === "anonCloud" ? "Updates paused in Anon-only mode" : "Updates paused";

const pillar = (id: LocalPillar, label: string, subPages: ReadonlyArray<[LocalPage, string]>) =>
  ({ id, label, defaultPage: subPages[0][0], subPages: subPages.map(([pid, plabel]) => ({ id: pid, label: plabel })) });
export const LOCAL_PILLARS: ReadonlyArray<{ id: LocalPillar; label: string; defaultPage: LocalPage; subPages: ReadonlyArray<{ id: LocalPage; label: string }> }> = [
  pillar("models", "Models", [["models", "Models"]]),
  pillar("swarm", "Swarm", [["swarm", "Swarm"]]),
  pillar("files", "Files", [["library", "Files & Search"], ["websites", "Websites"]]),
  pillar("voiceMedia", "Voice & Media", [["voice", "Voice & Media"]]),
  pillar("inboxProfile", "Inbox & Profile", [["inbox", "Private Inbox"], ["aiProfile", "AI Profile"], ["memoryProjects", "Memory & Projects"]]),
  pillar("secretsBroker", "Secrets & SSH", [["secretsBroker", "Secrets & SSH"]]),
  pillar("offlinePacks", "Offline Packs", [["datasets", "Offline Packs"], ["archive", "Backup & Restore"], ["localAccess", "Local Access"], ["overview", "Summary"]]),
];
export const localPillarsForPlatform = (platform: "windows" | "macos" | "linux") =>
  LOCAL_PILLARS.map((p) => (p.id === "voiceMedia" && platform !== "windows" ? { ...p, label: "Translate", subPages: [{ id: "voice" as LocalPage, label: "Translate" }] } : p));
export const pillarForLocalPage = (page: LocalPage): LocalPillar => LOCAL_PILLARS.find((p) => p.subPages.some((sub) => sub.id === page))?.id ?? "models";

type CloudProviderId = Exclude<CloudProviderTab, "wallets">;
export interface ProviderPlatformSupport { macos: boolean; linux: boolean; windows: boolean; }
export interface ProviderCatalogBinding {
  catalogId: string;
  doorRoute: DoorRoute;
  cloudTab: CloudProviderId | null;
  clientPlatforms: ProviderPlatformSupport;
  runtimePlatforms?: ProviderPlatformSupport;
  hostingPlatforms?: ProviderPlatformSupport;
  desktopUiStatus: "active" | "local" | "pending_workspace";
}
const ALL_OS: ProviderPlatformSupport = { macos: true, linux: true, windows: true };
const MAC_ONLY: ProviderPlatformSupport = { macos: true, linux: false, windows: false };
export const PROVIDER_CATALOG_REGISTRY: readonly ProviderCatalogBinding[] = [
  { catalogId: "local", doorRoute: "local", cloudTab: null, clientPlatforms: ALL_OS, desktopUiStatus: "local" },
  { catalogId: "near", doorRoute: "near", cloudTab: "near", clientPlatforms: ALL_OS, desktopUiStatus: "active" },
  { catalogId: "venice", doorRoute: "venice", cloudTab: "venice", clientPlatforms: ALL_OS, desktopUiStatus: "active" },
  { catalogId: "tempo", doorRoute: "tempo", cloudTab: "boundless", clientPlatforms: ALL_OS, desktopUiStatus: "active" },
  { catalogId: "surplus", doorRoute: "surplus", cloudTab: "surplus", clientPlatforms: ALL_OS, desktopUiStatus: "active" },
  {
    catalogId: "boundless_key",
    doorRoute: "boundless_key",
    cloudTab: null,
    clientPlatforms: ALL_OS,
    desktopUiStatus: "pending_workspace",
  },
  {
    catalogId: "boundless_x402",
    doorRoute: "boundless_x402",
    cloudTab: null,
    clientPlatforms: ALL_OS,
    desktopUiStatus: "pending_workspace",
  },
  { catalogId: "zkapi", doorRoute: "zkapi", cloudTab: "zkapi", clientPlatforms: MAC_ONLY, runtimePlatforms: MAC_ONLY, desktopUiStatus: "active" },
  { catalogId: "prime_inference", doorRoute: "prime_inference", cloudTab: "prime_inference", clientPlatforms: ALL_OS, desktopUiStatus: "active" },
  { catalogId: "openrouter", doorRoute: "openrouter", cloudTab: "openrouter", clientPlatforms: ALL_OS, desktopUiStatus: "active" },
  { catalogId: "engy", doorRoute: "engy", cloudTab: "engy", clientPlatforms: ALL_OS, desktopUiStatus: "active" },
  { catalogId: "deepinfra", doorRoute: "deepinfra", cloudTab: "deepinfra", clientPlatforms: ALL_OS, desktopUiStatus: "active" },
  { catalogId: "akashml", doorRoute: "akashml", cloudTab: "akashml", clientPlatforms: ALL_OS, desktopUiStatus: "active" },
  { catalogId: "malibu", doorRoute: "malibu", cloudTab: "malibu", clientPlatforms: ALL_OS, hostingPlatforms: MAC_ONLY, desktopUiStatus: "active" },
  {
    catalogId: "antseed",
    doorRoute: "antseed",
    cloudTab: null,
    clientPlatforms: ALL_OS,
    hostingPlatforms: MAC_ONLY,
    desktopUiStatus: "pending_workspace",
  },
  { catalogId: "chutes", doorRoute: "chutes", cloudTab: "chutes", clientPlatforms: ALL_OS, desktopUiStatus: "active" },
  { catalogId: "phala", doorRoute: "phala", cloudTab: "phala", clientPlatforms: ALL_OS, desktopUiStatus: "active" },
  { catalogId: "pearl", doorRoute: "pearl", cloudTab: "pearl", clientPlatforms: ALL_OS, desktopUiStatus: "active" },
  { catalogId: "orbio_incognito", doorRoute: "orbio_incognito", cloudTab: "orbio", clientPlatforms: ALL_OS, desktopUiStatus: "active" },
  { catalogId: "orbio_gateway", doorRoute: "orbio_gateway", cloudTab: "orbio", clientPlatforms: ALL_OS, desktopUiStatus: "active" },
  { catalogId: "opengradient_private", doorRoute: "opengradient_private", cloudTab: "opengradient", clientPlatforms: ALL_OS, desktopUiStatus: "active" },
  { catalogId: "opengradient_verified", doorRoute: "opengradient_verified", cloudTab: "opengradient", clientPlatforms: ALL_OS, desktopUiStatus: "active" },
  { catalogId: "blackthorn", doorRoute: "blackthorn", cloudTab: null, clientPlatforms: ALL_OS, desktopUiStatus: "pending_workspace" },
  { catalogId: "gray", doorRoute: "gray", cloudTab: null, clientPlatforms: ALL_OS, desktopUiStatus: "pending_workspace" },
  { catalogId: "dolphin", doorRoute: "dolphin", cloudTab: null, clientPlatforms: ALL_OS, desktopUiStatus: "pending_workspace" },
  { catalogId: "fireworks", doorRoute: "fireworks", cloudTab: null, clientPlatforms: ALL_OS, desktopUiStatus: "pending_workspace" },
  { catalogId: "lutheos", doorRoute: "lutheos", cloudTab: null, clientPlatforms: ALL_OS, desktopUiStatus: "pending_workspace" },
  { catalogId: "morph", doorRoute: "morph", cloudTab: null, clientPlatforms: ALL_OS, desktopUiStatus: "pending_workspace" },
  { catalogId: "fluence", doorRoute: "fluence", cloudTab: null, clientPlatforms: ALL_OS, desktopUiStatus: "pending_workspace" },
  { catalogId: "offrouter", doorRoute: "offrouter", cloudTab: null, clientPlatforms: ALL_OS, desktopUiStatus: "pending_workspace" },
];
const CLOUD_PROVIDERS: ReadonlyArray<readonly [CloudProviderId, string, string]> = [
  ["near", "NEAR AI", "https://cloud.near.ai"], ["phala", "Phala", "https://phala.com"],
  ["boundless", "Boundless", "https://boundless.network"], ["venice", "Venice", "https://venice.ai"],
  ["surplus", "Surplus", "https://surplusintelligence.ai"], ["pearl", "Pearl", "https://platform.pearlresearch.ai"],
  ["prime_inference", "Prime", "https://www.primeintellect.ai"],
  ["openrouter", "OpenRouter", "https://openrouter.ai"], ["engy", "Engy", "https://engy.ai"],
  ["deepinfra", "DeepInfra", "https://deepinfra.com"], ["akashml", "AkashML", "https://akashml.com"],
  ["malibu", "Malibu", "https://malibu.tech"], ["chutes", "Chutes", "https://chutes.ai"],
  ["orbio", "Orbio", "https://www.orbio.so"], ["opengradient", "OpenGradient", "https://opengradient.ai"],
  ["zkapi", "Anon Inference", "https://zkapi.openanonymity.ai"],
];
export const CLOUD_PROVIDER_TABS: ReadonlyArray<{ id: CloudProviderTab; label: string }> = [
  { id: "wallets", label: "Overview" },
  ...CLOUD_PROVIDERS.map(([id, label]) => ({ id, label })),
];
export const CLOUD_PROVIDER_GROUPS: ReadonlyArray<{
  id: string;
  label: string;
  providers: ReadonlyArray<CloudProviderId>;
}> = [
  { id: "anonymous", label: "Anonymous & Unlinkable", providers: ["zkapi"] },
  { id: "attested", label: "Encrypted & Attested", providers: ["near", "phala", "orbio"] },
  {
    id: "zdr",
    label: "Zero-Retention & Oblivious",
    providers: ["opengradient", "venice", "surplus"],
  },
  {
    id: "direct",
    label: "Direct & Gateway",
    providers: [
      "pearl",
      "boundless",
      "engy",
      "openrouter",
      "prime_inference",
      "deepinfra",
      "chutes",
      "akashml",
      "malibu",
    ],
  },
];
export const CLOUD_PROVIDER_URLS = Object.fromEntries(CLOUD_PROVIDERS.map(([id, , url]) => [id, url])) as Record<CloudProviderId, string>;
export const isCloudTabAllowed = (tab: CloudProviderTab, profile: SecurityProfile): boolean =>
  profile !== "localOnly" && (tab === "wallets" || tab === "zkapi" || profile === "privateCloud");
export const allowedCloudTabsForProfile = (profile: SecurityProfile): CloudProviderTab[] =>
  CLOUD_PROVIDER_TABS.map((t) => t.id).filter((id) => isCloudTabAllowed(id, profile));
export function resolveCloudTab(tab: CloudProviderTab, profile: SecurityProfile): CloudProviderTab {
  const allowed = allowedCloudTabsForProfile(profile);
  return allowed.includes(tab) ? tab : (allowed[0] ?? "zkapi");
}

export const SETTINGS_TABS: ReadonlyArray<{ id: SettingsTab; label: string }> = [
  { id: "preferences", label: "Preferences" }, { id: "status", label: "Status & Proofs" },
  { id: "advanced", label: "Advanced" }, { id: "feedback", label: "Feedback" },
];

const LOCAL_MODELS: ScreenDestination = { sphere: "local", localPage: "models" };
const MEMORY_PROJ: ScreenDestination = { sphere: "local", localPage: "memoryProjects" };
const PRIVATE_FUNDS: ScreenDestination = { sphere: "privateFunds" };
const PREFS: ScreenDestination = { sphere: "settings", settingsTab: "preferences" };
const SCREEN_ROUTES = {
  tour: { sphere: "chat", openTour: true }, chat: { sphere: "chat" },
  local: LOCAL_MODELS, "local-models": LOCAL_MODELS, swarm: { sphere: "local", localPage: "swarm" }, library: { sphere: "local", localPage: "library" },
  websites: { sphere: "local", localPage: "websites" }, voice: { sphere: "local", localPage: "voice" },
  inbox: { sphere: "local", localPage: "inbox" }, profile: { sphere: "local", localPage: "aiProfile" },
  projects: MEMORY_PROJ, memory: MEMORY_PROJ, "secrets-broker": { sphere: "local", localPage: "secretsBroker" }, offline: { sphere: "local", localPage: "datasets" },
  cloud: { sphere: "cloud", cloudTab: "wallets" }, zkapi: { sphere: "cloud", cloudTab: "zkapi" }, malibu: { sphere: "cloud", cloudTab: "malibu" },
  apps: { sphere: "apps", appsTab: "apps" }, "agent-home": { sphere: "apps", appsTab: "agentHome" }, agentHome: { sphere: "apps", appsTab: "agentHome" }, proposals: { sphere: "apps", appsTab: "agentHome" }, activity: { sphere: "apps", appsTab: "activity" }, permissions: { sphere: "apps", appsTab: "permissions" },
  privateFunds: PRIVATE_FUNDS, shieldedWallet: PRIVATE_FUNDS,
  arkhai: { sphere: "localWork", localWorkTab: "arkhai" },
  antseed: { sphere: "localWork", localWorkTab: "antseed" },
  "local-work": { sphere: "localWork" },
  darkbloom: { sphere: "localWork", localWorkTab: "darkbloom" },
  taskmarket: { sphere: "localWork", localWorkTab: "taskmarket" },
  yukon: { sphere: "localWork", localWorkTab: "yukon" },
  pearl: { sphere: "localWork", localWorkTab: "pearl" },
  regents: { sphere: "regents", regentsSlug: "gallery" },
  general: PREFS, settings: PREFS, updates: { sphere: "settings", settingsTab: "preferences", checkUpdates: true },
  status: { sphere: "settings", settingsTab: "status" }, "trust-proofs": { sphere: "settings", settingsTab: "status", openTrustProofs: true },
  advanced: { sphere: "settings", settingsTab: "advanced" }, feedback: { sphere: "settings", settingsTab: "feedback" },
} as const satisfies Record<string, ScreenDestination>;
export type ScreenRouteId = keyof typeof SCREEN_ROUTES;
export const SCREEN_ROUTE_IDS = Object.keys(SCREEN_ROUTES) as ScreenRouteId[];
export function resolveScreenRoute(screen: string): ScreenDestination | null {
  if (Object.hasOwn(SCREEN_ROUTES, screen)) return { ...SCREEN_ROUTES[screen as ScreenRouteId] };
  if (screen.startsWith("regents:")) {
    const slug = screen.slice("regents:".length);
    if ((REGENTS_SLUGS as readonly string[]).includes(slug)) return { sphere: "regents", regentsSlug: slug as RegentsSlug };
  }
  return null;
}

export function moveRovingFocus(
  event: ReactKeyboardEvent,
  role: "tab" | "radio" = "tab",
  onSelectIndex?: (index: number) => void,
) {
  const { key, currentTarget } = event;
  if (!["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown", "Home", "End"].includes(key)) return;
  const items = Array.from(currentTarget.querySelectorAll<HTMLButtonElement>(`[role="${role}"]:enabled`));
  const index = items.indexOf(event.target as HTMLButtonElement);
  if (index < 0) return;
  event.preventDefault();
  const delta = key === "ArrowLeft" || key === "ArrowUp" ? -1 : 1;
  const nextIndex = key === "Home" ? 0 : key === "End" ? items.length - 1 : (index + delta + items.length) % items.length;
  items[nextIndex].focus();
  onSelectIndex?.(nextIndex);
}

export const moveTabFocus = (event: ReactKeyboardEvent) => moveRovingFocus(event, "tab");
