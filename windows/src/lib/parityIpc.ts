import type { UnlistenFn } from "@tauri-apps/api/event";
import { open } from "@tauri-apps/plugin-dialog";
import { isTauriRuntime, onEvent, rpc } from "./rpc";
import type * as T from "../types/cloak";

export const SURPLUS_DEFAULT_MODEL = "openai/gpt-4o-mini";

export function triggerTextDownload(exportDto: T.CloudActivityExportDto): void {
  const url = URL.createObjectURL(new Blob([exportDto.content], { type: exportDto.mimeType }));
  const a = Object.assign(document.createElement("a"), { href: url, download: exportDto.filename });
  document.body.appendChild(a); a.click(); document.body.removeChild(a);
  URL.revokeObjectURL(url);
}

export async function pickLocalFile(title: string, extensions?: string[]): Promise<string | null> {
  if (!isTauriRuntime()) return null;
  const chosen = await open({ title, multiple: false, directory: false, filters: extensions ? [{ name: title, extensions }] : undefined });
  return typeof chosen === "string" ? chosen : null;
}

export const parityIpc = {
  setSurplusApiKey: (apiKey: string | null): Promise<T.ProviderCredentialsStatusDto> => rpc("set_surplus_api_key", { apiKey }),
  updateSurplusSettings: (patch: T.SurplusSettingsPatchDto, _cur?: T.AppStateSnapshot): Promise<T.AppStateSnapshot> => rpc("update_surplus_settings", { patch }),
  listSurplusProviders: (): Promise<T.SurplusProviderCatalog> => rpc("list_surplus_providers"),
  surplusPermit2Status: (): Promise<T.SurplusPermit2Status> => rpc("surplus_permit2_status"),
  surplusPermit2Approve: (amountMicroUsd: number): Promise<string> => rpc("surplus_permit2_approve", { amountMicroUsd }),
  probeSurplusRoute: (model?: string | null): Promise<T.SurplusRouteProbeResult> => rpc("probe_surplus_route", { model: model ?? null }),
  clearSurplusUncertainPayment: (_cur?: T.AppStateSnapshot): Promise<T.AppStateSnapshot> => rpc("clear_surplus_uncertain_payment"),
  listPrivateInbox: (): Promise<T.PrivateInboxItem[]> => rpc("list_private_inbox"),
  addPrivateInboxItem: (title: string | null, content: string, source: T.PrivateInboxSource, sourceLabel: string | null = null): Promise<T.PrivateInboxItem> =>
    rpc("add_private_inbox_item", { title, content, source, sourceLabel }),
  addPrivateInboxFile: (path: string): Promise<T.PrivateInboxItem> => rpc("add_private_inbox_file", { path }),
  setPrivateInboxStatus: (id: string, status: T.PrivateInboxStatus): Promise<T.PrivateInboxItem> => rpc("set_private_inbox_status", { id, status }),
  promoteInboxItem: (id: string, target: "ai_profile" | "memory" | "library", category?: T.AiProfileCategory, folderId?: string | null): Promise<T.PrivateInboxItem> =>
    rpc("promote_inbox_item", { id, target, category: category ?? null, folderId: folderId ?? null }),
  deletePrivateInboxItem: (id: string): Promise<void> => rpc("delete_private_inbox_item", { id }),
  getAiProfile: (): Promise<T.AiProfileData> => rpc("get_ai_profile"),
  addAiProfileEntry: (category: T.AiProfileCategory, text: string): Promise<T.AiProfileEntry> => rpc("add_ai_profile_entry", { category, text }),
  approveAiProfileEntry: (id: string): Promise<T.AiProfileEntry> => rpc("approve_ai_profile_entry", { id }),
  deleteAiProfileEntry: (id: string): Promise<void> => rpc("delete_ai_profile_entry", { id }),
  toggleAiProfileCategory: (category: T.AiProfileCategory, enabled: boolean): Promise<T.AiProfileData> => rpc("toggle_ai_profile_category", { category, enabled }),
  importAiProfileFile: (path: string): Promise<T.AiProfileEntry[]> => rpc("import_ai_profile_file", { path }),
  exportAiProfile: (format: "markdown" | "json"): Promise<T.CloudActivityExportDto> => rpc("export_ai_profile", { format }),
  listKnowledgeSnapshots: (): Promise<T.KnowledgeSnapshotMeta[]> => rpc("list_knowledge_snapshots"),
  captureKnowledgeSnapshot: (kind: T.KnowledgeSnapshotKind, label?: string | null): Promise<T.KnowledgeSnapshotMeta> => rpc("capture_knowledge_snapshot", { kind, label: label ?? null }),
  rollbackKnowledgeSnapshot: (snapshotId: string): Promise<T.KnowledgeSnapshotMeta> => rpc("rollback_knowledge_snapshot", { snapshotId }),
  runSecretFirewallDemo: (): Promise<T.SecretFirewallDemoResult> => rpc("run_secret_firewall_demo"),
  listUnifiedActivity: (sourceFilter?: string | null): Promise<T.UnifiedActivityEntryDto[]> => rpc("list_unified_activity", { sourceFilter: sourceFilter ?? null }),
  listPermissionGrants: (): Promise<T.PermissionGrant[]> => rpc("list_permission_grants"),
  listPermissionAudit: (): Promise<T.PermissionAuditEntry[]> => rpc("list_permission_audit"),
  grantContextPermission: (
    appId: string, scope: T.ContextPermissionScope, duration: T.PermissionDuration,
    allowedProfileCategories: T.AiProfileCategory[] = [], _appName = "Connected App",
    allowedOutputFolder: string | null = null, inferenceBudgetMicroUsd: number | null = null,
  ): Promise<T.PermissionGrant> => rpc("grant_context_permission", { appId, scope, duration, allowedProfileCategories, allowedOutputFolder, inferenceBudgetMicroUsd }),
  revokeContextPermission: (grantId: string): Promise<boolean> => rpc("revoke_context_permission", { grantId }),
  getActivePermissionPrompt: (): Promise<T.ContextPermissionPrompt | null> => rpc("get_active_permission_prompt"),
  respondPermissionPrompt: (promptId: string, decision: T.ContextPermissionDecision): Promise<void> => rpc("respond_permission_prompt", { promptId, decision }),
  previewPermissionHud: (): Promise<T.ContextPermissionPrompt> => rpc("preview_permission_hud"),
  onPermissionPrompt: (handler: (p: T.ContextPermissionPrompt) => void): Promise<UnlistenFn> => onEvent("cloak://permission-prompt", handler),
};
