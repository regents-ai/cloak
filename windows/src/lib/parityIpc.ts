//! Dedicated IPC adapter & realistic browser stand-in for macOS 0.7.1 Parity commands:
//! Surplus Intelligence, Cost Estimates, Tray Glance, Private Inbox, Portable AI Profile,
//! Knowledge Version History/Rollback, Zero-Network Secret Firewall Demo, Unified Activity,
//! Personal Permission Center, and Floating Non-Activating Permission HUD.

import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { open } from "@tauri-apps/plugin-dialog";
import { isTauriRuntime } from "./ipc";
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
  {
    id: "qwen/qwen3-235b-a22b",
    displayName: "Qwen3 235B A22B",
    providerFamily: "qwen",
    listInputUsdPerMtok: 0.45,
    listOutputUsdPerMtok: 1.8,
    surplusInputUsdPerMtok: 0.22,
    surplusOutputUsdPerMtok: 0.9,
    discountPct: 51,
    zdrSupported: true,
    minPrivacy: "confidential",
    contextLength: 131_072,
  },
];

// Stateful BrowserMock store for live Chromium QA & preview mode
class ParityBrowserMock {
  private surplusKeySaved = false;
  private permit2AllowanceMicro = 0;
  private inbox: PrivateInboxItem[] = [
    {
      id: "inbox-demo-1",
      title: "Q4 Architecture Priorities",
      content: "Keep all local RAG indexing on-device and verify zero-network secret blocking before release.",
      source: "note",
      sourceLabel: null,
      status: "inbox",
      promotedTo: [],
      createdAt: new Date(Date.now() - 3600_000).toISOString(),
      updatedAt: new Date(Date.now() - 3600_000).toISOString(),
    },
  ];
  private profile: AiProfileData = {
    enabledCategories: ["about_me", "how_i_work", "my_projects", "what_ive_learned", "my_instructions"],
    entries: [
      {
        id: "prof-demo-1",
        category: "how_i_work",
        text: "Prefer concise, direct technical explanations with concrete file paths.",
        status: "approved",
        source: "manual",
        createdAt: new Date(Date.now() - 7200_000).toISOString(),
        updatedAt: new Date(Date.now() - 7200_000).toISOString(),
      },
      {
        id: "prof-demo-2",
        category: "my_projects",
        text: "Imported conversation topic: Windows Tauri v2 privacy firewall parity",
        status: "pending",
        source: "chatgpt-export.json",
        createdAt: new Date(Date.now() - 1800_000).toISOString(),
        updatedAt: new Date(Date.now() - 1800_000).toISOString(),
      },
    ],
  };
  private snapshots: Array<{ meta: KnowledgeSnapshotMeta; payload: string }> = [
    {
      meta: {
        id: "snap-demo-1",
        kind: "profile",
        label: "Initial Portable AI Profile",
        sha256: "e3b0c44298fc1c149afbf4c8996fb924",
        byteLen: 412,
        createdAt: new Date(Date.now() - 7200_000).toISOString(),
      },
      payload: JSON.stringify({
        enabledCategories: ["about_me", "how_i_work", "my_projects", "what_ive_learned", "my_instructions"],
        entries: [
          {
            id: "prof-demo-1",
            category: "how_i_work",
            text: "Prefer concise, direct technical explanations with concrete file paths.",
            status: "approved",
            source: "manual",
            createdAt: new Date(Date.now() - 7200_000).toISOString(),
            updatedAt: new Date(Date.now() - 7200_000).toISOString(),
          },
        ],
      }),
    },
  ];
  private grants: PermissionGrant[] = [
    {
      id: "grant-demo-1",
      appId: "app-claude-code",
      appName: "Claude Code",
      scope: "read_projects",
      duration: "one_hour",
      grantedAt: new Date(Date.now() - 600_000).toISOString(),
      expiresAt: new Date(Date.now() + 3000_000).toISOString(),
      remainingUses: null,
      allowedProfileCategories: [],
    },
  ];
  private audit: PermissionAuditEntry[] = [
    {
      id: "audit-demo-1",
      timestamp: new Date(Date.now() - 600_000).toISOString(),
      appId: "app-claude-code",
      appName: "Claude Code",
      scope: "read_projects",
      decision: "allowed",
      detail: "Granted (OneHour) via Personal Permission Center",
    },
    {
      id: "audit-demo-2",
      timestamp: new Date(Date.now() - 120_000).toISOString(),
      appId: "app-codex",
      appName: "Codex CLI",
      scope: "read_financial_info",
      decision: "hard_blocked",
      detail: "Read financial & wallet info is permanently hard-blocked by Cloak's Personal Permission Center.",
    },
  ];
  private promptListeners = new Set<(p: ContextPermissionPrompt) => void>();
  private activePrompt: ContextPermissionPrompt | null = null;

