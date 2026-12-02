import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type {
  ActivityEntryDto,
  AppStateSnapshot,
  ChatTurnRequest,
  ChatTurnResponse,
  ConnectedAppDto,
  CreatedAppResponse,
  DetectedCodingTool,
  DoorConnectionCheck,
  DoorRoute,
  FirewallLevel,
  FirewallPreset,
  FirewallRulePatch,
  FirewallSettingsSnapshot,
  ScrubPreviewResult,
  SecurityProfile,
  SpendPolicyPatch,
  TripwireDecision,
  TripwirePromptEvent,
  WireOutcome,
} from "../types/cloak";

export const EVENT_STATE_CHANGED = "cloak://state-changed";
export const EVENT_TRIPWIRE_PROMPT = "cloak://tripwire-prompt";

declare global {
  interface Window {
    __TAURI_INTERNALS__?: unknown;
  }
}

export function isTauriRuntime(): boolean {
  return typeof window !== "undefined" && typeof window.__TAURI_INTERNALS__ !== "undefined";
}

// ---------------------------------------------------------------------------
// Browser-preview stateful fallback (mirrors Rust `src-tauri/src/lib.rs` 1:1)
// ---------------------------------------------------------------------------

function detectFirewallLevel(s: FirewallSettingsSnapshot): FirewallLevel {
  if (
    !(
      s.blockSecrets &&
      s.tripwireHud &&
      s.maskEntities &&
      s.neuralPiiFailurePolicyIsBlock &&
      s.spendGuardEnabled &&
      s.tokenTor &&
      s.cover &&
      !s.boundlessAttribution
    )
  ) {
    return "custom";
  }
  if (
    s.nearTor &&
    s.nearRequireSignature &&
    s.rewriteMode === "automatic" &&
    s.clipboardSecretGuard &&
    s.securityProfile !== "privateCloud"
  ) {
    return "paranoid";
  }
  if (
    s.nearTor &&
    s.nearRequireSignature &&
    s.rewriteMode === "automatic" &&
    !s.clipboardSecretGuard
  ) {
    return "strict";
  }
  if (
    !s.nearTor &&
    !s.nearRequireSignature &&
    s.rewriteMode === "review" &&
    !s.clipboardSecretGuard
  ) {
    return "standard";
  }
  return "custom";
}

function customHighlights(s: FirewallSettingsSnapshot): string[] {
  const notes: string[] = [];
  if (!s.blockSecrets) notes.push("Secret blocking off");
  else if (!s.tripwireHud) notes.push("Tripwire banner off");
  if (!s.maskEntities) notes.push("Personal detail masking off");
  if (!s.neuralPiiFailurePolicyIsBlock) notes.push("Degraded regex-only fallback");
  if (!s.spendGuardEnabled) notes.push("Spend cap off");
  if (!s.tokenTor) notes.push("Direct HTTPS (no Tor) on Boundless/Venice");
  if (!s.cover) notes.push("Cover traffic off");
  if (s.boundlessAttribution) notes.push("Boundless app header on");
  if (s.rewriteMode === "off") notes.push("Prompt rewriting off");
  if (s.clipboardSecretGuard && s.securityProfile === "privateCloud") {
    notes.push("Clipboard Guard on");
  }
  if (s.nearTor !== s.nearRequireSignature) {
    notes.push(s.nearTor ? "NEAR Tor on" : "NEAR signatures required");
  }
  return notes;
}

