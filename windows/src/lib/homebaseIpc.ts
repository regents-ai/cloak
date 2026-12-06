/**
 * Tauri v2 IPC wrapper + clean BrowserMock fallback for Cloak's
 * Personal AI Homebase (Portable AI Profile, Private Inbox, Permissions & Context API,
 * Encrypted v2 Intelligence Backup, and Firewall Demo 03).
 */

import { invoke } from "@tauri-apps/api/core";
import { isTauriRuntime } from "./ipc";
import {
  ALL_AI_PROFILE_CATEGORIES,
  type AIProfileCategory,
  type AIProfileItemDto,
  type AIProfileReviewState,
  type FirewallDemoResultDto,
  type GrantPermissionRequestDto,
  type ImportConversationsResultDto,
  type IntelligenceExportResultDto,
  type IntelligenceRestoreResultDto,
  type PermissionGrantDto,
  type PermissionsSnapshotDto,
  type PrivateInboxItemDto,
  type ProfileSnapshotDto,
} from "../types/homebase";

class BrowserMockHomebase {
  private items: AIProfileItemDto[] = [
    {
      id: "prof-1",
      category: "how_i_work",
      text: "Prefer concise diffs with verified test output.",
      isEnabled: true,
      reviewState: "approved",
      provenance: { kind: "manual", flags: [] },
      createdAt: new Date(Date.now() - 86400_000).toISOString(),
      updatedAt: new Date(Date.now() - 86400_000).toISOString(),
    },
    {
      id: "prof-2",
      category: "my_projects",
      text: "Building Regents Cloak as a local-first Personal AI Homebase.",
      isEnabled: true,
      reviewState: "pending",
      provenance: {
        kind: "claude",
        sourceTitle: "Architecture notes",
        quote: "We want Cloak to be the user's personal AI homebase.",
        flags: [],
      },
      createdAt: new Date(Date.now() - 3600_000).toISOString(),
      updatedAt: new Date(Date.now() - 3600_000).toISOString(),
    },
  ];
  private sharedCategories: AIProfileCategory[] = [...ALL_AI_PROFILE_CATEGORIES];
  private shareWithLocal = false;
  private inbox: PrivateInboxItemDto[] = [
    {
      id: "inbox-1",
      createdAt: new Date(Date.now() - 1800_000).toISOString(),
      updatedAt: new Date(Date.now() - 1800_000).toISOString(),
      title: "Renewal checklist",
      body: "Confirm 60-day non-renewal window on office lease before Q3.",
      source: "note",
      status: "inbox",
      promotedTo: [],
    },
  ];
  private grants: PermissionGrantDto[] = [];

  profileSnapshot(): ProfileSnapshotDto {
    const categoryCounts: Record<string, number> = {};
    for (const c of ALL_AI_PROFILE_CATEGORIES) categoryCounts[c] = 0;
    let approvedCount = 0;
    let pendingCount = 0;
    let dismissedCount = 0;
    for (const item of this.items) {
      if (item.reviewState === "approved") {
        approvedCount++;
        categoryCounts[item.category] = (categoryCounts[item.category] ?? 0) + 1;
      } else if (item.reviewState === "pending") {
        pendingCount++;
      } else {
        dismissedCount++;
      }
    }
    return {
      profile: {
        schemaVersion: 1,
        updatedAt: new Date().toISOString(),
        items: [...this.items],
      },
      sharedCategories: [...this.sharedCategories],
      shareProfileWithLocalChat: this.shareWithLocal,
      approvedCount,
      pendingCount,
      dismissedCount,
      categoryCounts,
    };
  }

  addProfileItem(category: AIProfileCategory, text: string): ProfileSnapshotDto {
    const now = new Date().toISOString();
    this.items.unshift({
      id: `prof-${Date.now()}`,
      category,
      text: text.trim(),
      isEnabled: true,
      reviewState: "approved",
      provenance: { kind: "manual", flags: [] },
      createdAt: now,
      updatedAt: now,
    });
    return this.profileSnapshot();
  }