  hasSurplusKey() {
    return this.surplusKeySaved;
  }

  setSurplusKey(key: string | null) {
    this.surplusKeySaved = Boolean(key && key.trim().length > 0);
  }

  permit2Status(): SurplusPermit2Status {
    return {
      address: "0x71C7656EC7ab88b098defB751B7401B5f6d8976F",
      usdcBalanceMicroUsd: 12_500_000,
      ethBalanceWei: "1200000000000000",
      allowanceMicroUsd: this.permit2AllowanceMicro,
      approved: this.permit2AllowanceMicro > 0,
    };
  }

  approvePermit2(amountMicroUsd: number): string {
    this.permit2AllowanceMicro = amountMicroUsd;
    return "0x" + "a1b2c3d4".repeat(8);
  }

  listProviders(): SurplusProviderCatalog {
    return {
      zdrRoutingAvailable: true,
      minPrivacyAvailable: true,
      providers: [
        { id: "together-zdr", name: "Together ZDR", trusted: true, zdr: true, privacyLevel: "private" },
        { id: "fireworks-tee", name: "Fireworks Confidential", trusted: true, zdr: true, privacyLevel: "confidential" },
        { id: "venice-pool", name: "Venice Zero-Retention", trusted: true, zdr: true, privacyLevel: "private" },
      ],
    };
  }

  probeRoute(model?: string): SurplusRouteProbeResult {
    const chosen = model?.trim() || SURPLUS_DEFAULT_MODEL;
    return {
      ok: true,
      model: chosen,
      latencyMs: 312,
      receipt: {
        requestedModel: chosen,
        actualModel: chosen,
        provider: "together-zdr",
        providerFamily: "together",
        requestId: `si_req_${Date.now().toString(36)}`,
        marketplaceAttempts: 1,
        routingDecisionMs: 14,
        buyerCostMicroUsd: 180,
        listCostMicroUsd: 300,
        costUsd: "$0.00018",
        discountPct: 40,
        paymentScheme: "exact",
        adaptedParams: null,
        modelMismatch: false,
      },
      summary: "Route verified via together-zdr in 312 ms ($0.00018 · 40% below list)",
    };
  }

  listInbox() {
    return structuredClone(this.inbox);
  }

  addInbox(title: string | null, content: string, source: PrivateInboxSource, sourceLabel: string | null): PrivateInboxItem {
    if (sourceLabel && (/^\.env(\.|$)/i.test(sourceLabel) || /\.(pem|key|p12|pfx|cloakvault)$/i.test(sourceLabel))) {
      throw new Error(`Refused sensitive file '${sourceLabel}': Private Inbox never ingests .env or key material.`);
    }
    const trimmed = content.trim();
    if (!trimmed) throw new Error("Private Inbox item text cannot be empty.");
    const now = new Date().toISOString();
    const item: PrivateInboxItem = {
      id: crypto.randomUUID(),
      title: title?.trim() || trimmed.split("\n")[0].slice(0, 72),
      content: trimmed,
      source,
      sourceLabel,
      status: "inbox",
      promotedTo: [],
      createdAt: now,
      updatedAt: now,
    };
    this.inbox.unshift(item);
    return structuredClone(item);
  }

  setInboxStatus(id: string, status: PrivateInboxStatus): PrivateInboxItem {
    const item = this.inbox.find((i) => i.id === id);
    if (!item) throw new Error("Private Inbox item not found.");
    item.status = status;
    item.updatedAt = new Date().toISOString();
    return structuredClone(item);
  }

