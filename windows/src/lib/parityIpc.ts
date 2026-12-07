import type { UnlistenFn } from "@tauri-apps/api/event";
import { open } from "@tauri-apps/plugin-dialog";
import { isTauriRuntime, onEvent, rpc } from "./rpc";
import type {
  AiProfileCategory,
  AiProfileData,
  AiProfileEntry,
  AppStateSnapshot,
  CloudActivityExportDto,
  CloudCostEstimate,
  CloudCreditGlance,
  ContextPermissionDecision,
  ContextPermissionPrompt,
  ContextPermissionScope,
  DoorRoute,
  KnowledgeSnapshotKind,
  KnowledgeSnapshotMeta,
  PermissionAuditEntry,
  PermissionDuration,
  PermissionGrant,
  PrivateInboxItem,
  PrivateInboxSource,
  PrivateInboxStatus,
  ProviderCredentialsStatusDto,
  SecretFirewallDemoResult,
  SurplusCatalogModel,
  SurplusPermit2Status,
  SurplusProviderCatalog,
  SurplusRouteProbeResult,
  SurplusSettingsPatchDto,
  UnifiedActivityEntryDto,
} from "../types/cloak";

export const EVENT_PERMISSION_PROMPT = "cloak://permission-prompt";
export const SURPLUS_DEFAULT_MODEL = "openai/gpt-4o-mini";

export const SAMPLE_SURPLUS_MODELS: SurplusCatalogModel[] = [
  {
    id: "openai/gpt-4o-mini",
    displayName: "GPT-4o Mini",
    providerFamily: "openai",
    listInputUsdPerMtok: 0.15,
    listOutputUsdPerMtok: 0.6,
    surplusInputUsdPerMtok: 0.09,
    surplusOutputUsdPerMtok: 0.36,
    discountPct: 40,
    zdrSupported: true,
    minPrivacy: "private",
    contextLength: 128_000,
  },
  {
    id: "anthropic/claude-sonnet-4",
    displayName: "Claude Sonnet 4",
    providerFamily: "anthropic",
    listInputUsdPerMtok: 3.0,
    listOutputUsdPerMtok: 15.0,
    surplusInputUsdPerMtok: 1.95,
    surplusOutputUsdPerMtok: 9.75,
    discountPct: 35,
    zdrSupported: true,
    minPrivacy: "private",
    contextLength: 200_000,
  },
  {
    id: "deepseek/deepseek-r1",
    displayName: "DeepSeek R1",
    providerFamily: "deepseek",
    listInputUsdPerMtok: 0.55,
    listOutputUsdPerMtok: 2.19,
    surplusInputUsdPerMtok: 0.28,
    surplusOutputUsdPerMtok: 1.1,
    discountPct: 49,
    zdrSupported: true,
    minPrivacy: "confidential",
    contextLength: 128_000,
  },
  {
    id: "meta-llama/llama-3.3-70b-instruct",
    displayName: "Llama 3.3 70B Instruct",
    providerFamily: "meta-llama",
    listInputUsdPerMtok: 0.4,
    listOutputUsdPerMtok: 0.6,
    surplusInputUsdPerMtok: 0.16,
    surplusOutputUsdPerMtok: 0.24,
    discountPct: 60,
    zdrSupported: true,
    minPrivacy: "private",
    contextLength: 131_072,
  },
];

export function triggerTextDownload(exportDto: CloudActivityExportDto): void {
  const blob = new Blob([exportDto.content], { type: exportDto.mimeType });
  const url = URL.createObjectURL(blob);
  const a = document.createElement("a");
  a.href = url;
  a.download = exportDto.filename;
  document.body.appendChild(a);
  a.click();
  document.body.removeChild(a);
  URL.revokeObjectURL(url);
}

export async function pickLocalFile(title: string, extensions?: string[]): Promise<string | null> {
  if (!isTauriRuntime()) return null;
  const chosen = await open({
    title,
    multiple: false,
    directory: false,
    filters: extensions ? [{ name: title, extensions }] : undefined,
  });
  return typeof chosen === "string" ? chosen : null;
}

