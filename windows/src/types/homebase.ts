/**
 * Shared TypeScript DTOs for Cloak's Personal AI Homebase
 * (Portable AI Profile, Private Inbox, Personal Permission Center / Context API,
 * Encrypted v2 `.cloaklibrary` Intelligence Backup, and Firewall Demo 03).
 *
 * Matches `cloak-core` and `windows/src-tauri/src/homebase.rs` verbatim.
 */

export type AIProfileCategory =
  | "about_me"
  | "how_i_work"
  | "my_projects"
  | "what_ive_learned"
  | "my_instructions";

export const ALL_AI_PROFILE_CATEGORIES: AIProfileCategory[] = [
  "about_me",
  "how_i_work",
  "my_projects",
  "what_ive_learned",
  "my_instructions",
];

export const AI_PROFILE_CATEGORY_META: Record<
  AIProfileCategory,
  { title: string; subtitle: string; placeholder: string }
> = {
  about_me: {
    title: "About me",
    subtitle: "Background, interests, and durable preferences",
    placeholder: "e.g. Based in Pacific Time; builds privacy-first desktop tools.",
  },
  how_i_work: {
    title: "How I work",
    subtitle: "Writing style, tools, and working conventions",
    placeholder: "e.g. Prefer concise diffs, strict TypeScript, and concrete verification.",
  },
  my_projects: {
    title: "My projects",
    subtitle: "Goals, decisions, and active initiatives",
    placeholder: "e.g. Shipping Regents Cloak across macOS, Windows, and Linux.",
  },
  what_ive_learned: {
    title: "What I've learned",
    subtitle: "Research notes and durable takeaways",
    placeholder: "e.g. Always enforce spend limits at the execution boundary.",
  },
  my_instructions: {
    title: "My instructions",
    subtitle: "How you want AI models and agents to work with you",
    placeholder: "e.g. Lead with exact commands and skip filler intros.",
  },
};

export type AIProfileReviewState = "pending" | "approved" | "dismissed";

export type AIProfileSourceKind =
  | "manual"
  | "chatGPT"
  | "claude"
  | "memory"
  | "voiceNote"
  | "privateInbox";

export interface AIProfileProvenanceDto {
  kind: AIProfileSourceKind;
  sourceTitle?: string | null;
  sourceDate?: string | null;
  quote?: string | null;
  flags: string[];
}

export interface AIProfileItemDto {
  id: string;
  category: AIProfileCategory;
  text: string;
  isEnabled: boolean;
  reviewState: AIProfileReviewState;
  provenance: AIProfileProvenanceDto;
  createdAt: string;
  updatedAt: string;
}

export interface PortableAIProfileDto {
  schemaVersion: number;
  updatedAt: string;
  items: AIProfileItemDto[];
}

export interface ProfileSnapshotDto {
  profile: PortableAIProfileDto;
  sharedCategories: AIProfileCategory[];
  shareProfileWithLocalChat: boolean;
  approvedCount: number;
  pendingCount: number;
  dismissedCount: number;
  categoryCounts: Record<string, number>;
}

export interface ImportConversationsResultDto {
  cancelled: boolean;
  fileName: string | null;
  conversationsParsed: number;
  candidatesStaged: number;
  duplicatesSkipped: number;
  secretsRedactedConversations: number;
  snapshot: ProfileSnapshotDto;
}

export type PrivateInboxSource =
  | "note"
  | "clipboard"
  | "file"
  | "pdf"
  | "image_ocr"
  | "audio_transcript";

export type PrivateInboxStatus = "inbox" | "triaged" | "archived";

export interface PrivateInboxItemDto {
  id: string;
  createdAt: string;
  updatedAt: string;
  title: string;
  body: string;
  source: PrivateInboxSource;
  sourceName?: string | null;
  detailBadge?: string | null;
  status: PrivateInboxStatus;
  promotedTo: string[];
}

export type AgentPermissionScope =
  | "read_library_files"
  | "read_ai_profile"
  | "read_memory"
  | "read_projects"
  | "write_drafts"
  | "read_financial_info"
  | "external_publication";