  promoteInbox(id: string, target: string, category?: AiProfileCategory): PrivateInboxItem {
    const item = this.inbox.find((i) => i.id === id);
    if (!item) throw new Error("Private Inbox item not found.");
    if (target === "ai_profile" || target === "profile") {
      this.captureSnapshot("profile", "Before promoting from Private Inbox");
      const now = new Date().toISOString();
      this.profile.entries.unshift({
        id: crypto.randomUUID(),
        category: category ?? "what_ive_learned",
        text: `${item.title}: ${item.content}`,
        status: "pending",
        source: "private_inbox",
        createdAt: now,
        updatedAt: now,
      });
    }
    if (!item.promotedTo.includes(target)) item.promotedTo.push(target);
    if (item.status === "inbox") item.status = "triaged";
    item.updatedAt = new Date().toISOString();
    return structuredClone(item);
  }

  deleteInbox(id: string) {
    this.inbox = this.inbox.filter((i) => i.id !== id);
  }

  getProfile() {
    return structuredClone(this.profile);
  }

  addProfileEntry(category: AiProfileCategory, text: string): AiProfileEntry {
    const trimmed = text.trim();
    if (!trimmed) throw new Error("Profile entry cannot be empty.");
    this.captureSnapshot("profile", "Before adding profile item");
    const now = new Date().toISOString();
    const entry: AiProfileEntry = {
      id: crypto.randomUUID(),
      category,
      text: trimmed,
      status: "approved",
      source: "manual",
      createdAt: now,
      updatedAt: now,
    };
    this.profile.entries.push(entry);
    return structuredClone(entry);
  }

  approveProfileEntry(id: string): AiProfileEntry {
    const entry = this.profile.entries.find((e) => e.id === id);
    if (!entry) throw new Error("Profile entry not found.");
    this.captureSnapshot("profile", "Before approving profile candidate");
    entry.status = "approved";
    entry.updatedAt = new Date().toISOString();
    return structuredClone(entry);
  }

  updateProfileEntry(id: string, category: AiProfileCategory, text: string): AiProfileEntry {
    const entry = this.profile.entries.find((e) => e.id === id);
    if (!entry) throw new Error("Profile entry not found.");
    this.captureSnapshot("profile", "Before editing profile item");
    entry.category = category;
    entry.text = text.trim();
    entry.updatedAt = new Date().toISOString();
    return structuredClone(entry);
  }

  deleteProfileEntry(id: string) {
    this.captureSnapshot("profile", "Before deleting profile item");
    this.profile.entries = this.profile.entries.filter((e) => e.id !== id);
  }

  toggleProfileCategory(category: AiProfileCategory, enabled: boolean): AiProfileData {
    const set = new Set(this.profile.enabledCategories);
    if (enabled) set.add(category);
    else set.delete(category);
    this.profile.enabledCategories = Array.from(set);
    return this.getProfile();
  }

  exportProfile(format: "markdown" | "json"): CloudActivityExportDto {
    const approved = this.profile.entries.filter(
      (e) => e.status === "approved" && this.profile.enabledCategories.includes(e.category)
    );
    const stamp = new Date().toISOString().slice(0, 10);
    if (format === "json") {
      return {
        filename: `cloak-ai-profile-${stamp}.json`,
        mimeType: "application/json;charset=utf-8",
        content: JSON.stringify({ schema: "regents-cloak.portable-ai-profile.v1", entries: approved }, null, 2),
      };
    }
    const md = ["# Portable AI Profile", "", ...approved.map((e) => `- [${e.category}] ${e.text}`)].join("\n");
    return {
      filename: `cloak-ai-profile-${stamp}.md`,
      mimeType: "text/markdown;charset=utf-8",
      content: md,
    };
  }

  listSnapshots(): KnowledgeSnapshotMeta[] {
    return this.snapshots.map((s) => structuredClone(s.meta));
  }

  captureSnapshot(kind: KnowledgeSnapshotKind, label?: string): KnowledgeSnapshotMeta {
    const payload = JSON.stringify(kind === "inbox" ? this.inbox : this.profile);
    const meta: KnowledgeSnapshotMeta = {
      id: crypto.randomUUID(),
      kind,
      label: label?.trim() || "Manual snapshot",
      sha256: crypto.randomUUID().replaceAll("-", ""),
      byteLen: payload.length,
      createdAt: new Date().toISOString(),
    };
    this.snapshots.unshift({ meta, payload });
    this.snapshots = this.snapshots.slice(0, 50);
    return structuredClone(meta);
  }

