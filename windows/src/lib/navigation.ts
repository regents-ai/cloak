import type { SecurityProfile } from "../types/cloak";

/** Top-level operational spheres inside Cloak's single Main Window, plus slim Settings. */
export type CloakSphere = "chat" | "local" | "cloud" | "apps" | "privateFunds" | "localWork" | "settings";
export type OperationalSphere = Exclude<CloakSphere, "settings">;
export type LocalWorkTab = "darkbloom" | "taskmarket";

/** Five top-level pillars inside the Local sphere, matching macOS LocalWorkspaceView.Pillar. */
export type LocalPillar = "models" | "files" | "voiceMedia" | "inboxProfile" | "offlinePacks";
export type LocalPage =
  | "models" | "library" | "websites" | "voice"
  | "inbox" | "aiProfile" | "memoryProjects"
  | "datasets" | "archive" | "localAccess" | "overview";

/** Unified Cloud & Credits sub-tabs, matching macOS SettingsView.CloudProviderTab. */
export type CloudProviderTab = "wallets" | "near" | "boundless" | "venice" | "surplus" | "prime_inference" | "openrouter" | "engy" | "deepinfra" | "akashml" | "chutes" | "zkapi";

/** Slim Settings tabs, matching macOS SettingsView.GeneralSubTab. */
export type SettingsTab = "preferences" | "status" | "advanced" | "feedback";

/** Breadcrumb allowing one-click return after a cross-section jump. */
export interface ReturnLink {
  sphere: CloakSphere;
  localPage?: LocalPage;
  label: string;
}

export interface SphereMeta {
  id: CloakSphere;
  railLabel: string;
  fullTitle: string;
  shortcutHint: string;
}

export const OPERATIONAL_SPHERES: readonly SphereMeta[] = [
  { id: "chat", railLabel: "Chat", fullTitle: "Chat", shortcutHint: "Ctrl+Alt+1" },
  { id: "local", railLabel: "Local", fullTitle: "Local", shortcutHint: "Ctrl+Alt+2" },
  { id: "cloud", railLabel: "Cloud", fullTitle: "Cloud & Credits", shortcutHint: "Ctrl+Alt+3" },
  { id: "apps", railLabel: "Apps", fullTitle: "Connected Apps", shortcutHint: "Ctrl+Alt+4" },
  { id: "privateFunds", railLabel: "Private", fullTitle: "Private Funds", shortcutHint: "Ctrl+Alt+5" },
  { id: "localWork", railLabel: "Work", fullTitle: "Local Work", shortcutHint: "Ctrl+Alt+6" },
];

export const SETTINGS_SPHERE_META: SphereMeta = {
  id: "settings",
  railLabel: "Settings",
  fullTitle: "Settings",
  shortcutHint: "Ctrl+,",
};

export function sphereFullTitle(sphere: CloakSphere): string {
  if (sphere === "settings") return SETTINGS_SPHERE_META.fullTitle;
  return OPERATIONAL_SPHERES.find((s) => s.id === sphere)?.fullTitle ?? "Regents Cloak";
}

export function updatesPausedTitle(profile: SecurityProfile): string {
  if (profile === "localOnly") return "Updates paused in Local-only Mode";
  if (profile === "anonCloud") return "Updates paused in Anon-only mode";
  return "Updates paused";
}

export const LOCAL_PILLARS: ReadonlyArray<{
  id: LocalPillar;
  label: string;
  defaultPage: LocalPage;
  subPages: ReadonlyArray<{ id: LocalPage; label: string }>;
}> = [
  { id: "models", label: "Models", defaultPage: "models", subPages: [{ id: "models", label: "Models" }] },
  {
    id: "files",
    label: "Files",
    defaultPage: "library",
    subPages: [
      { id: "library", label: "Files & Search" },
      { id: "websites", label: "Websites" },
    ],
  },
  { id: "voiceMedia", label: "Voice & Media", defaultPage: "voice", subPages: [{ id: "voice", label: "Voice & Media" }] },
  {
    id: "inboxProfile",
    label: "Inbox & Profile",
    defaultPage: "inbox",
    subPages: [
      { id: "inbox", label: "Private Inbox" },
      { id: "aiProfile", label: "AI Profile" },
      { id: "memoryProjects", label: "Memory & Projects" },
    ],
  },
  {
    id: "offlinePacks",
    label: "Offline Packs",
    defaultPage: "datasets",
    subPages: [
      { id: "datasets", label: "Offline Packs" },
      { id: "archive", label: "Backup & Restore" },
      { id: "localAccess", label: "Local Access" },
      { id: "overview", label: "Summary" },
    ],
  },
];