export const GRANTABLE_PERMISSION_SCOPES: AgentPermissionScope[] = [
  "read_library_files",
  "read_ai_profile",
  "read_memory",
  "read_projects",
  "write_drafts",
];

export const HARD_BLOCKED_PERMISSION_SCOPES: AgentPermissionScope[] = [
  "read_financial_info",
  "external_publication",
];

export const PERMISSION_SCOPE_META: Record<
  AgentPermissionScope,
  { title: string; summary: string; hardBlocked?: boolean }
> = {
  read_library_files: {
    title: "Read approved Library files",
    summary: "Search indexed passages inside approved local Library folders",
  },
  read_ai_profile: {
    title: "Retrieve Portable AI Profile",
    summary: "Read approved, shared AI Profile items (pending items stay hidden)",
  },
  read_memory: {
    title: "Retrieve local Memory",
    summary: "Read USER.md and MEMORY.md when Local Memory is enabled",
  },
  read_projects: {
    title: "Read project context",
    summary: "Read scoped project metadata and approved folder list",
  },
  write_drafts: {
    title: "Write drafts to approved output",
    summary: "Create new non-overwriting Markdown drafts in Private Inbox or a granted folder",
  },
  read_financial_info: {
    title: "Private financial information",
    summary: "Hard-blocked at the execution boundary — never permitted via Context API",
    hardBlocked: true,
  },
  external_publication: {
    title: "External publication",
    summary: "Hard-blocked at the execution boundary — agents cannot publish externally",
    hardBlocked: true,
  },
};

export type PermissionDuration = "once" | "one_hour" | "until_revoked";

export interface PermissionGrantDto {
  id: string;
  appId: string;
  appName: string;
  scopes: AgentPermissionScope[];
  allowedProfileCategories: AIProfileCategory[];
  allowedFolders: string[];
  allowedOutputFolder?: string | null;
  inferenceBudgetMicroUsd?: number | null;
  inferenceSpentMicroUsd: number;
  purpose?: string | null;
  duration: PermissionDuration;
  createdAt: string;
  expiresAt?: string | null;
  remainingUses?: number | null;
  revokedAt?: string | null;
}

export type PermissionAuditVerdict =
  | "allowed_grant"
  | "allowed_prompt"
  | "denied_user"
  | "denied_no_grant"
  | "denied_forbidden"
  | "revoked";

export interface PermissionAuditEventDto {
  id: string;
  timestamp: string;
  appId: string;
  appName: string;
  endpoint: string;
  scope: AgentPermissionScope;
  purpose?: string | null;
  verdict: PermissionAuditVerdict;
  detail: string;
}

export interface PermissionsSnapshotDto {
  doorPort: number;
  doorOpen: boolean;
  contextBaseUrl: string;
  mcpUrl: string;
  grants: PermissionGrantDto[];
  auditLog: PermissionAuditEventDto[];
}

export interface GrantPermissionRequestDto {
  appId: string;
  scopes: AgentPermissionScope[];
  allowedProfileCategories: AIProfileCategory[];
  allowedFolders: string[];
  allowedOutputFolder: string | null;
  inferenceBudgetMicroUsd: number | null;
  purpose: string | null;
  duration: PermissionDuration;
}

export interface IntelligenceExportResultDto {
  saved: boolean;
  path: string | null;
  profileItems: number;
  projects: number;
  recipes: number;
  inboxItems: number;
}

export interface IntelligenceRestoreResultDto {
  restored: boolean;
  archiveVersion: number;
  profileItemsRestored: number;
  memoryRestored: boolean;
  projectsRestored: number;
  recipesRestored: number;
  inboxItemsRestored: number;
}

export interface FirewallDemoResultDto {
  passed: boolean;
  secretBlocked: boolean;
  bytesSent: number;
  detectedSecretKinds: string[];
  maskedEntityCount: number;
  maskedOutboundPrompt: string;
  restoredLocalReply: string;
}