  rollbackSnapshot(id: string): KnowledgeSnapshotMeta {
    const found = this.snapshots.find((s) => s.meta.id === id);
    if (!found) throw new Error("Snapshot not found.");
    if (found.meta.kind === "profile") {
      this.captureSnapshot("profile", "Auto-backup before rollback");
      this.profile = JSON.parse(found.payload) as AiProfileData;
    } else if (found.meta.kind === "inbox") {
      this.captureSnapshot("inbox", "Auto-backup before rollback");
      this.inbox = JSON.parse(found.payload) as PrivateInboxItem[];
    }
    return structuredClone(found.meta);
  }

  runFirewallDemo(): SecretFirewallDemoResult {
    return {
      secretBlocked: true,
      bytesSent: 0,
      detectedSecretKinds: ["Stripe Secret Key", "AWS Access Key"],
      samplePiiInput:
        "Email alex.mercer@northstar.example about /Users/alex/Documents/northstar-q4.pdf for Northstar Holdings.",
      maskedPiiOutput: "Email [EMAIL_1] about [PATH_1] for [ENTITY_1].",
      restoredPiiOutput:
        "Email alex.mercer@northstar.example about /Users/alex/Documents/northstar-q4.pdf for Northstar Holdings.",
      piiRoundtripExact: true,
      shieldedEntityCount: 3,
      summary: "Passed (0 bytes sent): blocked 2 secret type(s) and reversibly masked/restored 3 private item(s).",
    };
  }

  listUnifiedActivity(sourceFilter?: string | null): UnifiedActivityEntryDto[] {
    const all: UnifiedActivityEntryDto[] = [
      ...this.audit.map((a) => ({
        id: `perm-${a.id}`,
        timestamp: a.timestamp,
        source: "permission",
        actor: a.appName,
        status: a.decision,
        title: a.scope.replaceAll("_", " "),
        detail: a.detail,
        costText: null,
      })),
      {
        id: "door-demo-1",
        timestamp: new Date(Date.now() - 300_000).toISOString(),
        source: "door",
        actor: "Claude Code",
        status: "scrubbed",
        title: "Answered via Surplus (openai/gpt-4o-mini)",
        detail: "Replaced 2 personal details and restored 2 locally. Prompts never saved.",
        costText: "$0.0002",
      },
      {
        id: "spend-demo-1",
        timestamp: new Date(Date.now() - 300_000).toISOString(),
        source: "spend",
        actor: "Cloak Chat",
        status: "settled",
        title: "Surplus · openai/gpt-4o-mini",
        detail: "Base USDC (Surplus) · Served by together-zdr (40% below list)",
        costText: "$0.0002",
      },
    ];
    const norm = sourceFilter?.trim().toLowerCase();
    return all
      .filter((e) => !norm || norm === "all" || e.source === norm)
      .sort((a, b) => b.timestamp.localeCompare(a.timestamp));
  }

  listGrants() {
    return structuredClone(this.grants);
  }

  listAudit() {
    return structuredClone(this.audit);
  }