  setProfileState(id: string, state: AIProfileReviewState): ProfileSnapshotDto {
    const item = this.items.find((i) => i.id === id);
    if (item) {
      item.reviewState = state;
      item.updatedAt = new Date().toISOString();
    }
    return this.profileSnapshot();
  }

  deleteProfileItem(id: string): ProfileSnapshotDto {
    this.items = this.items.filter((i) => i.id !== id);
    return this.profileSnapshot();
  }

  updateSettings(
    sharedCategories?: AIProfileCategory[],
    shareWithLocal?: boolean
  ): ProfileSnapshotDto {
    if (sharedCategories) this.sharedCategories = [...sharedCategories];
    if (typeof shareWithLocal === "boolean") this.shareWithLocal = shareWithLocal;
    return this.profileSnapshot();
  }

  listInbox(): PrivateInboxItemDto[] {
    return [...this.inbox];
  }

  captureNote(title: string | null, body: string): PrivateInboxItemDto[] {
    const now = new Date().toISOString();
    this.inbox.unshift({
      id: `inbox-${Date.now()}`,
      createdAt: now,
      updatedAt: now,
      title: title?.trim() || body.trim().slice(0, 60) || "Note",
      body: body.trim(),
      source: "note",
      status: "inbox",
      promotedTo: [],
    });
    return this.listInbox();
  }

  triageToProfile(id: string, category: AIProfileCategory): PrivateInboxItemDto[] {
    const item = this.inbox.find((i) => i.id === id);
    if (item) {
      item.status = "triaged";
      item.promotedTo = [...item.promotedTo, `AI Profile (${category})`];
      const now = new Date().toISOString();
      this.items.unshift({
        id: `prof-${Date.now()}`,
        category,
        text: item.body.slice(0, 200),
        isEnabled: true,
        reviewState: "pending",
        provenance: { kind: "privateInbox", sourceTitle: item.title, flags: [] },
        createdAt: now,
        updatedAt: now,
      });
    }
    return this.listInbox();
  }

  triageMark(id: string, dest: string): PrivateInboxItemDto[] {
    const item = this.inbox.find((i) => i.id === id);
    if (item) {
      item.status = "triaged";
      if (!item.promotedTo.includes(dest)) item.promotedTo.push(dest);
    }
    return this.listInbox();
  }

  deleteInbox(id: string): PrivateInboxItemDto[] {
    this.inbox = this.inbox.filter((i) => i.id !== id);
    return this.listInbox();
  }

  permissionsSnapshot(): PermissionsSnapshotDto {
    return {
      doorPort: 8742,
      doorOpen: true,
      contextBaseUrl: "http://127.0.0.1:8742/v1/context",
      mcpUrl: "http://127.0.0.1:8742/v1/context/mcp",
      grants: [...this.grants],
      auditLog: [],
    };
  }

  grantPermission(req: GrantPermissionRequestDto): PermissionsSnapshotDto {
    const now = new Date();
    this.grants.unshift({
      id: `grant-${Date.now()}`,
      appId: req.appId,
      appName: "Connected App",
      scopes: req.scopes,
      allowedProfileCategories: req.allowedProfileCategories,
      allowedFolders: req.allowedFolders,
      allowedOutputFolder: req.allowedOutputFolder,
      inferenceBudgetMicroUsd: req.inferenceBudgetMicroUsd,
      inferenceSpentMicroUsd: 0,
      purpose: req.purpose,
      duration: req.duration,
      createdAt: now.toISOString(),
      expiresAt:
        req.duration === "one_hour"
          ? new Date(now.getTime() + 3600_000).toISOString()
          : null,
      remainingUses: req.duration === "once" ? 1 : null,
      revokedAt: null,
    });
    return this.permissionsSnapshot();
  }