function browserScrub(
  text: string,
  maskEntities: boolean,
  privateWords: string
): ScrubPreviewResult {
  let scrubbed = text;
  let secretCount = 0;
  const secretKinds: string[] = [];
  let entityCount = 0;

  const pushKind = (k: string) => {
    if (!secretKinds.includes(k)) secretKinds.push(k);
  };

  const patterns: Array<[RegExp, string, string]> = [
    [
      /-----BEGIN [A-Z ]*PRIVATE KEY-----[\s\S]*?-----END [A-Z ]*PRIVATE KEY-----/g,
      "PEM Private Key",
      "[REDACTED_PEM_PRIVATE_KEY]",
    ],
    [/\bsk-ant-[A-Za-z0-9_-]{18,}\b/g, "Anthropic API Key", "[REDACTED_ANTHROPIC_KEY]"],
    [/\bsk-(?:proj-)?[A-Za-z0-9_-]{20,}\b/g, "OpenAI API Key", "[REDACTED_OPENAI_KEY]"],
    [/\b(?:AKIA|ASIA)[A-Z0-9]{16}\b/g, "AWS Access Key", "[REDACTED_AWS_KEY]"],
    [/\b(?:ghp_|gho_|github_pat_)[A-Za-z0-9_]{20,}\b/g, "GitHub Token", "[REDACTED_GITHUB_TOKEN]"],
    [/\b(?:sk_live_|rk_live_)[A-Za-z0-9]{18,}\b/g, "Stripe Live Key", "[REDACTED_STRIPE_KEY]"],
    [/\beyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\b/g, "JWT Bearer Token", "[REDACTED_JWT]"],
    [/\b0x[a-fA-F0-9]{64}\b/g, "Wallet Private Key", "[REDACTED_PRIVATE_KEY]"],
    [
      /\b[A-Z0-9_]*(?:API_KEY|SECRET|PRIVATE_KEY|TOKEN|PASSWORD)=[^\s'"]{12,}/g,
      "Env Secret",
      "[REDACTED_ENV_SECRET]",
    ],
  ];

  for (const [re, kind, placeholder] of patterns) {
    scrubbed = scrubbed.replace(re, () => {
      secretCount += 1;
      pushKind(kind);
      return placeholder;
    });
  }

  if (maskEntities) {
    const words = privateWords
      .split(/[,;\n]/)
      .map((w) => w.trim())
      .filter((w) => w.length >= 2);
    words.forEach((word, i) => {
      const escaped = word.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
      const re = new RegExp(escaped, "gi");
      scrubbed = scrubbed.replace(re, () => {
        entityCount += 1;
        return `[PRIVATE_${i + 1}]`;
      });
    });

    let emailN = 0;
    scrubbed = scrubbed.replace(/\b[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}\b/g, () => {
      emailN += 1;
      entityCount += 1;
      return `[EMAIL_${emailN}]`;
    });

    let walletN = 0;
    scrubbed = scrubbed.replace(/\b0x[a-fA-F0-9]{40}\b/g, () => {
      walletN += 1;
      entityCount += 1;
      return `[WALLET_${walletN}]`;
    });

    let ensN = 0;
    scrubbed = scrubbed.replace(/\b[a-z0-9-]{3,}\.eth\b/gi, () => {
      ensN += 1;
      entityCount += 1;
      return `[ENS_${ensN}]`;
    });

    let pathN = 0;
    scrubbed = scrubbed.replace(/(?:C:\\Users\\[^\s,;]+|\/Users\/[^\s,;]+|\\\\wsl\$\\[^\s,;]+)/gi, () => {
      pathN += 1;
      entityCount += 1;
      return `[PATH_${pathN}]`;
    });
  }

  return { scrubbed, secretCount, secretKinds, entityCount };
}

class BrowserMockBackend {
  private state: AppStateSnapshot;
  private tools: DetectedCodingTool[];
  private apps: ConnectedAppDto[];
  private activity: ActivityEntryDto[];
  private stateListeners = new Set<(snap: AppStateSnapshot) => void>();
  private tripwireListeners = new Set<(prompt: TripwirePromptEvent) => void>();

  constructor() {
    const now = Date.now();
    const snap: FirewallSettingsSnapshot = {
      securityProfile: "privateCloud",
      blockSecrets: true,
      tripwireHud: true,
      maskEntities: true,
      neuralPiiFailurePolicyIsBlock: true,
      spendGuardEnabled: true,
      rewriteMode: "review",
      tokenTor: true,
      nearTor: false,
      nearRequireSignature: false,
      cover: true,
      clipboardSecretGuard: false,
      boundlessAttribution: false,
    };

    this.state = {
      securityProfile: "privateCloud",
      firewallLevel: "standard",
      firewallSnapshot: snap,
      firewallCustomHighlights: [],
      doorPort: 8742,
      doorRunning: true,
      doorPaused: false,
      defaultRoute: "local",
      defaultModel: "Inkling 2 Mini (2.6 bpw GGUF)",
      smartAutoFailover: false,
      privateWords: "",
      spendPolicy: {
        enabled: true,
        dailyLimitMicroUsd: 5_000_000,
        monthlyLimitMicroUsd: 50_000_000,
        perCallLimitMicroUsd: 500_000,
        allowedNetworks: ["ethereum", "base", "tempo", "arc"],
      },
      spendSnapshot: {
        spentTodayMicroUsd: 420_000,
        reservedMicroUsd: 0,
        spentThisMonthMicroUsd: 6_840_000,
        reservedThisMonthMicroUsd: 0,
        corruptLedgerReason: null,
        quarantinedFile: null,
        recentReceipts: [
          {
            id: "rcpt-1",
            timestamp: new Date(now - 18 * 60_000).toISOString(),
            service: "Codex (WSL2) · Qwen3.8-27B",
            network: "base",
            asset: "USDC",
            leavesThisPc: "Encrypted TEE payload only",
            authorizedMaxMicroUsd: 250_000,
            actualChargeMicroUsd: 240_000,
            status: "settled",
          },
          {
            id: "rcpt-2",
            timestamp: new Date(now - 46 * 60_000).toISOString(),
            service: "Claude Code · Venice",
            network: "base",
            asset: "USDC",
            leavesThisPc: "Scrubbed prompt over Tor",
            authorizedMaxMicroUsd: 200_000,
            actualChargeMicroUsd: 180_000,
            status: "settled",
          },
        ],
      },
      platform: "windows",
    };

    this.tools = [
      { id: "claude-code", name: "Claude Code", path: "C:\\Users\\dev\\AppData\\Roaming\\npm\\claude.cmd", wired: true, wsl: false },
      { id: "opencode", name: "OpenCode", path: "C:\\Users\\dev\\.local\\bin\\opencode.exe", wired: false, wsl: false },
      { id: "goose", name: "Goose", path: "C:\\Users\\dev\\.local\\bin\\goose.exe", wired: false, wsl: false },
      { id: "grok-build", name: "Grok Build", path: "C:\\Users\\dev\\AppData\\Local\\Programs\\Grok Build\\Grok Build.exe", wired: false, wsl: false },
      { id: "codex", name: "Codex", path: "\\\\wsl$\\Ubuntu\\home\\dev\\.npm-global\\bin\\codex", wired: true, wsl: true },
      { id: "prime-agent", name: "Prime Agent", path: "C:\\Users\\dev\\.cargo\\bin\\prime-agent.exe", wired: false, wsl: false },
      { id: "fx", name: "fx (Vercel Labs)", path: "\\\\wsl$\\Ubuntu\\usr\\local\\bin\\fx", wired: false, wsl: true },
      { id: "hermes", name: "Hermes", path: "C:\\Users\\dev\\.local\\bin\\hermes.exe", wired: false, wsl: false },
      { id: "aider", name: "Aider", path: "C:\\Users\\dev\\AppData\\Local\\Programs\\Python\\Scripts\\aider.exe", wired: false, wsl: false },
      { id: "cline", name: "Cline", path: "C:\\Users\\dev\\AppData\\Roaming\\npm\\cline.cmd", wired: false, wsl: false },
      { id: "continue", name: "Continue", path: "C:\\Users\\dev\\.continue\\bin\\cn.exe", wired: false, wsl: false },
      { id: "zed", name: "Zed", path: "C:\\Users\\dev\\AppData\\Local\\Programs\\Zed\\Zed.exe", wired: false, wsl: false },
    ];

    this.apps = [
      {
        id: "app-claude",
        name: "Claude Code",
        keyPrefix: "ck_win_7f2a…",
        route: null,
        effectiveRoute: "local",
        paused: false,
        spentTodayMicroUsd: 180_000,
        dailyLimitMicroUsd: 5_000_000,
        createdAt: new Date(now - 3 * 3600_000).toISOString(),
      },
      {
        id: "app-codex",
        name: "Codex (WSL2)",
        keyPrefix: "ck_win_4b9e…",
        route: "near",
        effectiveRoute: "near",
        paused: false,
        spentTodayMicroUsd: 240_000,
        dailyLimitMicroUsd: 5_000_000,
        createdAt: new Date(now - 2 * 3600_000).toISOString(),
      },
    ];

    this.activity = [
      {
        id: "act-1",
        timestamp: new Date(now - 6 * 60_000).toISOString(),
        appName: "Claude Code",
        route: "venice",
        model: "qwen3-235b-a22b",
        status: "blocked",
        secretsBlocked: 1,
        entitiesMasked: 2,
        secretKinds: ["AWS Access Key"],
        costMicroUsd: 0,
        summary: "Blocked 1 secret before cloud dispatch ($0 spent)",
        destinationHost: "api.venice.ai (Zero-retention)",
        privacyMode: "Fail-closed Privacy Shield · Tripwire",
        signatureStatus: null,
        redactedWirePreview:
          "[BLOCKED BEFORE SEND] Detected [AWS Access Key] in tool_result payload; 0 bytes transmitted.",
      },
      {
        id: "act-2",
        timestamp: new Date(now - 18 * 60_000).toISOString(),
        appName: "Codex (WSL2)",
        route: "near",
        model: "Qwen/Qwen3.8-27B",
        status: "scrubbed",
        secretsBlocked: 0,
        entitiesMasked: 3,
        secretKinds: [],
        costMicroUsd: 240_000,
        summary: "Masked 3 personal details · NEAR E2EE v3",
        destinationHost: "cloud-api.near.ai (Intel TDX + GPU TEE)",
        privacyMode: "NEAR E2EE v3 · Direct TEE",
        signatureStatus: "Model TEE signed (Ed25519)",
        redactedWirePreview:
          "Refactor [PATH_1]\\src\\billing.rs for [ORG_1] and verify contact [EMAIL_1].",
      },
      {
        id: "act-3",
        timestamp: new Date(now - 35 * 60_000).toISOString(),
        appName: "Cloak Chat",
        route: "local",
        model: "Inkling 2 Mini (2.6 bpw GGUF · CUDA)",
        status: "allowed",
        secretsBlocked: 0,
        entitiesMasked: 0,
        secretKinds: [],
        costMicroUsd: 0,
        summary: "Answered locally on this PC · 0 bytes sent to cloud",
        destinationHost: "127.0.0.1 (Local llama.cpp)",
        privacyMode: "100% Local PC · llama.cpp",
        signatureStatus: null,
        redactedWirePreview:
          "Local loopback turn on 127.0.0.1 — no external network connection opened.",
      },
    ];
  }

  private recompute(): AppStateSnapshot {
    const fw = this.state.firewallSnapshot;
    const p = fw.securityProfile;
    if (p === "anonCloud") {
      fw.tokenTor = true;
      fw.cover = true;
      fw.boundlessAttribution = false;
      if (fw.rewriteMode === "off") fw.rewriteMode = "automatic";
    }
    if (p === "localOnly") {
      fw.boundlessAttribution = false;
      this.state.defaultRoute = "local";
    }
    this.state.securityProfile = p;
    this.state.firewallLevel = detectFirewallLevel(fw);
    this.state.firewallCustomHighlights =
      this.state.firewallLevel === "custom" ? customHighlights(fw) : [];
    const cloned = structuredClone(this.state);
    this.stateListeners.forEach((cb) => cb(cloned));
    return cloned;
  }

  subscribeState(cb: (s: AppStateSnapshot) => void): UnlistenFn {
    this.stateListeners.add(cb);
    return () => this.stateListeners.delete(cb);
  }

  subscribeTripwire(cb: (p: TripwirePromptEvent) => void): UnlistenFn {
    this.tripwireListeners.add(cb);
    return () => this.tripwireListeners.delete(cb);
  }

  getAppState(): AppStateSnapshot {
    return structuredClone(this.state);
  }

  setSecurityProfile(profile: SecurityProfile): AppStateSnapshot {
    this.state.firewallSnapshot.securityProfile = profile;
    return this.recompute();
  }

  applyFirewallPreset(preset: FirewallPreset): AppStateSnapshot {
    const cur = this.state.firewallSnapshot;
    if (preset === "standard") {
      this.state.firewallSnapshot = {
        securityProfile: cur.securityProfile,
        blockSecrets: true,
        tripwireHud: true,
        maskEntities: true,
        neuralPiiFailurePolicyIsBlock: true,
        spendGuardEnabled: true,
        rewriteMode: "review",
        tokenTor: true,
        nearTor: false,
        nearRequireSignature: false,
        cover: true,
        clipboardSecretGuard: false,
        boundlessAttribution: false,
      };
    } else if (preset === "strict") {
      this.state.firewallSnapshot = {
        securityProfile: cur.securityProfile,
        blockSecrets: true,
        tripwireHud: true,
        maskEntities: true,
        neuralPiiFailurePolicyIsBlock: true,
        spendGuardEnabled: true,
        rewriteMode: "automatic",
        tokenTor: true,
        nearTor: true,
        nearRequireSignature: true,
        cover: true,
        clipboardSecretGuard: false,
        boundlessAttribution: false,
      };
    } else {
      const nextProfile: SecurityProfile =
        cur.securityProfile === "privateCloud" ? "anonCloud" : cur.securityProfile;
      this.state.firewallSnapshot = {
        securityProfile: nextProfile,
        blockSecrets: true,
        tripwireHud: true,
        maskEntities: true,
        neuralPiiFailurePolicyIsBlock: true,
        spendGuardEnabled: true,
        rewriteMode: "automatic",
        tokenTor: true,
        nearTor: true,
        nearRequireSignature: true,
        cover: true,
        clipboardSecretGuard: true,
        boundlessAttribution: false,
      };
    }
    this.state.spendPolicy.enabled = this.state.firewallSnapshot.spendGuardEnabled;
    return this.recompute();
  }

  updateFirewallRule(patch: FirewallRulePatch): AppStateSnapshot {
    const fw = this.state.firewallSnapshot;
    if (patch.blockSecrets !== undefined) fw.blockSecrets = patch.blockSecrets;
    if (patch.tripwireHud !== undefined) fw.tripwireHud = patch.tripwireHud;
    if (patch.maskEntities !== undefined) fw.maskEntities = patch.maskEntities;
    if (patch.neuralPiiFailurePolicyIsBlock !== undefined)
      fw.neuralPiiFailurePolicyIsBlock = patch.neuralPiiFailurePolicyIsBlock;
    if (patch.spendGuardEnabled !== undefined) {
      fw.spendGuardEnabled = patch.spendGuardEnabled;
      this.state.spendPolicy.enabled = patch.spendGuardEnabled;
    }
    if (patch.rewriteMode !== undefined) fw.rewriteMode = patch.rewriteMode;
    if (patch.tokenTor !== undefined) fw.tokenTor = patch.tokenTor;
    if (patch.nearTor !== undefined) fw.nearTor = patch.nearTor;
    if (patch.nearRequireSignature !== undefined)
      fw.nearRequireSignature = patch.nearRequireSignature;
    if (patch.cover !== undefined) fw.cover = patch.cover;
    if (patch.clipboardSecretGuard !== undefined)
      fw.clipboardSecretGuard = patch.clipboardSecretGuard;
    if (patch.boundlessAttribution !== undefined)
      fw.boundlessAttribution = patch.boundlessAttribution;
    if (patch.privateWords !== undefined) this.state.privateWords = patch.privateWords;
    return this.recompute();
  }

  updateSpendPolicy(patch: SpendPolicyPatch): AppStateSnapshot {
    if (patch.enabled !== undefined) {
      this.state.spendPolicy.enabled = patch.enabled;
      this.state.firewallSnapshot.spendGuardEnabled = patch.enabled;
    }
    if (patch.dailyLimitMicroUsd !== undefined) {
      this.state.spendPolicy.dailyLimitMicroUsd = patch.dailyLimitMicroUsd;
    }
    if (patch.clearMonthlyLimit) {
      this.state.spendPolicy.monthlyLimitMicroUsd = null;
    } else if (patch.monthlyLimitMicroUsd !== undefined) {
      this.state.spendPolicy.monthlyLimitMicroUsd = patch.monthlyLimitMicroUsd;
    }
    if (patch.perCallLimitMicroUsd !== undefined) {
      this.state.spendPolicy.perCallLimitMicroUsd = patch.perCallLimitMicroUsd;
    }
    if (patch.allowedNetworks !== undefined) {
      this.state.spendPolicy.allowedNetworks = patch.allowedNetworks;
    }
    return this.recompute();
  }

  setDoorPaused(paused: boolean): AppStateSnapshot {
    this.state.doorPaused = paused;
    return this.recompute();
  }

  setDefaultRoute(
    route: DoorRoute,
    model?: string,
    smartAutoFailover?: boolean
  ): AppStateSnapshot {
    this.state.defaultRoute = route;
    if (model) this.state.defaultModel = model;
    if (smartAutoFailover !== undefined) this.state.smartAutoFailover = smartAutoFailover;
    return this.recompute();
  }

  detectCodingTools(): DetectedCodingTool[] {
    return structuredClone(this.tools);
  }

  wireCodingTool(toolId: string): WireOutcome {
    const tool = this.tools.find((t) => t.id === toolId);
    if (!tool) throw new Error(`Unknown coding tool '${toolId}'`);
    tool.wired = true;
    const keyPrefix = `ck_win_${Math.random().toString(16).slice(2, 6)}…`;
    const label = tool.wsl ? `${tool.name} (WSL2)` : tool.name;
    this.apps = this.apps.filter((a) => a.name !== label && a.name !== tool.name);
    this.apps.push({
      id: `app-${tool.id}`,
      name: label,
      keyPrefix,
      route: null,
      effectiveRoute: this.state.defaultRoute,
      paused: false,
      spentTodayMicroUsd: 0,
      dailyLimitMicroUsd: this.state.spendPolicy.enabled
        ? this.state.spendPolicy.dailyLimitMicroUsd
        : null,
      createdAt: new Date().toISOString(),
    });
    this.recompute();
    return {
      toolId: tool.id,
      toolName: tool.name,
      mode: tool.wsl ? "wsl2-config" : "windows-config",
      configPath: tool.wsl
        ? `\\\\wsl$\\Ubuntu\\home\\dev\\.${tool.id}\\config.json`
        : `%USERPROFILE%\\.${tool.id}\\settings.json`,
      summary: `Wired ${tool.name} to http://127.0.0.1:${this.state.doorPort} with scoped key ${keyPrefix}. Original config backed up for 1-click restore.`,
      launchHint:
        tool.id === "claude-code"
          ? `$env:ANTHROPIC_BASE_URL="http://127.0.0.1:${this.state.doorPort}"; claude`
          : `$env:OPENAI_BASE_URL="http://127.0.0.1:${this.state.doorPort}/v1"; ${tool.id}`,
    };
  }

  unwireCodingTool(toolId: string): boolean {
    const tool = this.tools.find((t) => t.id === toolId);
    if (!tool) return false;
    tool.wired = false;
    this.apps = this.apps.filter(
      (a) => a.name !== tool.name && a.name !== `${tool.name} (WSL2)`
    );
    this.recompute();
    return true;
  }

  testDoorConnection(): DoorConnectionCheck {
    if (this.state.doorPaused) {
      return {
        ok: false,
        statusCode: 423,
        latencyMs: 3,
        summary: "423 Paused · Connected apps are currently paused by user.",
      };
    }
    return {
      ok: true,
      statusCode: 200,
      latencyMs: 9,
      summary: `200 OK · 9ms · 127.0.0.1:${this.state.doorPort} · Privacy Shield ON`,
    };
  }

  listConnectedApps(): ConnectedAppDto[] {
    return structuredClone(this.apps);
  }

  createConnectedApp(name: string): CreatedAppResponse {
    const trimmed = name.trim();
    if (!trimmed) throw new Error("App name cannot be empty.");
    const oneTimeApiKey = `ck_win_${Math.random().toString(16).slice(2)}${Math.random().toString(16).slice(2)}`;
    const app: ConnectedAppDto = {
      id: `app-${Date.now()}`,
      name: trimmed,
      keyPrefix: `${oneTimeApiKey.slice(0, 11)}…`,
      route: null,
      effectiveRoute: this.state.defaultRoute,
      paused: false,
      spentTodayMicroUsd: 0,
      dailyLimitMicroUsd: this.state.spendPolicy.enabled
        ? this.state.spendPolicy.dailyLimitMicroUsd
        : null,
      createdAt: new Date().toISOString(),
    };
    this.apps.push(app);
    this.recompute();
    return { app: structuredClone(app), oneTimeApiKey };
  }

  removeConnectedApp(appId: string): boolean {
    const before = this.apps.length;
    this.apps = this.apps.filter((a) => a.id !== appId);
    this.recompute();
    return this.apps.length < before;
  }

  listRecentActivity(): ActivityEntryDto[] {
    return structuredClone(this.activity);
  }

  scrubPreview(text: string, maskEntities: boolean): ScrubPreviewResult {
    return browserScrub(text, maskEntities, this.state.privateWords);
  }

  sendChatTurn(request: ChatTurnRequest): ChatTurnResponse {
    const fw = this.state.firewallSnapshot;
    const scrub = browserScrub(request.prompt, fw.maskEntities, this.state.privateWords);
    const id = `turn-${Date.now()}`;
    const timestamp = new Date().toISOString();

    if (
      request.route !== "local" &&
      fw.blockSecrets &&
      scrub.secretCount > 0 &&
      !request.allowScrubAndSend
    ) {
      const reason = `Blocked before leaving this PC: detected ${scrub.secretCount} secret(s) (${scrub.secretKinds.join(", ")}). Scrub secrets or switch to Local AI.`;
      this.activity.unshift({
        id,
        timestamp,
        appName: "Cloak Chat",
        route: request.route,
        model: request.model,
        status: "blocked",
        secretsBlocked: scrub.secretCount,
        entitiesMasked: scrub.entityCount,
        secretKinds: scrub.secretKinds,
        costMicroUsd: 0,
        summary: `Blocked ${scrub.secretCount} secret(s) before cloud send`,
        destinationHost: request.route === "near" ? "cloud-api.near.ai" : "api.venice.ai",
        privacyMode: "Fail-closed Privacy Shield",
        signatureStatus: null,
        redactedWirePreview: `[BLOCKED BEFORE SEND] Detected [${scrub.secretKinds.join(", ")}]; 0 bytes transmitted.`,
      });
      return {
        id,
        route: request.route,
        model: request.model,
        reply: reason,
        blocked: true,
        blockReason: reason,
        secretsDetected: scrub.secretCount,
        secretKinds: scrub.secretKinds,
        entitiesMasked: scrub.entityCount,
        costMicroUsd: 0,
        signatureStatus: null,
        guarantees: ["0 bytes sent to cloud", "Raw secret never logged or persisted"],
        timestamp,
      };
    }

    const isLocal = request.route === "local";
    const cost = isLocal ? 0 : 12_000;
    const guarantees = isLocal
      ? ["100% on-device (0 bytes left this PC)", "llama.cpp b12858 loopback engine", "$0.00 spend"]
      : request.route === "near"
        ? ["NEAR E2EE v3 per-field AEAD", "Model TEE signed (Ed25519)"]
        : [fw.tokenTor ? "Routed over Tor" : "Direct HTTPS zero-retention"];

    if (cost > 0) {
      this.state.spendSnapshot.spentTodayMicroUsd += cost;
      this.state.spendSnapshot.spentThisMonthMicroUsd += cost;
    }

    this.activity.unshift({
      id,
      timestamp,
      appName: "Cloak Chat",
      route: request.route,
      model: request.model,
      status: scrub.secretCount > 0 || scrub.entityCount > 0 ? "scrubbed" : "allowed",
      secretsBlocked: scrub.secretCount,
      entitiesMasked: scrub.entityCount,
      secretKinds: scrub.secretKinds,
      costMicroUsd: cost,
      summary: isLocal
        ? "Answered locally on this PC · $0.00"
        : `Sent via ${request.route.toUpperCase()} · ${scrub.entityCount} detail(s) masked`,
      destinationHost: isLocal ? "127.0.0.1 (Local llama.cpp)" : request.route,
      privacyMode: guarantees.join(" · "),
      signatureStatus: request.route === "near" ? "Model TEE signed (Ed25519)" : null,
      redactedWirePreview: scrub.scrubbed.slice(0, 220),
    });
    this.recompute();

    return {
      id,
      route: request.route,
      model: request.model,
      reply: isLocal
        ? `Local AI (${request.model}) processed your prompt entirely on this PC.\n\nPreview mode reply — connect cloak-door + llama-worker for live CUDA/Vulkan streaming.`
        : `${request.route.toUpperCase()} (${request.model}) processed the scrubbed payload:\n\n"${scrub.scrubbed.slice(0, 160)}"`,
      blocked: false,
      blockReason: null,
      secretsDetected: scrub.secretCount,
      secretKinds: scrub.secretKinds,
      entitiesMasked: scrub.entityCount,
      costMicroUsd: cost,
      signatureStatus: request.route === "near" ? "Model TEE signed (Ed25519)" : null,
      guarantees,
      timestamp,
    };
  }

  emitPreviewTripwire() {
    const prompt: TripwirePromptEvent = {
      id: `tw-${Date.now()}`,
      appName: "Claude Code",
      destination: "Direct Venice",
      secretKinds: ["OpenAI API Key", "Env Secret"],
      canRerouteLocal: true,
      timeoutSeconds: 8,
    };
    this.tripwireListeners.forEach((cb) => cb(prompt));
  }
}

const mock = new BrowserMockBackend();

// ---------------------------------------------------------------------------
// Public Typed IPC API (18 commands from docs/windows-plan.md Section 3 + HUD)
// ---------------------------------------------------------------------------

export const cloakIpc = {
  getAppState: (): Promise<AppStateSnapshot> =>
    isTauriRuntime() ? invoke("get_app_state") : Promise.resolve(mock.getAppState()),

  setSecurityProfile: (profile: SecurityProfile): Promise<AppStateSnapshot> =>
    isTauriRuntime()
      ? invoke("set_security_profile", { profile })
      : Promise.resolve(mock.setSecurityProfile(profile)),

  applyFirewallPreset: (preset: FirewallPreset): Promise<AppStateSnapshot> =>
    isTauriRuntime()
      ? invoke("apply_firewall_preset", { preset })
      : Promise.resolve(mock.applyFirewallPreset(preset)),

  updateFirewallRule: (patch: FirewallRulePatch): Promise<AppStateSnapshot> =>
    isTauriRuntime()
      ? invoke("update_firewall_rule", { patch })
      : Promise.resolve(mock.updateFirewallRule(patch)),

  updateSpendPolicy: (patch: SpendPolicyPatch): Promise<AppStateSnapshot> =>
    isTauriRuntime()
      ? invoke("update_spend_policy", { patch })
      : Promise.resolve(mock.updateSpendPolicy(patch)),

  setDoorPaused: (paused: boolean): Promise<AppStateSnapshot> =>
    isTauriRuntime()
      ? invoke("set_door_paused", { paused })
      : Promise.resolve(mock.setDoorPaused(paused)),

  setDefaultRoute: (
    route: DoorRoute,
    model?: string,
    smartAutoFailover?: boolean
  ): Promise<AppStateSnapshot> =>
    isTauriRuntime()
      ? invoke("set_default_route", { route, model, smartAutoFailover })
      : Promise.resolve(mock.setDefaultRoute(route, model, smartAutoFailover)),

  detectCodingTools: (): Promise<DetectedCodingTool[]> =>
    isTauriRuntime()
      ? invoke("detect_coding_tools")
      : Promise.resolve(mock.detectCodingTools()),

  wireCodingTool: (toolId: string): Promise<WireOutcome> =>
    isTauriRuntime()
      ? invoke("wire_coding_tool", { toolId })
      : Promise.resolve(mock.wireCodingTool(toolId)),

  unwireCodingTool: (toolId: string): Promise<boolean> =>
    isTauriRuntime()
      ? invoke("unwire_coding_tool", { toolId })
      : Promise.resolve(mock.unwireCodingTool(toolId)),

  testDoorConnection: (): Promise<DoorConnectionCheck> =>
    isTauriRuntime()
      ? invoke("test_door_connection")
      : Promise.resolve(mock.testDoorConnection()),

  listConnectedApps: (): Promise<ConnectedAppDto[]> =>
    isTauriRuntime()
      ? invoke("list_connected_apps")
      : Promise.resolve(mock.listConnectedApps()),

  createConnectedApp: (name: string): Promise<CreatedAppResponse> =>
    isTauriRuntime()
      ? invoke("create_connected_app", { name })
      : Promise.resolve(mock.createConnectedApp(name)),

  removeConnectedApp: (appId: string): Promise<boolean> =>
    isTauriRuntime()
      ? invoke("remove_connected_app", { appId })
      : Promise.resolve(mock.removeConnectedApp(appId)),

  listRecentActivity: (): Promise<ActivityEntryDto[]> =>
    isTauriRuntime()
      ? invoke("list_recent_activity")
      : Promise.resolve(mock.listRecentActivity()),

  scrubPreview: (text: string, maskEntities: boolean): Promise<ScrubPreviewResult> =>
    isTauriRuntime()
      ? invoke("scrub_preview", { text, maskEntities })
      : Promise.resolve(mock.scrubPreview(text, maskEntities)),

  sendChatTurn: (request: ChatTurnRequest): Promise<ChatTurnResponse> =>
    isTauriRuntime()
      ? invoke("send_chat_turn", { request })
      : Promise.resolve(mock.sendChatTurn(request)),

  toggleQuickBar: (): Promise<void> =>
    isTauriRuntime() ? invoke("toggle_quick_bar") : Promise.resolve(),

  previewTripwireHud: (): Promise<void> => {
    if (isTauriRuntime()) return invoke("preview_tripwire_hud");
    mock.emitPreviewTripwire();
    return Promise.resolve();
  },

  resolveTripwireDecision: (
    promptId: string,
    decision: TripwireDecision
  ): Promise<void> =>
    isTauriRuntime()
      ? invoke("resolve_tripwire_decision", { promptId, decision })
      : Promise.resolve(),

  onStateChanged: async (
    handler: (snapshot: AppStateSnapshot) => void
  ): Promise<UnlistenFn> => {
    if (isTauriRuntime()) {
      return listen<AppStateSnapshot>(EVENT_STATE_CHANGED, (event) =>
        handler(event.payload)
      );
    }
    return mock.subscribeState(handler);
  },

  onTripwirePrompt: async (
    handler: (prompt: TripwirePromptEvent) => void
  ): Promise<UnlistenFn> => {
    if (isTauriRuntime()) {
      return listen<TripwirePromptEvent>(EVENT_TRIPWIRE_PROMPT, (event) =>
        handler(event.payload)
      );
    }
    return mock.subscribeTripwire(handler);
  },
};