  grantPermission(
    appId: string,
    appName: string,
    scope: ContextPermissionScope,
    duration: PermissionDuration,
    allowedProfileCategories: AiProfileCategory[],
    allowedOutputFolder: string | null = null,
    inferenceBudgetMicroUsd: number | null = null
  ): PermissionGrant {
    if (scope === "read_financial_info" || scope === "external_publication") {
      throw new Error("This scope is permanently hard-blocked and can never be granted.");
    }
    const now = Date.now();
    const expiresAt =
      duration === "once"
        ? new Date(now + 5 * 60_000).toISOString()
        : duration === "one_hour"
          ? new Date(now + 60 * 60_000).toISOString()
          : null;
    const grant: PermissionGrant = {
      id: crypto.randomUUID(),
      appId,
      appName,
      scope,
      duration,
      grantedAt: new Date(now).toISOString(),
      expiresAt,
      remainingUses: duration === "once" ? 1 : null,
      allowedProfileCategories:
        scope === "read_ai_profile" && allowedProfileCategories.length === 0
          ? ["about_me", "how_i_work", "my_projects", "what_ive_learned", "my_instructions"]
          : allowedProfileCategories,
      allowedOutputFolder: allowedOutputFolder?.trim() || null,
      inferenceBudgetMicroUsd:
        inferenceBudgetMicroUsd && inferenceBudgetMicroUsd > 0 ? inferenceBudgetMicroUsd : null,
      inferenceSpentMicroUsd: 0,
    };
    this.grants = this.grants.filter((g) => !(g.appId === appId && g.scope === scope));
    this.grants.unshift(grant);
    this.audit.unshift({
      id: crypto.randomUUID(),
      timestamp: new Date(now).toISOString(),
      appId,
      appName,
      scope,
      decision: "allowed",
      detail: `Granted (${duration})`,
    });
    return structuredClone(grant);
  }

  revokeGrant(grantId: string): boolean {
    const found = this.grants.find((g) => g.id === grantId);
    if (!found) return false;
    this.grants = this.grants.filter((g) => g.id !== grantId);
    this.audit.unshift({
      id: crypto.randomUUID(),
      timestamp: new Date().toISOString(),
      appId: found.appId,
      appName: found.appName,
      scope: found.scope,
      decision: "revoked",
      detail: "Grant revoked by user.",
    });
    return true;
  }

  previewPermissionHud(): ContextPermissionPrompt {
    const prompt: ContextPermissionPrompt = {
      promptId: crypto.randomUUID(),
      appId: "app-claude-code",
      appName: "Claude Code",
      scope: "read_ai_profile",
      scopeTitle: "Read Portable AI Profile",
      detail: "Preview: requesting approved Portable AI Profile categories via MCP",
      timeoutSeconds: 25,
    };
    this.activePrompt = prompt;
    this.promptListeners.forEach((cb) => cb(prompt));
    return prompt;
  }

  getActivePrompt() {
    return this.activePrompt ? structuredClone(this.activePrompt) : null;
  }

  respondPrompt(promptId: string, decision: ContextPermissionDecision) {
    if (this.activePrompt?.promptId === promptId) {
      if (decision.allowed) {
        this.grantPermission(
          this.activePrompt.appId,
          this.activePrompt.appName,
          this.activePrompt.scope,
          decision.duration ?? "once",
          decision.allowedProfileCategories
        );
      } else {
        this.audit.unshift({
          id: crypto.randomUUID(),
          timestamp: new Date().toISOString(),
          appId: this.activePrompt.appId,
          appName: this.activePrompt.appName,
          scope: this.activePrompt.scope,
          decision: "denied",
          detail: "Denied in Permission HUD.",
        });
      }
      this.activePrompt = null;
    }
  }

  subscribePrompt(cb: (p: ContextPermissionPrompt) => void): UnlistenFn {
    this.promptListeners.add(cb);
    return () => this.promptListeners.delete(cb);
  }
}