export function pillarForLocalPage(page: LocalPage): LocalPillar {
  for (const pillar of LOCAL_PILLARS) {
    if (pillar.subPages.some((sub) => sub.id === page)) return pillar.id;
  }
  return "models";
}

export function localPageLabel(page: LocalPage): string {
  for (const pillar of LOCAL_PILLARS) {
    const match = pillar.subPages.find((sub) => sub.id === page);
    if (match) return match.label;
  }
  return "Local";
}

export const CLOUD_PROVIDER_TABS: ReadonlyArray<{ id: CloudProviderTab; label: string }> = [
  { id: "wallets", label: "AI Credits" },
  { id: "near", label: "NEAR AI" },
  { id: "boundless", label: "Boundless" },
  { id: "venice", label: "Venice" },
  { id: "surplus", label: "Surplus" },
  { id: "prime_inference", label: "Prime" },
  { id: "openrouter", label: "OpenRouter" },
  { id: "engy", label: "Engy" },
  { id: "deepinfra", label: "DeepInfra" },
  { id: "akashml", label: "AkashML" },
  { id: "chutes", label: "Chutes" },
  { id: "zkapi", label: "Anon Inference" },
];

export function isCloudTabAllowed(tab: CloudProviderTab, profile: SecurityProfile): boolean {
  if (profile === "localOnly") return false;
  if (tab === "wallets" || tab === "zkapi") return true;
  return profile === "privateCloud";
}

export function allowedCloudTabsForProfile(profile: SecurityProfile): CloudProviderTab[] {
  return CLOUD_PROVIDER_TABS.map((t) => t.id).filter((id) => isCloudTabAllowed(id, profile));
}

export function resolveCloudTab(tab: CloudProviderTab, profile: SecurityProfile): CloudProviderTab {
  const allowed = allowedCloudTabsForProfile(profile);
  if (allowed.includes(tab)) return tab;
  return allowed[0] ?? "zkapi";
}

export const SETTINGS_TABS: ReadonlyArray<{ id: SettingsTab; label: string }> = [
  { id: "preferences", label: "Preferences" },
  { id: "status", label: "Status & Proofs" },
  { id: "advanced", label: "Advanced" },
  { id: "feedback", label: "Feedback" },
];

export interface ScreenDestination {
  sphere: CloakSphere;
  localPage?: LocalPage;
  cloudTab?: CloudProviderTab;
  appsTab?: "apps" | "activity" | "permissions";
  localWorkTab?: LocalWorkTab;
  settingsTab?: SettingsTab;
  openTrustProofs?: boolean;
  openTour?: boolean;
  checkUpdates?: boolean;
}

/** Maps both canonical and legacy tray/IPC screen routes into the unified window destinations. */
export function resolveScreenRoute(screen: string): ScreenDestination | null {
  switch (screen) {
    case "tour": return { sphere: "chat", openTour: true };
    case "chat": return { sphere: "chat" };
    case "local":
    case "local-models": return { sphere: "local", localPage: "models" };
    case "library": return { sphere: "local", localPage: "library" };
    case "websites": return { sphere: "local", localPage: "websites" };
    case "voice": return { sphere: "local", localPage: "voice" };
    case "inbox": return { sphere: "local", localPage: "inbox" };
    case "profile": return { sphere: "local", localPage: "aiProfile" };
    case "projects":
    case "memory": return { sphere: "local", localPage: "memoryProjects" };
    case "offline": return { sphere: "local", localPage: "datasets" };
    case "cloud": return { sphere: "cloud", cloudTab: "wallets" };
    case "zkapi": return { sphere: "cloud", cloudTab: "zkapi" };
    case "apps": return { sphere: "apps", appsTab: "apps" };
    case "activity": return { sphere: "apps", appsTab: "activity" };
    case "permissions": return { sphere: "apps", appsTab: "permissions" };
    case "privateFunds":
    case "shieldedWallet": return { sphere: "privateFunds" };
    case "local-work": return { sphere: "localWork" };
    case "darkbloom": return { sphere: "localWork", localWorkTab: "darkbloom" };
    case "taskmarket": return { sphere: "localWork", localWorkTab: "taskmarket" };
    case "general":
    case "settings": return { sphere: "settings", settingsTab: "preferences" };
    case "updates": return { sphere: "settings", settingsTab: "preferences", checkUpdates: true };
    case "status": return { sphere: "settings", settingsTab: "status" };
    case "trust-proofs": return { sphere: "settings", settingsTab: "status", openTrustProofs: true };
    case "advanced": return { sphere: "settings", settingsTab: "advanced" };
    case "feedback": return { sphere: "settings", settingsTab: "feedback" };
    default: return null;
  }
}