  revokePermission(grantId: string): PermissionsSnapshotDto {
    const g = this.grants.find((x) => x.id === grantId);
    if (g) g.revokedAt = new Date().toISOString();
    return this.permissionsSnapshot();
  }
}

const mock = new BrowserMockHomebase();

export const homebaseIpc = {
  async getProfile(): Promise<ProfileSnapshotDto> {
    if (!isTauriRuntime()) return mock.profileSnapshot();
    return invoke<ProfileSnapshotDto>("homebase_get_profile");
  },

  async addProfileItem(
    category: AIProfileCategory,
    text: string
  ): Promise<ProfileSnapshotDto> {
    if (!isTauriRuntime()) return mock.addProfileItem(category, text);
    return invoke<ProfileSnapshotDto>("homebase_add_profile_item", {
      category,
      text,
    });
  },

  async setProfileItemState(
    id: string,
    reviewState: AIProfileReviewState
  ): Promise<ProfileSnapshotDto> {
    if (!isTauriRuntime()) return mock.setProfileState(id, reviewState);
    return invoke<ProfileSnapshotDto>("homebase_set_profile_item_state", {
      id,
      reviewState,
    });
  },

  async deleteProfileItem(id: string): Promise<ProfileSnapshotDto> {
    if (!isTauriRuntime()) return mock.deleteProfileItem(id);
    return invoke<ProfileSnapshotDto>("homebase_delete_profile_item", { id });
  },

  async updateProfileSettings(opts: {
    sharedCategories?: AIProfileCategory[];
    shareProfileWithLocalChat?: boolean;
  }): Promise<ProfileSnapshotDto> {
    if (!isTauriRuntime()) {
      return mock.updateSettings(
        opts.sharedCategories,
        opts.shareProfileWithLocalChat
      );
    }
    return invoke<ProfileSnapshotDto>("homebase_update_profile_settings", {
      sharedCategories: opts.sharedCategories ?? null,
      shareProfileWithLocalChat: opts.shareProfileWithLocalChat ?? null,
    });
  },

  async importConversationsDialog(): Promise<ImportConversationsResultDto> {
    if (!isTauriRuntime()) {
      return {
        cancelled: true,
        fileName: null,
        conversationsParsed: 0,
        candidatesStaged: 0,
        duplicatesSkipped: 0,
        secretsRedactedConversations: 0,
        snapshot: mock.profileSnapshot(),
      };
    }
    return invoke<ImportConversationsResultDto>(
      "homebase_import_conversations_dialog"
    );
  },

  async exportProfileMarkdown(): Promise<string> {
    if (!isTauriRuntime()) return "# Portable AI Profile\n\n- Browser preview mode\n";
    return invoke<string>("homebase_export_profile_markdown");
  },

  async listInbox(): Promise<PrivateInboxItemDto[]> {
    if (!isTauriRuntime()) return mock.listInbox();
    return invoke<PrivateInboxItemDto[]>("homebase_list_inbox");
  },

  async captureInboxNote(
    title: string | null,
    body: string
  ): Promise<PrivateInboxItemDto[]> {
    if (!isTauriRuntime()) return mock.captureNote(title, body);
    return invoke<PrivateInboxItemDto[]>("homebase_capture_inbox_note", {
      title,
      body,
    });
  },

  async captureInboxFileDialog(): Promise<PrivateInboxItemDto[] | null> {
    if (!isTauriRuntime()) return null;
    return invoke<PrivateInboxItemDto[] | null>(
      "homebase_capture_inbox_file_dialog"
    );
  },

  async triageInboxToProfile(
    id: string,
    category: AIProfileCategory,
    text?: string | null
  ): Promise<PrivateInboxItemDto[]> {
    if (!isTauriRuntime()) return mock.triageToProfile(id, category);
    return invoke<PrivateInboxItemDto[]>("homebase_triage_inbox_to_profile", {
      id,
      category,
      text: text ?? null,
    });
  },

  async triageInboxToMemory(
    id: string,
    noteLine?: string | null
  ): Promise<PrivateInboxItemDto[]> {
    if (!isTauriRuntime()) return mock.triageMark(id, "Memory");
    return invoke<PrivateInboxItemDto[]>("homebase_triage_inbox_to_memory", {
      id,
      noteLine: noteLine ?? null,
    });
  },

  async triageInboxToLibrary(
    id: string,
    folderId: string
  ): Promise<PrivateInboxItemDto[]> {
    if (!isTauriRuntime()) return mock.triageMark(id, "Library");
    return invoke<PrivateInboxItemDto[]>("homebase_triage_inbox_to_library", {
      id,
      folderId,
    });
  },

  async deleteInboxItem(id: string): Promise<PrivateInboxItemDto[]> {
    if (!isTauriRuntime()) return mock.deleteInbox(id);
    return invoke<PrivateInboxItemDto[]>("homebase_delete_inbox_item", { id });
  },

  async getPermissions(): Promise<PermissionsSnapshotDto> {
    if (!isTauriRuntime()) return mock.permissionsSnapshot();
    return invoke<PermissionsSnapshotDto>("homebase_get_permissions");
  },

  async grantPermission(
    request: GrantPermissionRequestDto
  ): Promise<PermissionsSnapshotDto> {
    if (!isTauriRuntime()) return mock.grantPermission(request);
    return invoke<PermissionsSnapshotDto>("homebase_grant_permission", {
      request,
    });
  },

  async revokePermission(grantId: string): Promise<PermissionsSnapshotDto> {
    if (!isTauriRuntime()) return mock.revokePermission(grantId);
    return invoke<PermissionsSnapshotDto>("homebase_revoke_permission", {
      grantId,
    });
  },

  async exportIntelligenceBackup(
    password: string,
    includeInbox: boolean
  ): Promise<IntelligenceExportResultDto> {
    if (!isTauriRuntime()) {
      return {
        saved: false,
        path: null,
        profileItems: 0,
        projects: 0,
        recipes: 0,
        inboxItems: 0,
      };
    }
    return invoke<IntelligenceExportResultDto>(
      "homebase_export_intelligence_backup",
      { password, includeInbox }
    );
  },

  async restoreIntelligenceBackup(
    password: string,
    mergeProfile: boolean
  ): Promise<IntelligenceRestoreResultDto> {
    if (!isTauriRuntime()) {
      return {
        restored: false,
        archiveVersion: 0,
        profileItemsRestored: 0,
        memoryRestored: false,
        projectsRestored: 0,
        recipesRestored: 0,
        inboxItemsRestored: 0,
      };
    }
    return invoke<IntelligenceRestoreResultDto>(
      "homebase_restore_intelligence_backup",
      { password, mergeProfile }
    );
  },

  async runFirewallDemo(): Promise<FirewallDemoResultDto> {
    if (!isTauriRuntime()) {
      return {
        passed: true,
        secretBlocked: true,
        bytesSent: 0,
        detectedSecretKinds: ["AWS Access Key", "Stripe Live Key"],
        maskedEntityCount: 3,
        maskedOutboundPrompt:
          "Email [EMAIL_1] with [PATH_1] about the [ENTITY_1] renewal.",
        restoredLocalReply:
          "Drafted reply referencing: Email alex.mercer@northstar.example with /Users/alex/northstar-contracts/lease.md about the Northstar Holdings renewal.",
      };
    }
    return invoke<FirewallDemoResultDto>("homebase_run_firewall_demo");
  },
};

export function buildContextMcpSnippet(mcpUrl: string): string {
  return JSON.stringify(
    {
      mcpServers: {
        "cloak-context": {
          type: "http",
          url: mcpUrl,
          headers: {
            Authorization: "Bearer <paste-your-connected-app-key>",
          },
        },
      },
    },
    null,
    2
  );
}