const mock = new ParityBrowserMock();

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
  // Pillar 1: Surplus Intelligence
  setSurplusApiKey: async (apiKey: string | null): Promise<ProviderCredentialsStatusDto> => {
    if (isTauriRuntime()) {
      return invoke("set_surplus_api_key", { apiKey });
    }
    mock.setSurplusKey(apiKey);
    return {
      hasNearKey: false,
      hasVeniceKey: false,
      hasSurplusKey: mock.hasSurplusKey(),
      nearSidecarAvailable: true,
      nearSidecarPath: null,
      senderSidecarAvailable: true,
      torSocksAvailable: true,
      torSocksAddr: "127.0.0.1:9050",
      activeLocalServerUrl: "http://127.0.0.1:11434",
    };
  },

  updateSurplusSettings: async (
    patch: SurplusSettingsPatchDto,
    currentState?: AppStateSnapshot
  ): Promise<AppStateSnapshot> => {
    if (isTauriRuntime()) {
      return invoke("update_surplus_settings", { patch });
    }
    return {
      ...(currentState as AppStateSnapshot),
      surplusPrivacyLevel: patch.privacyLevel ?? currentState?.surplusPrivacyLevel ?? "zero_retention",
      surplusRequireZdr: patch.requireZdr ?? currentState?.surplusRequireZdr ?? true,
      surplusTrustedOnly: patch.trustedOnly ?? currentState?.surplusTrustedOnly ?? true,
      surplusRouteObjective: patch.routeObjective ?? currentState?.surplusRouteObjective ?? "price",
      surplusMinDiscountPct:
        patch.minDiscountPct !== undefined ? patch.minDiscountPct : (currentState?.surplusMinDiscountPct ?? null),
      surplusProviderPin:
        patch.providerPin !== undefined ? patch.providerPin : (currentState?.surplusProviderPin ?? null),
      surplusMaxTurnMicroUSD: patch.maxTurnMicroUSD ?? currentState?.surplusMaxTurnMicroUSD ?? 250_000,
      surplusPreferPermit2Upto: patch.preferPermit2Upto ?? currentState?.surplusPreferPermit2Upto ?? false,
    };
  },

  listSurplusModels: (): Promise<SurplusCatalogModel[]> =>
    isTauriRuntime() ? invoke("list_surplus_models") : Promise.resolve(structuredClone(SAMPLE_SURPLUS_MODELS)),

  listSurplusProviders: (): Promise<SurplusProviderCatalog> =>
    isTauriRuntime() ? invoke("list_surplus_providers") : Promise.resolve(mock.listProviders()),

  surplusPermit2Status: (): Promise<SurplusPermit2Status> =>
    isTauriRuntime() ? invoke("surplus_permit2_status") : Promise.resolve(mock.permit2Status()),

  surplusPermit2Approve: (amountMicroUsd: number): Promise<string> =>
    isTauriRuntime()
      ? invoke("surplus_permit2_approve", { amountMicroUsd })
      : Promise.resolve(mock.approvePermit2(amountMicroUsd)),

  probeSurplusRoute: (model?: string | null): Promise<SurplusRouteProbeResult> =>
    isTauriRuntime() ? invoke("probe_surplus_route", { model: model ?? null }) : Promise.resolve(mock.probeRoute(model ?? undefined)),

  clearSurplusUncertainPayment: async (currentState?: AppStateSnapshot): Promise<AppStateSnapshot> => {
    if (isTauriRuntime()) {
      return invoke("clear_surplus_uncertain_payment");
    }
    return {
      ...(currentState as AppStateSnapshot),
      surplusUncertainPayment: null,
    };
  },

  // Pillar 2: Zero-Network Cost Estimates & Tray Credit Glance
  estimateCloudTurnCost: (
    route: DoorRoute,
    model: string,
    messages: string[]
  ): Promise<CloudCostEstimate> => {
    if (isTauriRuntime()) {
      return invoke("estimate_cloud_turn_cost", { route, model, messages });
    }
    const approxInputTokens = messages.reduce(
      (sum, m) => sum + Math.max(1, Math.ceil((m.length + 3) / 4)) + 4,
      0
    );
    const catalog = SAMPLE_SURPLUS_MODELS.find((m) => m.id === model);
    const inP = catalog?.surplusInputUsdPerMtok ?? 0.25;
    const outP = catalog?.surplusOutputUsdPerMtok ?? 1.0;
    const low = Math.max(1, Math.round(approxInputTokens * inP + 250 * outP));
    const high = Math.max(low, Math.round(approxInputTokens * inP + 1000 * outP));
    return Promise.resolve({
      route,
      model,
      approxInputTokens,
      typicalReplyMinTokens: 250,
      typicalReplyMaxTokens: 1000,
      lowMicroUSD: low,
      highMicroUSD: high,
      fundingSourceLabel: route === "surplus" ? "Surplus Base USDC (x402)" : "Cloud credits",
      availableCapacityNote: route === "surplus" ? "Per-turn cap $0.25 · ZDR required" : null,
      isCapacityWarning: false,
      displayRange: `Est. $${(low / 1_000_000).toFixed(4)} – $${(high / 1_000_000).toFixed(4)}`,
    });
  },

  getTrayCreditGlance: (): Promise<CloudCreditGlance | null> =>
    isTauriRuntime()
      ? invoke("get_tray_credit_glance")
      : Promise.resolve({
          kind: "veniceDiem",
          tone: "green",
          headline: "4.82 DIEM daily credit available",
          detail: "Refreshes daily · separate from your Base USDC wallet.",
          actionLabel: "Open Funds",
        }),

  // Pillar 3: Private Inbox, Portable AI Profile, Knowledge History, Firewall Demo, Activity, Permissions
  listPrivateInbox: (): Promise<PrivateInboxItem[]> =>
    isTauriRuntime() ? invoke("list_private_inbox") : Promise.resolve(mock.listInbox()),

  addPrivateInboxItem: (
    title: string | null,
    content: string,
    source: PrivateInboxSource,
    sourceLabel: string | null = null
  ): Promise<PrivateInboxItem> =>
    isTauriRuntime()
      ? invoke("add_private_inbox_item", { title, content, source, sourceLabel })
      : Promise.resolve().then(() => mock.addInbox(title, content, source, sourceLabel)),

  addPrivateInboxFile: (path: string): Promise<PrivateInboxItem> =>
    isTauriRuntime()
      ? invoke("add_private_inbox_file", { path })
      : Promise.resolve().then(() => {
          const name = path.split(/[\\/]/).pop() ?? path;
          return mock.addInbox(name, `Local file text captured from ${name}.`, "file", name);
        }),

  setPrivateInboxStatus: (id: string, status: PrivateInboxStatus): Promise<PrivateInboxItem> =>
    isTauriRuntime()
      ? invoke("set_private_inbox_status", { id, status })
      : Promise.resolve().then(() => mock.setInboxStatus(id, status)),

  promoteInboxItem: (
    id: string,
    target: "ai_profile" | "memory" | "library",
    category?: AiProfileCategory,
    folderId?: string | null
  ): Promise<PrivateInboxItem> =>
    isTauriRuntime()
      ? invoke("promote_inbox_item", {
          id,
          target,
          category: category ?? null,
          folderId: folderId ?? null,
        })
      : Promise.resolve().then(() => mock.promoteInbox(id, target, category)),

  deletePrivateInboxItem: (id: string): Promise<void> =>
    isTauriRuntime()
      ? invoke("delete_private_inbox_item", { id })
      : Promise.resolve().then(() => mock.deleteInbox(id)),

  getAiProfile: (): Promise<AiProfileData> =>
    isTauriRuntime() ? invoke("get_ai_profile") : Promise.resolve(mock.getProfile()),

  addAiProfileEntry: (category: AiProfileCategory, text: string): Promise<AiProfileEntry> =>
    isTauriRuntime()
      ? invoke("add_ai_profile_entry", { category, text })
      : Promise.resolve().then(() => mock.addProfileEntry(category, text)),

  approveAiProfileEntry: (id: string): Promise<AiProfileEntry> =>
    isTauriRuntime()
      ? invoke("approve_ai_profile_entry", { id })
      : Promise.resolve().then(() => mock.approveProfileEntry(id)),

  updateAiProfileEntry: (
    id: string,
    category: AiProfileCategory,
    text: string
  ): Promise<AiProfileEntry> =>
    isTauriRuntime()
      ? invoke("update_ai_profile_entry", { id, category, text })
      : Promise.resolve().then(() => mock.updateProfileEntry(id, category, text)),

  deleteAiProfileEntry: (id: string): Promise<void> =>
    isTauriRuntime()
      ? invoke("delete_ai_profile_entry", { id })
      : Promise.resolve().then(() => mock.deleteProfileEntry(id)),

  toggleAiProfileCategory: (
    category: AiProfileCategory,
    enabled: boolean
  ): Promise<AiProfileData> =>
    isTauriRuntime()
      ? invoke("toggle_ai_profile_category", { category, enabled })
      : Promise.resolve().then(() => mock.toggleProfileCategory(category, enabled)),

  importAiProfileFile: (path: string): Promise<AiProfileEntry[]> =>
    isTauriRuntime()
      ? invoke("import_ai_profile_file", { path })
      : Promise.resolve([
          mock.addProfileEntry("what_ive_learned", `Imported candidate from ${path.split(/[\\/]/).pop() ?? path}`),
        ]),

  exportAiProfile: (format: "markdown" | "json"): Promise<CloudActivityExportDto> =>
    isTauriRuntime()
      ? invoke("export_ai_profile", { format })
      : Promise.resolve(mock.exportProfile(format)),

  listKnowledgeSnapshots: (): Promise<KnowledgeSnapshotMeta[]> =>
    isTauriRuntime() ? invoke("list_knowledge_snapshots") : Promise.resolve(mock.listSnapshots()),

  captureKnowledgeSnapshot: (
    kind: KnowledgeSnapshotKind,
    label?: string | null
  ): Promise<KnowledgeSnapshotMeta> =>
    isTauriRuntime()
      ? invoke("capture_knowledge_snapshot", { kind, label: label ?? null })
      : Promise.resolve(mock.captureSnapshot(kind, label ?? undefined)),

  rollbackKnowledgeSnapshot: (snapshotId: string): Promise<KnowledgeSnapshotMeta> =>
    isTauriRuntime()
      ? invoke("rollback_knowledge_snapshot", { snapshotId })
      : Promise.resolve().then(() => mock.rollbackSnapshot(snapshotId)),

  runSecretFirewallDemo: (): Promise<SecretFirewallDemoResult> =>
    isTauriRuntime() ? invoke("run_secret_firewall_demo") : Promise.resolve(mock.runFirewallDemo()),

  listUnifiedActivity: (sourceFilter?: string | null): Promise<UnifiedActivityEntryDto[]> =>
    isTauriRuntime()
      ? invoke("list_unified_activity", { sourceFilter: sourceFilter ?? null })
      : Promise.resolve(mock.listUnifiedActivity(sourceFilter)),

  listPermissionGrants: (): Promise<PermissionGrant[]> =>
    isTauriRuntime() ? invoke("list_permission_grants") : Promise.resolve(mock.listGrants()),

  listPermissionAudit: (): Promise<PermissionAuditEntry[]> =>
    isTauriRuntime() ? invoke("list_permission_audit") : Promise.resolve(mock.listAudit()),

  grantContextPermission: (
    appId: string,
    scope: ContextPermissionScope,
    duration: PermissionDuration,
    allowedProfileCategories: AiProfileCategory[] = [],
    appName = "Connected App",
    allowedOutputFolder: string | null = null,
    inferenceBudgetMicroUsd: number | null = null
  ): Promise<PermissionGrant> =>
    isTauriRuntime()
      ? invoke("grant_context_permission", {
          appId,
          scope,
          duration,
          allowedProfileCategories,
          allowedOutputFolder,
          inferenceBudgetMicroUsd,
        })
      : Promise.resolve().then(() =>
          mock.grantPermission(
            appId,
            appName,
            scope,
            duration,
            allowedProfileCategories,
            allowedOutputFolder,
            inferenceBudgetMicroUsd
          )
        ),

  revokeContextPermission: (grantId: string): Promise<boolean> =>
    isTauriRuntime()
      ? invoke("revoke_context_permission", { grantId })
      : Promise.resolve(mock.revokeGrant(grantId)),

  getActivePermissionPrompt: (): Promise<ContextPermissionPrompt | null> =>
    isTauriRuntime()
      ? invoke("get_active_permission_prompt")
      : Promise.resolve(mock.getActivePrompt()),

  respondPermissionPrompt: (
    promptId: string,
    decision: ContextPermissionDecision
  ): Promise<void> =>
    isTauriRuntime()
      ? invoke("respond_permission_prompt", { promptId, decision })
      : Promise.resolve().then(() => mock.respondPrompt(promptId, decision)),

  previewPermissionHud: (): Promise<ContextPermissionPrompt> =>
    isTauriRuntime()
      ? invoke("preview_permission_hud")
      : Promise.resolve(mock.previewPermissionHud()),

  onPermissionPrompt: async (
    handler: (prompt: ContextPermissionPrompt) => void
  ): Promise<UnlistenFn> => {
    if (isTauriRuntime()) {
      return listen<ContextPermissionPrompt>(EVENT_PERMISSION_PROMPT, (ev) =>
        handler(ev.payload)
      );
    }
    return mock.subscribePrompt(handler);
  },
};