export const parityIpc = {
  setSurplusApiKey: (apiKey: string | null): Promise<ProviderCredentialsStatusDto> =>
    rpc("set_surplus_api_key", { apiKey }),
  updateSurplusSettings: (patch: SurplusSettingsPatchDto, _currentState?: AppStateSnapshot): Promise<AppStateSnapshot> =>
    rpc("update_surplus_settings", { patch }),
  listSurplusModels: (): Promise<SurplusCatalogModel[]> =>
    rpc("list_surplus_models", undefined, () => structuredClone(SAMPLE_SURPLUS_MODELS)),
  listSurplusProviders: (): Promise<SurplusProviderCatalog> => rpc("list_surplus_providers"),
  surplusPermit2Status: (): Promise<SurplusPermit2Status> => rpc("surplus_permit2_status"),
  surplusPermit2Approve: (amountMicroUsd: number): Promise<string> => rpc("surplus_permit2_approve", { amountMicroUsd }),
  probeSurplusRoute: (model?: string | null): Promise<SurplusRouteProbeResult> =>
    rpc("probe_surplus_route", { model: model ?? null }),
  clearSurplusUncertainPayment: (_currentState?: AppStateSnapshot): Promise<AppStateSnapshot> =>
    rpc("clear_surplus_uncertain_payment"),
  estimateCloudTurnCost: (route: DoorRoute, model: string, messages: string[]): Promise<CloudCostEstimate> =>
    rpc("estimate_cloud_turn_cost", { route, model, messages }),
  getTrayCreditGlance: (): Promise<CloudCreditGlance | null> => rpc("get_tray_credit_glance"),
  listPrivateInbox: (): Promise<PrivateInboxItem[]> => rpc("list_private_inbox"),
  addPrivateInboxItem: (
    title: string | null,
    content: string,
    source: PrivateInboxSource,
    sourceLabel: string | null = null
  ): Promise<PrivateInboxItem> => rpc("add_private_inbox_item", { title, content, source, sourceLabel }),
  addPrivateInboxFile: (path: string): Promise<PrivateInboxItem> => rpc("add_private_inbox_file", { path }),
  setPrivateInboxStatus: (id: string, status: PrivateInboxStatus): Promise<PrivateInboxItem> =>
    rpc("set_private_inbox_status", { id, status }),
  promoteInboxItem: (
    id: string,
    target: "ai_profile" | "memory" | "library",
    category?: AiProfileCategory,
    folderId?: string | null
  ): Promise<PrivateInboxItem> =>
    rpc("promote_inbox_item", { id, target, category: category ?? null, folderId: folderId ?? null }),
  deletePrivateInboxItem: (id: string): Promise<void> => rpc("delete_private_inbox_item", { id }),
  getAiProfile: (): Promise<AiProfileData> => rpc("get_ai_profile"),
  addAiProfileEntry: (category: AiProfileCategory, text: string): Promise<AiProfileEntry> =>
    rpc("add_ai_profile_entry", { category, text }),
  approveAiProfileEntry: (id: string): Promise<AiProfileEntry> => rpc("approve_ai_profile_entry", { id }),
  updateAiProfileEntry: (id: string, category: AiProfileCategory, text: string): Promise<AiProfileEntry> =>
    rpc("update_ai_profile_entry", { id, category, text }),
  deleteAiProfileEntry: (id: string): Promise<void> => rpc("delete_ai_profile_entry", { id }),
  toggleAiProfileCategory: (category: AiProfileCategory, enabled: boolean): Promise<AiProfileData> =>
    rpc("toggle_ai_profile_category", { category, enabled }),
  importAiProfileFile: (path: string): Promise<AiProfileEntry[]> => rpc("import_ai_profile_file", { path }),
  exportAiProfile: (format: "markdown" | "json"): Promise<CloudActivityExportDto> => rpc("export_ai_profile", { format }),
  listKnowledgeSnapshots: (): Promise<KnowledgeSnapshotMeta[]> => rpc("list_knowledge_snapshots"),
  captureKnowledgeSnapshot: (kind: KnowledgeSnapshotKind, label?: string | null): Promise<KnowledgeSnapshotMeta> =>
    rpc("capture_knowledge_snapshot", { kind, label: label ?? null }),
  rollbackKnowledgeSnapshot: (snapshotId: string): Promise<KnowledgeSnapshotMeta> =>
    rpc("rollback_knowledge_snapshot", { snapshotId }),
  runSecretFirewallDemo: (): Promise<SecretFirewallDemoResult> => rpc("run_secret_firewall_demo"),
  listUnifiedActivity: (sourceFilter?: string | null): Promise<UnifiedActivityEntryDto[]> =>
    rpc("list_unified_activity", { sourceFilter: sourceFilter ?? null }),
  listPermissionGrants: (): Promise<PermissionGrant[]> => rpc("list_permission_grants"),
  listPermissionAudit: (): Promise<PermissionAuditEntry[]> => rpc("list_permission_audit"),
  grantContextPermission: (
    appId: string,
    scope: ContextPermissionScope,
    duration: PermissionDuration,
    allowedProfileCategories: AiProfileCategory[] = [],
    _appName = "Connected App",
    allowedOutputFolder: string | null = null,
    inferenceBudgetMicroUsd: number | null = null
  ): Promise<PermissionGrant> =>
    rpc("grant_context_permission", {
      appId,
      scope,
      duration,
      allowedProfileCategories,
      allowedOutputFolder,
      inferenceBudgetMicroUsd,
    }),
  revokeContextPermission: (grantId: string): Promise<boolean> => rpc("revoke_context_permission", { grantId }),
  getActivePermissionPrompt: (): Promise<ContextPermissionPrompt | null> => rpc("get_active_permission_prompt"),
  respondPermissionPrompt: (promptId: string, decision: ContextPermissionDecision): Promise<void> =>
    rpc("respond_permission_prompt", { promptId, decision }),
  previewPermissionHud: (): Promise<ContextPermissionPrompt> => rpc("preview_permission_hud"),
  onPermissionPrompt: (handler: (prompt: ContextPermissionPrompt) => void): Promise<UnlistenFn> =>
    onEvent(EVENT_PERMISSION_PROMPT, handler),
};
