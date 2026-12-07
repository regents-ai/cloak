import { Channel, invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { open, save } from "@tauri-apps/plugin-dialog";
import type {
  ActivityEntryDto,
  AgentStep,
  AgentTaskEnd,
  AgentTaskRequest,
  AgentTaskUpdate,
  AppRulesDto,
  AppStateSnapshot,
  ArcBridges,
  ArcTransferReceipt,
  BoundlessWithdrawReceipt,
  BridgeExecuteRequestDto,
  BridgeQuoteDto,
  BridgeQuoteRequestDto,
  BridgeTransferRecordDto,
  ChainBalanceSummaryDto,
  ChatAttachment,
  ChatTurnRequest,
  ChatTurnResponse,
  ChatTurnReview,
  CctpBurnCheck,
  CctpMintGasWallet,
  CircleCctpBurnReceipt,
  CircleCctpMintReceipt,
  CircleGatewayDepositReceipt,
  CircleGatewayStatus,
  CircleGatewayTransferReceipt,
  ClipboardScrubResultDto,
  ClipboardSecretAlertDto,
  CloudCostEstimate,
  CoverEntry,
  ConnectedAppDto,
  CrashNoticeDto,
  CreatedAppResponse,
  DetectedCodingTool,
  DiagnosticReportDto,
  DiscoveredLocalServerDto,
  DoorConnectionCheck,
  DoorRoute,
  ExpiryTestAlertResultDto,
  ExportTrustBundleResultDto,
  FirewallLevel,
  FirewallPreset,
  FirewallRulePatch,
  FirewallSettingsSnapshot,
  FreeMemory,
  GatewayBridgeQuote,
  GgufCatalogSnapshotDto,
  GgufModelStatusDto,
  LocalMemorySnapshotDto,
  ManagedLlamaStatusDto,
  MemoryDto,
  MemoryPart,
  ModelDownloadProgressEvent,
  NearAttestationResultDto,
  NearSignature,
  NearTraceFileDto,
  NearTraceTurnInput,
  NearTracesSnapshotDto,
  NeuralPiiStatusSnapshot,
  OfflineDatasetDto,
  OfflineProgressDto,
  OfflineVoiceStatusDto,
  PendingDeviceLinkDto,
  PhoneCompanionStatusDto,
  PhonePairingInviteDto,
  RegentsAccountPollResultDto,
  RegentsAccountStatusDto,
  Phase3RuntimeStatusDto,
  PinnedAppCloud,
  CloudSpendExportResultDto,
  CloudSpendSummaryDto,
  PinnedAppDto,
  ProofFreshness,
  ProjectProfileDto,
  ProjectProfileInputDto,
  ProviderCredentialsStatusDto,
  RagCitationDto,
  RagFolderDto,
  RagHitDto,
  RagIndexSize,
  ResponseEffort,
  RevealedPrivateKeyDto,
  RewordingModelDto,
  RewordOutcomeDto,
  RewordStopReason,
  ScrubPreviewResult,
  SecurityProfile,
  SentRequest,
  SmartPrivatePreset,
  SmartPrivateSuggestionDto,
  SpendPolicyPatch,
  TripwireDecision,
  TripwirePromptEvent,
  UnfilteredAdapterDto,
  TrustProofsSnapshotDto,
  VaultExportResultDto,
  VaultImportResultDto,
  VaultInspectResultDto,
  VaultWalletDto,
  VaultWalletKind,
  VerifyReceiptBundleResultDto,
  VeniceConnectionCheckDto,
  VeniceCreditBalanceDto,
  VeniceOnChainHoldingsDto,
  VenicePays,
  VeniceTopUpOutcome,
  VoiceNoteDto,
  VoiceNoteInputDto,
  WireOutcome,
  ZkApiApproveOutcome,
  ZkApiQuote,
  ZkApiRoute,
  ZkApiWallet,
  ZkApiWalletStatusDto,
  ZkApiWithdrawalFee,
} from "../types/cloak";
import {
  BRIDGE_ASSET_META,
  DOOR_ROUTE_META,
  SECURITY_PROFILE_META,
  enforcesPromptRewriting,
  routeAllowedInProfile,
  routeRewords,
} from "../types/cloak";
import type { ChatLink, ChatMessage, SavedChat, SavedChats } from "./chatHistory";
import { NEAR_DEFAULT_MODEL, SURPLUS_CATALOG, type CloudRoute } from "./models";

export const EVENT_STATE_CHANGED = "cloak://state-changed";
export const EVENT_TRIPWIRE_PROMPT = "cloak://tripwire-prompt";
export const EVENT_MODEL_DOWNLOAD_PROGRESS = "cloak://model-download-progress";
export const EVENT_CHAT_OUTGOING = "cloak://chat-outgoing";
export const EVENT_CHAT_COMPOSE = "cloak://chat-compose";
export const EVENT_CHAT_NEW = "cloak://chat-new";
export const EVENT_OPEN_SCREEN = "cloak://open-screen";
export const EVENT_TOR_CHANGED = "cloak://tor-changed";
export const EVENT_QUICKBAR_HIDDEN = "cloak://quickbar-hidden";
export const EVENT_COVER_LOG_CHANGED = "cloak://cover-log-changed";
export const EVENT_CLIPBOARD_SECRET = "cloak://clipboard-secret-detected";
export const EVENT_OFFLINE_DATA_CHANGED = "cloak://offline-data-changed";
export const EVENT_VOICE_DOWNLOAD_PROGRESS = "cloak://voice-download-progress";
export const EVENT_COMMAND_WHEEL_OPENED = "cloak://commandwheel-opened";
export const EVENT_COMMAND_WHEEL_RELEASED = "cloak://commandwheel-released";
export const EVENT_COMMAND_WHEEL_HIDDEN = "cloak://commandwheel-hidden";

/** Where a tray item or Command Wheel action takes the main window. */
export type TrayScreen =
  | "chat"
  | "apps"
  | "activity"
  | "library"
  | "voice"
  | "cloud"
  | "general"
  | "trust-proofs"
  | "tour"
  | "updates";

declare global {
  interface Window {
    __TAURI_INTERNALS__?: unknown;
  }
}

export function isTauriRuntime(): boolean {
  return typeof window !== "undefined" && typeof window.__TAURI_INTERNALS__ !== "undefined";
}

/** A count with its word: `plural(1, "wallet", "wallets")` is "1 wallet", and 3 is "3 wallets". */
export function plural(count: number, one: string, many: string): string {
  return `${count} ${count === 1 ? one : many}`;
}

/**
 * Opens a native OS folder picker dialog when inside Tauri.
 * Returns `null` in browser preview so callers fall back to manual path input cleanly.
 */
export async function pickFolderDialog(): Promise<string | null> {
  if (!isTauriRuntime()) return null;
  const selected = await open({
    directory: true,
    multiple: false,
    title: "Select local folder or Obsidian vault",
  });
  if (typeof selected === "string") return selected;
  if (Array.isArray(selected)) return selected[0] ?? null;
  return null;
}

/**
 * Opens a native OS Save dialog for exporting a portable `.cloakvault` backup.
 */
export async function saveVaultDialog(): Promise<string | null> {
  if (!isTauriRuntime()) return null;
  const selected = await save({
    title: "Export Backup",
    defaultPath: "regents-cloak-backup.cloakvault",
    filters: [{ name: "Cloak Backup", extensions: ["cloakvault"] }],
  });
  return typeof selected === "string" && selected.length > 0 ? selected : null;
}

/**
 * Opens a native OS file picker dialog for importing an encrypted `.cloakvault` backup.
 */
export async function openVaultDialog(): Promise<string | null> {
  if (!isTauriRuntime()) return null;
  const selected = await open({
    directory: false,
    multiple: false,
    title: "Import Backup",
    filters: [{ name: "Cloak Backup", extensions: ["cloakvault"] }],
  });
  if (typeof selected === "string") return selected;
  if (Array.isArray(selected)) return selected[0] ?? null;
  return null;
}

/** The notes, photo and recording the browser preview attaches. */
const PREVIEW_ATTACHMENT_PATHS = [
  "C:\\Users\\Preview\\Documents\\meeting-notes.md",
  "C:\\Users\\Preview\\Pictures\\whiteboard.png",
  "C:\\Users\\Preview\\Music\\standup.m4a",
];

/** Recordings Chat transcribes on this PC, a video's from its sound track (`attachments.rs`). */
export const RECORDING_EXTENSIONS = ["m4a", "mp3", "wav", "flac", "aac", "ogg", "opus", "mp4", "mov", "m4v"];

/** Whether the file at `path` is a recording Chat transcribes. */
export function isRecording(path: string): boolean {
  return RECORDING_EXTENSIONS.includes(path.split(".").pop()?.toLowerCase() ?? "");
}

/** Files picked to attach to a Chat message; none when the picker is cancelled. */
export async function pickAttachmentFiles(): Promise<string[]> {
  if (!isTauriRuntime()) return PREVIEW_ATTACHMENT_PATHS;
  const selected = await open({
    directory: false,
    multiple: true,
    title: "Attach files or photos",
    filters: [
      {
        name: "Supported files & photos",
        extensions: [
          "txt", "md", "markdown", "json", "yaml", "yml", "toml", "csv", "log", "xml",
          "rs", "ts", "tsx", "js", "jsx", "py", "swift", "go", "java", "c", "cpp", "h",
          "pdf", "docx", "odt", "rtf",
          "png", "jpg", "jpeg", "webp", "gif", "bmp",
          ...RECORDING_EXTENSIONS,
        ],
      },
      { name: "All files", extensions: ["*"] },
    ],
  });
  if (typeof selected === "string") return [selected];
  return selected ?? [];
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
  if (!s.neuralPiiFailurePolicyIsBlock) notes.push("Personal detail check relaxed");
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

/** The stand-in's scan, with each placeholder it made and the text it stands for, in the order they were made. */
interface BrowserScrub extends ScrubPreviewResult {
  masked: Array<[placeholder: string, original: string]>;
}

function browserScrub(
  text: string,
  maskEntities: boolean,
  privateWords: string
): BrowserScrub {
  let scrubbed = text;
  let secretCount = 0;
  const secretKinds: string[] = [];
  let entityCount = 0;
  const masked: BrowserScrub["masked"] = [];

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
      scrubbed = scrubbed.replace(re, (original) => {
        entityCount += 1;
        masked.push([`[PRIVATE_${i + 1}]`, original]);
        return `[PRIVATE_${i + 1}]`;
      });
    });

    let emailN = 0;
    scrubbed = scrubbed.replace(/\b[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}\b/g, (original) => {
      emailN += 1;
      entityCount += 1;
      masked.push([`[EMAIL_${emailN}]`, original]);
      return `[EMAIL_${emailN}]`;
    });

    let walletN = 0;
    scrubbed = scrubbed.replace(/\b0x[a-fA-F0-9]{40}\b/g, (original) => {
      walletN += 1;
      entityCount += 1;
      masked.push([`[WALLET_${walletN}]`, original]);
      return `[WALLET_${walletN}]`;
    });

    let ensN = 0;
    scrubbed = scrubbed.replace(/\b[a-z0-9-]{3,}\.eth\b/gi, (original) => {
      ensN += 1;
      entityCount += 1;
      masked.push([`[ENS_${ensN}]`, original]);
      return `[ENS_${ensN}]`;
    });

    let pathN = 0;
    scrubbed = scrubbed.replace(/(?:C:\\Users\\[^\s,;]+|\/Users\/[^\s,;]+|\\\\wsl\$\\[^\s,;]+)/gi, (original) => {
      pathN += 1;
      entityCount += 1;
      masked.push([`[PATH_${pathN}]`, original]);
      return `[PATH_${pathN}]`;
    });
  }

  return { scrubbed, secretCount, secretKinds, entityCount, masked };
}

/**
 * Puts the masked text back into a reply, as Cloak does on this PC; secrets stay
 * redacted. The last placeholder made goes back first, so one made inside a later
 * one's text (an email inside a path) comes back too.
 */
function browserRestore(reply: string, masked: BrowserScrub["masked"]): { text: string; restored: number } {
  let restored = 0;
  const text = masked.reduceRight((out, [placeholder, original]) => {
    const parts = out.split(placeholder);
    restored += parts.length - 1;
    return parts.join(original);
  }, reply);
  return { text, restored };
}

/** Why the secret scan stopped a cloud turn, as the back end words it. */
function secretBlockReason(scrub: ScrubPreviewResult): string {
  const secrets = scrub.secretCount === 1 ? "1 secret" : `${scrub.secretCount} secrets`;
  return `Blocked before leaving this PC: detected ${secrets} (${scrub.secretKinds.join(", ")}). Scrub secrets or switch to Local AI.`;
}

/** Said when a reviewed request changed before it was sent, as the back end words it. */
const REVIEW_CHANGED =
  "The text, route, or context changed after preview. Review the updated request before sending.";

/** `text` tidied, as a stand-in for the rewording model: no "Could you" or "please", spaces evened, the first letter capital. */
function standInRewrite(text: string): string {
  const asked = /^\s*(can|could|would) you\s+/i;
  let tidy = text
    .replace(asked, "")
    .replace(/\b(please|kindly)\b,?\s*/gi, "")
    .replace(/[ \t]+/g, " ")
    .trim();
  if (asked.test(text)) tidy = tidy.replace(/\?$/, ".");
  return tidy.charAt(0).toUpperCase() + tidy.slice(1);
}

/** Waits `ms`, ending early when `stop` fires: true if the wait ran its course. */
function waitUnlessStopped(ms: number, stop: AbortSignal): Promise<boolean> {
  return new Promise((resolve) => {
    if (stop.aborted) return resolve(false);
    const stopped = () => {
      clearTimeout(timer);
      resolve(false);
    };
    const timer = setTimeout(() => {
      stop.removeEventListener("abort", stopped);
      resolve(true);
    }, ms);
    stop.addEventListener("abort", stopped, { once: true });
  });
}

/** Where each route sends a turn, as the back end names it. */
const PREVIEW_DESTINATIONS: Record<DoorRoute, string> = {
  local: "This PC",
  near: "cloud-api.near.ai",
  venice: "api.venice.ai",
  surplus: "api.surplus.computer",
  tempo: "api.boundless.computer",
  zkapi: "zkapi.regents.sh",
};

/** How each route pays for a turn, as the back end words it. */
const PREVIEW_SPENDING: Record<Exclude<DoorRoute, "venice">, [string, string]> = {
  local: ["None", "Answered on this PC."],
  near: ["NEAR key", "Billed to your NEAR AI account."],
  surplus: ["Surplus Base USDC / key", "Discounted zero-retention inference billed via isolated Base wallet or Surplus API key."],
  tempo: ["Tempo wallet", "Paid per message in USDC.e from your Tempo wallet."],
  zkapi: ["zkAPI deposit", "Each message uses a fresh one-time key from your zkAPI deposit."],
};

/** How a Venice turn pays, by the chat's choice, as the back end words it. */
const PREVIEW_VENICE_SPENDING: Record<VenicePays, [string, string]> = {
  key: ["Venice key", "Billed to your Venice key."],
  wallet: ["Venice wallet", "Paid per message in USDC from your Venice wallet on Base."],
};

/** Each provider's model list as the provider answers it, with entries Chat leaves out. */
const PREVIEW_PROVIDER_MODELS: Record<CloudRoute, unknown> = {
  near: {
    object: "list",
    data: [
      { id: "Qwen/Qwen3.8-27B", owned_by: "nearai", is_ready: true, name: "Qwen3.8 27B", context_length: 262_144, pricing: { input: 0.04, output: 1.35 }, input_modalities: ["text", "image"], output_modalities: ["text"], supported_features: ["tools", "reasoning"] },
      { id: "z-ai/glm-5.3-flash", owned_by: "nearai", is_ready: true, name: "GLM 5.3 Flash", context_length: 1_048_576, pricing: { input: 0.08, output: 0.5 }, input_modalities: ["text", "image"], output_modalities: ["text"], supported_features: ["tools", "reasoning"] },
      { id: "deepseek-ai/DeepSeek-V4.1-Flash-1017", owned_by: "nearai", is_ready: true, name: "DeepSeek V4.1 Flash", context_length: 1_048_576, pricing: { input: 0.3, output: 1.2 }, input_modalities: ["text", "image"], output_modalities: ["text"], supported_features: ["tools", "reasoning"] },
      { id: "openai/gpt-oss-180b", owned_by: "nearai", is_ready: true, name: "GPT OSS 180B", context_length: 131_072, pricing: { input: 0.1, output: 0.45 }, input_modalities: ["text"], output_modalities: ["text"], supported_features: ["tools"] },
      { id: "Qwen/Qwen3.6-35B-A3B-FP8", owned_by: "nearai", is_ready: false, name: "Qwen3.6 35B A3B", context_length: 262_144, input_modalities: ["text"], output_modalities: ["text"] },
      { id: "Qwen/Qwen3.8-27B-abliterated", owned_by: "nearai", is_ready: true, name: "Qwen3.8 27B Abliterated", context_length: 262_144, pricing: { input: 0.04, output: 1.35 }, input_modalities: ["text", "image"], output_modalities: ["text"], supported_features: ["tools"] },
      { id: "openai/whisper-large-v4", owned_by: "nearai", is_ready: true, name: "Whisper Large v4", input_modalities: ["audio"], output_modalities: ["text"] },
      { id: "anthropic/claude-sonnet-5.5", owned_by: "anthropic", is_ready: true, name: "Claude Sonnet 5.5", input_modalities: ["text"], output_modalities: ["text"] },
    ],
  },
  venice: {
    object: "list",
    type: "text",
    data: [
      { id: "venice-uncensored", type: "text", model_spec: { name: "Venice Uncensored 1.2", privacy: "private", offline: false, availableContextTokens: 32_768, capabilities: { supportsTeeAttestation: false }, pricing: { input: { usd: 0.2 }, output: { usd: 0.9 } } } },
      { id: "qwen3-5-235b-tee", type: "text", model_spec: { name: "Qwen 3.5 235B", privacy: "private", offline: false, availableContextTokens: 131_072, capabilities: { supportsTeeAttestation: true }, pricing: { input: { usd: 0.45 }, output: { usd: 3.6 } } } },
      { id: "zai-org-glm-5", type: "text", model_spec: { name: "GLM 5", privacy: "private", offline: false, availableContextTokens: 202_752, capabilities: { supportsTeeAttestation: false }, pricing: { input: { usd: 0.55 }, output: { usd: 2.65 } } } },
      { id: "deepseek-v4", type: "text", model_spec: { name: "DeepSeek V4", privacy: "private", offline: true, availableContextTokens: 163_840, capabilities: { supportsTeeAttestation: false }, pricing: { input: { usd: 0.4 }, output: { usd: 1.6 } } } },
      { id: "llama-3.3-70b", type: "text", model_spec: { name: "Llama 3.3 70B", privacy: "private", offline: false, availableContextTokens: 131_072, capabilities: { supportsTeeAttestation: false }, pricing: { input: { usd: 0.7 }, output: { usd: 2.8 } }, deprecation: { autoRemap: true } } },
      { id: "claude-sonnet-5-5", type: "text", model_spec: { name: "Claude Sonnet 5.5", privacy: "anonymized", offline: false, availableContextTokens: 200_000, capabilities: { supportsTeeAttestation: false }, pricing: { input: { usd: 3.6 }, output: { usd: 18 } } } },
    ],
  },
  surplus: {
    object: "list",
    data: SURPLUS_CATALOG.map((m) => ({
      id: m.id,
      displayName: m.name,
      surplusInputUsdPerMtok: m.input,
      surplusOutputUsdPerMtok: m.output,
      discountPct: m.discountPct,
      zdrSupported: m.zdr,
      contextLength: m.contextLength,
    })),
  },
  tempo: {
    object: "list",
    data: [
      { id: "qwen/qwen3.8-max", pricing: { input: 1.2, output: 6 } },
      { id: "deepseek/deepseek-v4-flash-0731", pricing: { input: 0.1, output: 0.4 } },
      { id: "z-ai/glm-5.3", pricing: { input: 0.45, output: 1.9 } },
      { id: "moonshotai/kimi-k3" },
    ],
  },
  zkapi: {
    object: "list",
    data: [
      { id: "meta-llama/llama-4.2-maverick", oaRequestLimitMicroUsd: 250_000 },
      { id: "anthropic/claude-sonnet-5.5", oaRequestLimitMicroUsd: 2_000_000 },
      { id: "openai/gpt-5.6-luna", oaRequestLimitMicroUsd: 400_000 },
      { id: "anthropic/claude-opus-5.5", oaRequestLimitMicroUsd: 6_000_000 },
    ],
  },
};

/** A verified NEAR model signature, shaped like a real one. */
const PREVIEW_NEAR_SIGNED = {
  completion: "chatcmpl-7f3a9c2e41b84d0a",
  algorithm: "ed25519",
  signerKey: "4c1f9e2ab37d58c06e94b1a2f7d3c85e09b6a4d2e1f8c7b3a5d9e0f2c4b6a8d1",
  requestHash: "9b2e4f61c0a8d3e7b5f1a9c2d4e6f8a0b3c5d7e9f1a2b4c6d8e0f3a5b7c9d1e2",
  responseHash: "e3d1c9b7a5f3e1d9c7b5a3f1e9d7c5b3a1f9e7d5c3b1a9f7e5d3c1b9a7f5e3d2",
};

/** Every kind of formatting a reply can carry, shown in the preview's Local AI answer. */
const PREVIEW_FORMATTING = [
  "## Formatting",
  "",
  "- Runs on this PC",
  "  - Weights stay in the local model folder",
  "  - Nothing is sent to the cloud",
  "- Costs **$0.00**, with *no* account and ~~no tracking~~",
  "",
  "| Route | Leaves this PC | Cost |",
  "| --- | --- | ---: |",
  "| Local AI | No | $0.00 |",
  "| NEAR TEE | Encrypted | Per prompt |",
  "",
  "```ts",
  'const reply = await cloak.ask("Summarize my notes");',
  "```",
  "",
  "> Links and images show as text: [Setup guide](https://example.com/guide) and ![Network diagram](https://example.com/diagram.png).",
  "",
  "Inline math \\(E = mc^2\\) and a block:",
  "",
  "$$",
  "\\int_0^1 x^2 \\, dx = \\frac{1}{3}",
  "$$",
].join("\n");

/** The stand-in's copy of the offline datasets (`offline_data.rs`): each file as name, bytes and scale. */
const OFFLINE_STAND_IN: Array<{
  id: string;
  name: string;
  subtitle: string;
  websiteUrl: string;
  sourceLabel: string;
  searchable: boolean;
  tiers: Array<[label: string, summary: string]>;
  files: Array<[name: string, bytes: number, level: number]>;
}> = [
  {
    id: "tinfoilkit",
    name: "Tinfoil Kit",
    subtitle:
      "Open-source offline library with Wikipedia, medical and repair guides, offline maps, and local AI in one portable folder (v1.0.0 launcher & setup kit).",
    websiteUrl: "https://github.com/tudor-city-ventures/tinfoil-kit",
    sourceLabel: "GitHub",
    searchable: false,
    tiers: [["Kit v1.0.0", "TinfoilKit.tar.gz unpacked with SETUP & Open launchers"]],
    files: [["TinfoilKit.tar.gz", 12_213_157, 1]],
  },
  {
    id: "kiwix",
    name: "Kiwix Library",
    subtitle:
      "Modular offline ZIM archives (WikiMed, Stack Exchange, iFixit, Wikipedia) readable with the open-source Kiwix app.",
    websiteUrl: "https://library.kiwix.org",
    sourceLabel: "Kiwix",
    searchable: false,
    tiers: [
      ["Minimal", "WikiMed medical reference"],
      ["Compact", "+ InfoSec Stack Exchange"],
      ["Standard", "+ Top English Wikipedia & iFixit repair guides"],
      ["Maximum", "+ Unix/Linux Stack Exchange & Full English Wikipedia"],
    ],
    files: [
      ["wikipedia_en_medicine_mini_2026-10.zim", 174_400_000, 1],
      ["security.stackexchange.com_en_all_2026-10.zim", 439_800_000, 2],
      ["wikipedia_en_top_nopic_2026-09.zim", 2_745_900_000, 3],
      ["ifixit_en_all_2025-12.zim", 3_570_700_000, 3],
      ["unix.stackexchange.com_en_all_2026-10.zim", 1_316_300_000, 4],
      ["wikipedia_en_all_nopic_2026-06.zim", 52_690_700_000, 4],
    ],
  },
  {
    id: "devdocs",
    name: "DevDocs",
    subtitle:
      "Offline developer & API documentation JSON bundles (CLI, Web, Python, SQL, Systems). Searchable on this PC in Library.",
    websiteUrl: "https://devdocs.io",
    sourceLabel: "GitHub",
    searchable: true,
    tiers: [
      ["Minimal", "Git, Bash, HTTP, Markdown, jq"],
      ["Compact", "+ JavaScript, TypeScript, HTML, CSS, Python 3.13, Node, React"],
      ["Standard", "+ Go, C, PostgreSQL 17, SQLite, Docker, Kubernetes"],
      ["Maximum", "+ Rust & C++ full reference"],
    ],
    files: [
      ["git.json", 6_334_850, 1],
      ["bash.json", 958_336, 1],
      ["http.json", 7_047_986, 1],
      ["markdown.json", 33_555, 1],
      ["jq.json", 311_991, 1],
      ["javascript.json", 12_370_828, 2],
      ["typescript.json", 1_947_534, 2],
      ["html.json", 5_529_381, 2],
      ["css.json", 15_878_611, 2],
      ["python-3.13.json", 19_127_630, 2],
      ["node.json", 6_856_259, 2],
      ["react.json", 8_981_282, 2],
      ["go.json", 4_973_652, 3],
      ["c.json", 5_128_537, 3],
      ["postgresql-17.json", 8_336_477, 3],
      ["sqlite.json", 16_104_928, 3],
      ["docker.json", 4_328_150, 3],
      ["kubernetes.json", 1_302_728, 3],
      ["rust.json", 70_119_547, 4],
      ["cpp.json", 44_891_108, 4],
    ],
  },
  {
    id: "courtlistener",
    name: "CourtListener Bulk Data",
    subtitle:
      "Free Law Project public-domain U.S. courts, judges, citation graphs, and case law opinions (compressed CSV).",
    websiteUrl: "https://www.courtlistener.com/help/api/bulk/",
    sourceLabel: "Docs",
    searchable: false,
    tiers: [
      ["Minimal", "U.S. Courts & Judges directory"],
      ["Compact", "+ Full Case Citation Graph"],
      ["Standard", "+ Opinion Clusters & Case Metadata"],
      ["Maximum", "+ Full U.S. Court Opinions text archive"],
    ],
    files: [
      ["courts-2026-09-30.csv.bz2", 80_000, 1],
      ["people-db-people-2026-09-30.csv.bz2", 460_000, 1],
      ["citation-map-2026-09-30.csv.bz2", 533_110_000, 2],
      ["opinion-clusters-2026-09-30.csv.bz2", 2_467_610_000, 3],
      ["opinions-2026-09-30.csv.bz2", 55_252_640_000, 4],
    ],
  },
];

/** What the stand-in holds of one offline dataset. */
interface StandInOfflineState {
  installed: Set<string>;
  level?: number;
  progress: OfflineProgressDto | null;
  timer?: number;
}

class BrowserMockBackend {
  private state: AppStateSnapshot;
  private tools: DetectedCodingTool[];
  private apps: ConnectedAppDto[];
  private activity: ActivityEntryDto[];
  private localServers: DiscoveredLocalServerDto[];
  private ragFolders: RagFolderDto[];
  private credentialsStatus: ProviderCredentialsStatusDto;
  private vaultWallets: VaultWalletDto[];
  private exportedVaults = new Map<
    string,
    { passphrase: string; version: number; exportedAt: string; entries: VaultWalletDto[] }
  >();
  private bridgeTransfers: BridgeTransferRecordDto[];
  private ggufCatalog: GgufCatalogSnapshotDto;
  private managedLlama: ManagedLlamaStatusDto;
  private phase3Status: Phase3RuntimeStatusDto;
  /** The program and arguments of the stand-in's last Tor and model server starts. */
  private torCommand: string[] | null = null;
  private coverLog: CoverEntry[] = [];
  private offline = new Map<string, StandInOfflineState>(
    OFFLINE_STAND_IN.map((d) => [d.id, { installed: new Set<string>(), progress: null }])
  );
  private offlineListeners = new Set<(datasets: OfflineDatasetDto[]) => void>();
  private sessionLog: string[] = [];
  private llamaCommand: string[] | null = null;
  private stateListeners = new Set<(snap: AppStateSnapshot) => void>();
  private tripwireListeners = new Set<(prompt: TripwirePromptEvent) => void>();
  private downloadListeners = new Set<(ev: ModelDownloadProgressEvent) => void>();
  /** Model downloads under way, by model id, with how Pause or Cancel ends each. */
  private downloadStops = new Map<string, "pause" | "cancel" | null>();
  private outgoingListeners = new Set<(sent: SentRequest) => void>();
  private composeListeners = new Set<(text: string) => void>();
  private clipboardListeners = new Set<(alert: ClipboardSecretAlertDto) => void>();
  private exportedTraces = new Map<string, NearTraceFileDto>();
  private localUserMd = "";
  private localMemoryMd = "";
  private neuralPiiInstalled = false;
  private offlineVoiceInstalled = false;
  private veniceCreditUsd = 4.85;
  /** The Arc bridges the stand-in keeps, newest first, ten of each at most. */
  private arcBridges: ArcBridges = { cctpBurns: [], gatewayTransfers: [] };
  /** Chat turns being answered, by turn id. */
  private chatStops = new Map<string, AbortController>();
  /** The rewording model on the stand-in's PC, as the app pins it. */
  private rewording = { downloadedBytes: 0, totalBytes: 5_693_338_202, installed: false };
  /** Rewrites under way, by id. */
  private rewordStops = new Map<string, AbortController>();
  /** Agent tasks under way, by chat, with why one was ended. */
  private agentStops = new Map<string, { stop: AbortController; why: "owner" | "cloak" | null }>();
  /** The chats that ran a task since the Sealed VM last started. */
  private agentRan = new Set<string>();
  // Saved chats live in this page's memory only.
  private chatSaving = false;
  private savedChats = new Map<string, SavedChat>();
  private regentsConnected: RegentsAccountStatusDto["account"] = null;
  private regentsDeviceId: string | null = null;
  private regentsSessionExpiresAt: number | null = null;
  private regentsPending: PendingDeviceLinkDto | null = null;
  private regentsPollCount = 0;
  private phoneCompanion: PhoneCompanionStatusDto = {
    available: true,
    deviceName: "Workstation-Win11",
    detectedLanOrigin: "http://192.168.1.42:17654",
    savedTailscaleOrigin: null,
    fingerprint: "a1b2c3d4e5f60718",
    pairedDeviceName: null,
    pendingDeviceName: null,
    requestId: null,
    inviting: false,
    hasGuardianBundle: false,
    outboxCount: 0,
    inbox: [],
    approvals: [],
    problem: null,
  };
  private voiceNotes: VoiceNoteDto[] = [
    {
      id: "5b0f3c1e-6a3d-4c52-9a51-1f7d0c2e8a41",
      title: "Voice Note · Dec 4, 09:30",
      created: new Date(2026, 11, 4, 9, 30).toISOString(),
      durationSeconds: 94,
      source: "liveMic",
      transcript:
        "Notes for launch week. We agreed to put the pricing page live on Tuesday. Send the press list to Dana by Friday. Book the room for the retro.",
      localSummary: null,
      actionItems: [],
      modelUsed: null,
    },
    {
      id: "c2a7e9d4-1b8f-4e0a-8d33-6f5b2a9c7e10",
      title: "Northwind call",
      created: new Date(2026, 11, 3, 16, 5).toISOString(),
      durationSeconds: 1846,
      source: "importedAudio",
      transcript:
        "Northwind wants to start with two offices in January. They asked for a revised quote with the yearly discount. We will follow up next Thursday.",
      localSummary:
        "Northwind plans to start with two offices in January and asked for a revised quote that includes the yearly discount.",
      actionItems: ["Send the revised quote", "Follow up next Thursday"],
      modelUsed: "Inkling 2 Mini (2.6 bpw GGUF)",
    },
  ];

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
      door: { state: "open", port: 8742 },
      doorPaused: false,
      defaultRoute: "local",
      defaultModel: "Inkling 2 Mini (2.6 bpw GGUF)",
      localServerUrl: "http://127.0.0.1:11434",
      doorModel: "",
      smartAutoFailover: false,
      chatModels: {},
      privateWords: "",
      localVoiceAutoSpeak: false,
      localUseDownloadedVoice: false,
      neuralPii: false,
      responseEffort: "medium",
      welcomed: false,
      completedCodingAgentQuickstart: false,
      veniceAllTiers: false,
      venicePays: "wallet",
      proofFreshness: "tenMinutes",
      freeMemory: "fifteenMinutes",
      quickBarShortcut: "Alt+Space",
      quickBarRefusal: null,
      checkUpdatesAutomatically: false,
      updateAvailable: null,
      unfilteredLocal: false,
      projectProfiles: [],
      activeProjectId: null,
      nearShareTraces: false,
      localUseMemory: false,
      localUseAiProfile: true,
      localSyncHermesMemory: false,
      localShareMachineInfo: false,
      surplusRequireZdr: true,
      surplusPrivacyLevel: "zero_retention",
      surplusTrustedOnly: true,
      surplusRouteObjective: "price",
      surplusMinDiscountPct: null,
      surplusProviderPin: null,
      surplusMaxTurnMicroUSD: 250_000,
      surplusPreferPermit2Upto: false,
      surplusUncertainPayment: null,
      veniceUncertainTopUp: null,
      trayCreditGlance: {
        kind: "veniceDiem",
        tone: "green",
        headline: "Venice DIEM: 2.75 DIEM (~$2.75) · Surplus ready",
        detail: "Today: $0.42 spent across Venice DIEM & Base USDC.",
        actionLabel: "Open Funds",
      },
      walletTermsAccepted: false,
      walletTermsAcceptedAt: null,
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
            provider: "venice",
            network: "account",
            asset: "Venice credits",
            fundingKind: "accountCredit",
            costSource: "reported",
            leavesThisPc: "Rewritten & alias-shielded prompt",
            authorizedMaxMicroUsd: 250_000,
            actualChargeMicroUsd: 240_000,
            diemCreditsMicroUsd: 240_000,
            usdCreditsMicroUsd: null,
            railLabel: "Venice Account · DIEM / USD credits",
            usageDetailSummary: "0.2400 DIEM (~$0.24)",
            status: "settled",
          },
          {
            id: "rcpt-2",
            timestamp: new Date(now - 46 * 60_000).toISOString(),
            service: "Claude Code · Venice x402",
            provider: "venice",
            network: "base",
            asset: "USDC",
            fundingKind: "walletPayment",
            costSource: "reported",
            leavesThisPc: "Rewritten prompt only",
            authorizedMaxMicroUsd: 200_000,
            actualChargeMicroUsd: 180_000,
            diemCreditsMicroUsd: null,
            usdCreditsMicroUsd: 180_000,
            railLabel: "Base · USDC",
            usageDetailSummary: "$0.18",
            status: "settled",
          },
        ],
      },
      platform: "windows",
      autoWithdrawBeforeExpiry: false,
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
        ...this.newApp("app-claude", "Claude Code", "ck_win_7f2a…"),
        spentTodayMicroUsd: 180_000,
        spentThisMonthMicroUsd: 2_160_000,
        createdAt: new Date(now - 3 * 3600_000).toISOString(),
      },
      {
        ...this.newApp("app-codex", "Codex (WSL2)", "ck_win_4b9e…"),
        route: "near",
        effectiveRoute: "near",
        pinned: true,
        spentTodayMicroUsd: 240_000,
        spentThisMonthMicroUsd: 4_680_000,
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
        summary: "Blocked 1 secret before Direct Venice",
        destinationHost: "api.venice.ai",
        privacyMode: "Blocked before sending",
        signatureStatus: null,
        redactedWirePreview: "Found AWS Access Key. Nothing was sent.",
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
        summary: "Answered by NEAR TEE (Qwen/Qwen3.8-27B)",
        destinationHost: "cloud-api.near.ai",
        privacyMode: "Encrypted end to end · Direct connection · 3 personal details replaced",
        signatureStatus: "Model signature verified",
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
        summary: "Answered locally on this PC · $0.00",
        destinationHost: "This PC",
        privacyMode: "Stayed on this PC · Built-in model (CUDA) · $0.00",
        signatureStatus: null,
        redactedWirePreview: "Answered on this PC. Nothing left this PC.",
      },
    ];

    this.localServers = [
      {
        kind: "Ollama",
        baseUrl: "http://127.0.0.1:11434",
        models: ["qwen3:8b", "inkling2-mini:2.6bpw", "llama3.3:70b-q4"],
        effortModels: ["qwen3:8b", "inkling2-mini:2.6bpw"],
        active: true,
      },
      {
        kind: "LM Studio",
        baseUrl: "http://127.0.0.1:1234",
        models: ["qwen3.5-4b-instruct", "deepseek-r1-distill-qwen-14b"],
        effortModels: ["qwen3.5-4b-instruct", "deepseek-r1-distill-qwen-14b"],
        active: false,
      },
    ];

    this.ragFolders = [
      {
        id: "rag-obsidian-1",
        path: "C:\\Users\\dev\\Documents\\ObsidianVault",
        name: "ObsidianVault",
        fileCount: 48,
        chunkCount: 312,
        tagCount: 19,
        wikilinkCount: 64,
        lastIndexedAt: new Date(now - 9 * 60_000).toISOString(),
        watching: true,
      },
    ];

    this.credentialsStatus = {
      hasNearKey: false,
      hasVeniceKey: false,
      nearSidecarAvailable: true,
      nearSidecarPath: "C:\\Program Files\\Regents Cloak\\binaries\\cloak-near.exe",
      senderSidecarAvailable: true,
      torSocksAvailable: false,
      torSocksAddr: null,
      activeLocalServerUrl: "http://127.0.0.1:11434",
    };

    this.vaultWallets = [
      {
        id: "wal-venice-1",
        kind: "venice",
        address: "0x71C7656EC7ab88b098defB751B7401B5f6d8976F",
        label: "Primary Venice Base",
        createdAt: new Date(now - 72 * 3600_000).toISOString(),
      },
      {
        id: "wal-tempo-1",
        kind: "tempo",
        address: "0x2B5AD5c4795c026514f8317c7a215E218DcCD6cF",
        label: "Boundless Tempo",
        createdAt: new Date(now - 48 * 3600_000).toISOString(),
      },
    ];

    this.bridgeTransfers = [
      {
        requestId: "rel_0x9a4f8b21",
        origin: "arcUSDC",
        destination: "baseUSDC",
        amountInFormatted: "10.00",
        amountInSymbol: "USDC",
        amountOutFormatted: "9.94",
        amountOutSymbol: "USDC",
        feeUsd: "$0.06",
        status: "completed",
        txHash: "0x4f91e7b8c2a1d0f9446e0b3a81e2c52f",
        summary: "Bridged $10.00 Arc USDC → $9.94 Base USDC in 3s via Relay.link",
        createdAt: new Date(now - 95 * 60_000).toISOString(),
        updatedAt: new Date(now - 94 * 60_000).toISOString(),
      },
    ];

    const gib = (gb: number) => Math.round(gb * 1024 ** 3);
    // One adapter object, so both Inkling models show the same download.
    const unfiltered: UnfilteredAdapterDto = {
      id: "inkling-mini-uncensored-lora",
      repo: "AtomicChat/Inkling-2-Mini-Uncensored-GGUF",
      totalBytes: 43_805_184,
      downloadedBytes: 0,
      installed: false,
    };
    this.ggufCatalog = {
      gpuBackend: "CUDA (NVIDIA RTX)",
      modelsDir: "C:\\Users\\dev\\AppData\\Local\\RegentsCloak\\models",
      llamaServerAvailable: true,
      llamaServerPath: "C:\\Program Files\\Regents Cloak\\binaries\\llama-server.exe",
      memoryGb: 24,
      models: [
        {
          id: "inkling-2-mini-2.6bpw",
          name: "Inkling 2 Mini (2.6 bpw GGUF)",
          role: "everyday",
          quant: "Ora 2.6 bpw · 26B MoE · 97.9% retention",
          repo: "oracomputing/Inkling-2-Mini-GGUF",
          filename: "Inkling-2-Mini-2.6bpw.gguf",
          downloadGb: 8.4,
          workingMemoryGb: 10.2,
          needsMemoryGb: 17,
          testedContext: "32k",
          capabilities: ["Photos", "Thinking depth"],
          hasVisionMmproj: true,
          recommended: true,
          installed: true,
          downloadedBytes: gib(8.4),
          totalBytes: gib(8.4),
          localPath: "C:\\Users\\dev\\AppData\\Local\\RegentsCloak\\models\\Inkling-2-Mini-2.6bpw.gguf",
          sha256Prefix: "7e41c9a0b8f2",
          unfiltered: unfiltered,
        },
        {
          id: "qwen35-4b-q4km",
          name: "Qwen 3.5 4B (Fast + Vision GGUF)",
          role: "fastSmall",
          quant: "Q4_K_M · Apache-2.0 · 8–16 GB PCs",
          repo: "Qwen/Qwen3.5-4B-GGUF",
          filename: "Qwen3.5-4B-Q4_K_M.gguf",
          downloadGb: 3.1,
          workingMemoryGb: 4.6,
          needsMemoryGb: 11,
          testedContext: "32k",
          capabilities: ["Photos", "Coding tools", "Thinking depth"],
          hasVisionMmproj: true,
          recommended: false,
          installed: true,
          downloadedBytes: gib(3.1),
          totalBytes: gib(3.1),
          localPath: "C:\\Users\\dev\\AppData\\Local\\RegentsCloak\\models\\Qwen3.5-4B-Q4_K_M.gguf",
          sha256Prefix: "a19d83f5e412",
          unfiltered: null,
        },
        {
          id: "qwen38-27b-q4km",
          name: "Qwen 3.8 27B (Coding + Vision GGUF)",
          role: "codingTools",
          quant: "Q4_K_M · 24 GB+ VRAM / 32 GB+ RAM",
          repo: "Qwen/Qwen3.8-27B-GGUF",
          filename: "Qwen3.8-27B-Q4_K_M.gguf",
          downloadGb: 16.1,
          workingMemoryGb: 19.8,
          needsMemoryGb: 26,
          testedContext: "64k",
          capabilities: ["Photos", "Coding tools", "Thinking depth"],
          hasVisionMmproj: true,
          recommended: false,
          installed: false,
          downloadedBytes: gib(6.4),
          totalBytes: gib(16.1),
          localPath: null,
          sha256Prefix: "9c3f14d802a7",
          unfiltered: null,
        },
        {
          id: "inkling-2-mini-2.4bpw",
          name: "Inkling 2 Mini (2.4 bpw GGUF)",
          role: "specialist",
          quant: "Ora 2.4 bpw · compact 12 GB VRAM fit",
          repo: "oracomputing/Inkling-2-Mini-GGUF",
          filename: "Inkling-2-Mini-2.4bpw.gguf",
          downloadGb: 7.8,
          workingMemoryGb: 9.4,
          needsMemoryGb: 16,
          testedContext: "32k",
          capabilities: ["Photos", "Thinking depth"],
          hasVisionMmproj: true,
          recommended: false,
          installed: false,
          downloadedBytes: 0,
          totalBytes: gib(7.8),
          localPath: null,
          sha256Prefix: "3b72f0a19e4c",
          unfiltered: unfiltered,
        },
        {
          id: "inkling-2-mini-cyber-iq4nl",
          name: "Inkling 2 Mini Cyber (IQ4_NL + mmproj-F16)",
          role: "specialist",
          quant: "IQ4_NL · security & reverse-engineering specialist",
          repo: "oracomputing/Inkling-2-Mini-Cyber-GGUF",
          filename: "Inkling-2-Mini-Cyber-IQ4_NL.gguf",
          downloadGb: 13.6,
          workingMemoryGb: 16.0,
          needsMemoryGb: 22,
          testedContext: "32k",
          capabilities: ["Photos", "Thinking depth"],
          hasVisionMmproj: true,
          recommended: false,
          installed: false,
          downloadedBytes: 0,
          totalBytes: gib(13.6),
          localPath: null,
          sha256Prefix: "5f18e2b60c91",
          unfiltered: null,
        },
        {
          id: "inkling-2-mini-cyber-q6k",
          name: "Inkling 2 Mini Cyber (Q6_K + mmproj-F16)",
          role: "specialist",
          quant: "Q6_K · high-precision 24 GB+ VRAM specialist",
          repo: "oracomputing/Inkling-2-Mini-Cyber-GGUF",
          filename: "Inkling-2-Mini-Cyber-Q6_K.gguf",
          downloadGb: 20.4,
          workingMemoryGb: 23.6,
          needsMemoryGb: 30,
          testedContext: "32k",
          capabilities: ["Photos", "Thinking depth"],
          hasVisionMmproj: true,
          recommended: false,
          installed: false,
          downloadedBytes: 0,
          totalBytes: gib(20.4),
          localPath: null,
          sha256Prefix: "8d24c7e13b05",
          unfiltered: null,
        },
      ],
    };

    this.managedLlama = {
      running: false,
      modelId: null,
      modelName: null,
      baseUrl: null,
      gpuBackend: "CUDA (NVIDIA RTX)",
      hasVisionMmproj: false,
      summary: "Local engine ready. Start a downloaded model to chat offline.",
      stop: null,
    };

    this.phase3Status = {
      torState: "stopped",
      torBootstrapPercent: 0,
      torSummary: "Tor is stopped.",
      torSocksAddr: null,
      torBinaryPath: "C:\\Program Files\\Regents Cloak\\binaries\\tor.exe",
      coverTrafficLockedOn: true,
      coverTargetCount: 18,
      hypervPreflight: {
        ready: true,
        osSupported: true,
        osVersion: "Windows 11 Pro 24H2 (Build 26100)",
        vmComputeAvailable: true,
        computeCoreDllFound: true,
        guestKernelFound: true,
        guestInitrdFound: true,
        paymentDiskFound: true,
        torBinaryFound: true,
        niclessGuaranteed: true,
        remediationPowershell:
          "Enable-WindowsOptionalFeature -Online -FeatureName VirtualMachinePlatform,Microsoft-Hyper-V -All -NoRestart",
        summary: "This PC is ready to start the Sealed VM.",
        checks: [
          { id: "os", label: "Windows version", ok: true, detail: "Windows 11 Pro 24H2 (Build 26100)" },
          { id: "vmcompute", label: "Virtual Machine Platform", ok: true, detail: "On" },
          { id: "guest", label: "VM files", ok: true, detail: "Installed" },
          { id: "tor", label: "Tor", ok: true, detail: "Installed" },
          { id: "disk", label: "Payment disk", ok: true, detail: "Ready" },
          { id: "nicless", label: "Network card", ok: true, detail: "None. All traffic goes over Tor." },
        ],
      },
      vmState: "stopped",
      vmSummary: "The Sealed VM is stopped.",
      zkapiReady: false,
      torStop: null,
      vmStop: null,
      vmLastCheck: null,
    };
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
    this.state.door = this.doorOpens() ? { state: "open", port: this.state.doorPort } : { state: "closed" };
    const cloned = structuredClone(this.state);
    this.stateListeners.forEach((cb) => cb(cloned));
    return cloned;
  }

  /**
   * Whether the door for connected apps is open, as the app's keeper turns it: Cloak runs, the
   * profile allows no cloud, or the default route or an app that isn't paused can be answered
   * without the Sealed VM (Local, NEAR without Tor, Venice without Tor).
   */
  private doorOpens(): boolean {
    const fw = this.state.firewallSnapshot;
    const profile = this.state.securityProfile;
    const withoutVm = (route: DoorRoute) =>
      routeAllowedInProfile(route, profile) &&
      (route === "local" || (route === "near" && !fw.nearTor) || (route === "venice" && !fw.tokenTor));
    const running = this.phase3Status.torState === "running" && this.phase3Status.vmState === "running";
    return (
      running ||
      profile === "localOnly" ||
      withoutVm(this.state.defaultRoute) ||
      this.apps.some(
        (app) =>
          !app.paused &&
          (withoutVm(app.localOnly ? "local" : (app.route ?? this.state.defaultRoute)) ||
            app.allowedAlternatives.some(withoutVm))
      )
    );
  }

  subscribeState(cb: (s: AppStateSnapshot) => void): UnlistenFn {
    this.stateListeners.add(cb);
    return () => this.stateListeners.delete(cb);
  }

  subscribeTripwire(cb: (p: TripwirePromptEvent) => void): UnlistenFn {
    this.tripwireListeners.add(cb);
    return () => this.tripwireListeners.delete(cb);
  }

  subscribeModelDownload(cb: (ev: ModelDownloadProgressEvent) => void): UnlistenFn {
    this.downloadListeners.add(cb);
    return () => this.downloadListeners.delete(cb);
  }

  subscribeChatOutgoing(cb: (sent: SentRequest) => void): UnlistenFn {
    this.outgoingListeners.add(cb);
    return () => this.outgoingListeners.delete(cb);
  }

  subscribeChatCompose(cb: (text: string) => void): UnlistenFn {
    this.composeListeners.add(cb);
    return () => this.composeListeners.delete(cb);
  }

  subscribeClipboardSecret(cb: (alert: ClipboardSecretAlertDto) => void): UnlistenFn {
    this.clipboardListeners.add(cb);
    return () => this.clipboardListeners.delete(cb);
  }

  openChatWithDraft(text: string): void {
    this.composeListeners.forEach((cb) => cb(text));
  }

  /** Sample notes, a photo with the text Windows read in it, or a transcript, standing in for a file read on this PC. */
  async readChatAttachment(path: string): Promise<ChatAttachment> {
    await new Promise((resolve) => setTimeout(resolve, isRecording(path) ? 1500 : 150));
    const name = path.split(/[\\/]/).pop() ?? path;
    const ext = name.split(".").pop()?.toLowerCase() ?? "";
    if (["png", "jpg", "jpeg", "webp", "gif", "bmp"].includes(ext)) {
      return {
        name,
        text: `Image: ${name} (1×1)\nExtracted content (on-device document OCR):\nSample text read from this photo on this PC.`,
        truncated: false,
        kind: "image",
        detail: "1×1 · Text",
        imageDataBase64: "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=",
        imageMimeType: "image/png",
      };
    }
    if (ext === "pdf") {
      return {
        name,
        text: "--- Page 1 of 1 ---\nSample PDF text extracted locally on this PC.",
        truncated: false,
        kind: "pdf",
        detail: "1 page",
      };
    }
    if (isRecording(name)) {
      const video = ["mp4", "mov", "m4v"].includes(ext);
      const heading = video
        ? "Video audio-track transcript: " + name + " (2m 5s, en-US, Windows Speech, audio track transcription only; no translation or speaker labels)"
        : "Audio transcript: " + name + " (2m 5s, en-US, Windows Speech, transcription only; no translation or speaker labels)";
      return {
        name,
        text: `${heading}\n\n[00:02] Sample words heard in this recording on this PC.\n[01:14] The Windows build ships on Friday.`,
        truncated: false,
        kind: video ? "video" : "audio",
        detail: video ? "2m 5s · Audio track" : "2m 5s · Transcript",
      };
    }
    if (["docx", "odt", "rtf"].includes(ext)) {
      return {
        name,
        text: "Sample document text extracted locally on this PC.",
        truncated: false,
        kind: "document",
        detail: ext.toUpperCase(),
      };
    }
    return {
      name,
      text: "Meeting notes\n\n- Ship the Windows build on Friday.\n- Ask Dana for the signing certificate.\n- Budget review moves to next week.",
      truncated: false,
      kind: "text",
      detail: null,
    };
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
    if (patch.neuralPii !== undefined) this.state.neuralPii = patch.neuralPii;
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

  setLocalVoiceAutoSpeak(enabled: boolean): AppStateSnapshot {
    this.state.localVoiceAutoSpeak = enabled;
    return this.recompute();
  }

  setLocalUseDownloadedVoice(enabled: boolean): AppStateSnapshot {
    this.state.localUseDownloadedVoice = enabled;
    return this.recompute();
  }

  setResponseEffort(effort: ResponseEffort): AppStateSnapshot {
    this.state.responseEffort = effort;
    return this.recompute();
  }

  setFreeMemory(freeMemory: FreeMemory): AppStateSnapshot {
    this.state.freeMemory = freeMemory;
    return this.recompute();
  }

  /** As the back end does, with Alt+Tab, Alt+F4 and Ctrl+Esc standing for ones Windows keeps. */
  setQuickBarShortcut(shortcut: string | null): AppStateSnapshot {
    const kept = this.state.quickBarShortcut;
    if (shortcut !== null && ["Alt+Tab", "Alt+F4", "Ctrl+Esc"].includes(shortcut)) {
      this.state.quickBarRefusal = kept
        ? `Windows didn't accept ${shortcut}. ${kept} is still the shortcut.`
        : `Windows didn't accept ${shortcut}. Choose another.`;
      return this.recompute();
    }
    this.state.quickBarShortcut = shortcut;
    this.state.quickBarRefusal = null;
    return this.recompute();
  }

  setCheckUpdatesAutomatically(on: boolean): AppStateSnapshot {
    this.state.checkUpdatesAutomatically = on;
    return this.recompute();
  }

  setUnfilteredLocal(on: boolean): AppStateSnapshot {
    this.state.unfilteredLocal = on;
    return this.recompute();
  }

  setDoorPort(port: number): AppStateSnapshot {
    if (!Number.isInteger(port) || port < 1024 || port > 65535) {
      throw new Error("Use a number from 1024 to 65535.");
    }
    // 8080 stands in for a port another app holds.
    if (port === 8080 && port !== this.state.doorPort) {
      throw new Error("Another app is using this port.");
    }
    this.state.doorPort = port;
    return this.recompute();
  }

  clearSpendReceipts(): AppStateSnapshot {
    const spend = this.state.spendSnapshot;
    if (spend.corruptLedgerReason === null) {
      spend.recentReceipts = spend.recentReceipts.filter((r) => r.status === "reserved");
    }
    return this.recompute();
  }

  resetSpendLedger(): AppStateSnapshot {
    if (this.state.spendSnapshot.corruptLedgerReason !== null) {
      this.state.spendSnapshot = {
        spentTodayMicroUsd: 0,
        reservedMicroUsd: 0,
        spentThisMonthMicroUsd: 0,
        reservedThisMonthMicroUsd: 0,
        corruptLedgerReason: null,
        quarantinedFile: null,
        recentReceipts: [],
      };
    }
    return this.recompute();
  }

  setDoorModel(model: string): AppStateSnapshot {
    this.state.doorModel = model.trim();
    return this.recompute();
  }

  setVeniceAllTiers(on: boolean): AppStateSnapshot {
    this.state.veniceAllTiers = on;
    return this.recompute();
  }

  setVenicePays(pays: VenicePays): AppStateSnapshot {
    this.state.venicePays = pays;
    return this.recompute();
  }

  setProofFreshness(freshness: ProofFreshness): AppStateSnapshot {
    this.state.proofFreshness = freshness;
    return this.recompute();
  }

  /** Puts the stand-in's settings back as `restore_defaults` does. */
  restoreDefaults(): AppStateSnapshot {
    this.launchAtLogin = false;
    const chatModels = { ...this.state.chatModels };
    delete chatModels.near;
    this.state = {
      ...new BrowserMockBackend().state,
      welcomed: this.state.welcomed,
      completedCodingAgentQuickstart: this.state.completedCodingAgentQuickstart,
      chatModels,
      venicePays: this.state.venicePays,
      surplusUncertainPayment: this.state.surplusUncertainPayment ?? null,
      spendPolicy: this.state.spendPolicy,
      spendSnapshot: this.state.spendSnapshot,
    };
    this.state.firewallSnapshot.spendGuardEnabled = this.state.spendPolicy.enabled;
    this.ragFolders = [];
    return this.setLocalServer(null);
  }

  markWelcomed(): AppStateSnapshot {
    this.state.welcomed = true;
    return this.recompute();
  }

  markCodingAgentQuickstartCompleted(): AppStateSnapshot {
    this.state.completedCodingAgentQuickstart = true;
    return this.recompute();
  }

  /** One second of a quiet tone, as WAV bytes, standing in for Windows' voice. */
  async synthesizeSpeech(text: string): Promise<ArrayBuffer> {
    if (text.trim() === "") throw new Error("There is nothing to read aloud.");
    await new Promise((resolve) => setTimeout(resolve, 400));
    const rate = 22_050;
    const fade = 1_000;
    const wav = new DataView(new ArrayBuffer(44 + rate * 2));
    const ascii = (offset: number, word: string) =>
      [...word].forEach((letter, i) => wav.setUint8(offset + i, letter.charCodeAt(0)));
    ascii(0, "RIFF");
    wav.setUint32(4, 36 + rate * 2, true);
    ascii(8, "WAVE");
    ascii(12, "fmt ");
    wav.setUint32(16, 16, true);
    wav.setUint16(20, 1, true);
    wav.setUint16(22, 1, true);
    wav.setUint32(24, rate, true);
    wav.setUint32(28, rate * 2, true);
    wav.setUint16(32, 2, true);
    wav.setUint16(34, 16, true);
    ascii(36, "data");
    wav.setUint32(40, rate * 2, true);
    for (let i = 0; i < rate; i++) {
      const edge = Math.min(1, i / fade, (rate - 1 - i) / fade);
      wav.setInt16(44 + i * 2, Math.round(3_000 * edge * Math.sin((2 * Math.PI * 440 * i) / rate)), true);
    }
    return wav.buffer;
  }

  setDefaultRoute(route: DoorRoute, smartAutoFailover?: boolean): AppStateSnapshot {
    this.state.defaultRoute = route;
    if (smartAutoFailover !== undefined) this.state.smartAutoFailover = smartAutoFailover;
    return this.recompute();
  }

  setChatModel(route: CloudRoute, model: string): AppStateSnapshot {
    const trimmed = model.trim();
    if (trimmed === "") throw new Error("Pick a model for a cloud provider.");
    this.state.chatModels = { ...this.state.chatModels, [route]: trimmed };
    return this.recompute();
  }

  /**
   * As the back end does, with every provider healthy: NEAR and Venice with their keys, the
   * funded Tempo wallet once Wallet Terms are accepted, and zkAPI with a deposit ready or settling.
   */
  smartPrivateSuggestions(): SmartPrivateSuggestionDto[] {
    const profile = this.state.securityProfile;
    const ready: Record<CloudRoute, boolean> = {
      near: this.credentialsStatus.hasNearKey,
      venice: this.credentialsStatus.hasVeniceKey,
      surplus:
        Boolean(this.credentialsStatus.hasSurplusKey) ||
        (this.state.walletTermsAccepted && this.vaultWallets.some((w) => w.kind === "surplus")),
      tempo:
        this.state.walletTermsAccepted &&
        this.credentialsStatus.senderSidecarAvailable &&
        this.vaultWallets.some((w) => w.kind === "tempo"),
      zkapi:
        this.state.walletTermsAccepted &&
        this.phase3Status.vmState === "running" &&
        ["ready", "settling"].includes(this.zkapiWallet().state.kind),
    };
    const order: Record<SmartPrivatePreset, CloudRoute[]> = {
      fast: ["near", "surplus", "venice", "tempo", "zkapi"],
      coding: ["near", "surplus", "tempo", "venice", "zkapi"],
      reasoning: ["zkapi", "near", "surplus", "tempo", "venice"],
    };
    return (["coding", "reasoning", "fast"] as const).map((preset) => {
      const first = order[preset].find((route) => ready[route] && routeAllowedInProfile(route, profile));
      return {
        preset,
        route: first ?? (profile === "anonCloud" ? "zkapi" : preset === "reasoning" ? "near" : "venice"),
        ready: first !== undefined,
      };
    });
  }

  detectCodingTools(): DetectedCodingTool[] {
    return structuredClone(this.tools);
  }

  wireCodingTool(toolId: string): WireOutcome {
    const tool = this.tools.find((t) => t.id === toolId);
    if (!tool) throw new Error("Cloak doesn't know that coding tool.");
    tool.wired = true;
    const keyPrefix = `ck_win_${Math.random().toString(16).slice(2, 6)}…`;
    const label = tool.wsl ? `${tool.name} (WSL2)` : tool.name;
    this.apps = this.apps.filter((a) => a.name !== label && a.name !== tool.name);
    this.apps.push(this.newApp(`app-${tool.id}`, label, keyPrefix));
    this.recompute();
    const configPath = tool.wsl
      ? `\\\\wsl$\\Ubuntu\\home\\dev\\.${tool.id}\\config.json`
      : `%USERPROFILE%\\.${tool.id}\\settings.json`;
    return {
      toolId: tool.id,
      toolName: tool.name,
      mode: tool.wsl ? "wsl2-config" : "windows-config",
      configPath,
      summary: `Saved owner-only Cloak profile to ${configPath}.`,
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
    const app = this.newApp(`app-${Date.now()}`, trimmed, `${oneTimeApiKey.slice(0, 11)}…`);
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

  setAppPinned(appId: string, pinned: boolean): void {
    const app = this.apps.find((a) => a.id === appId);
    if (!app) throw new Error("That app isn't connected anymore.");
    app.pinned = pinned;
  }

  setAppPaused(appId: string, paused: boolean): void {
    const app = this.apps.find((a) => a.id === appId);
    if (!app) throw new Error("That app isn't connected anymore.");
    app.paused = paused;
    this.recompute();
  }

  /** The tray panel's pinned apps: the back end's rules for them, without Smart Private Cloud failover. */
  getPinnedApps(): PinnedAppDto[] {
    const profile = this.state.securityProfile;
    const cloudRoutes = (Object.keys(DOOR_ROUTE_META) as DoorRoute[]).filter(
      (route) => route !== "local" && routeAllowedInProfile(route, profile)
    );
    return this.apps
      .filter((app) => app.pinned)
      .map((app) => {
        const primary = app.route ?? this.state.defaultRoute;
        const resolved = [primary, ...app.allowedAlternatives].find((route) => cloudRoutes.includes(route));
        let cloud: PinnedAppCloud;
        if (this.state.doorPaused || app.paused) {
          cloud = { kind: "switch", enabled: false, canSwitch: false, detail: "Paused" };
        } else if (cloudRoutes.length === 0) {
          cloud = { kind: "switch", enabled: false, canSwitch: false, detail: "Cloud blocked in Settings" };
        } else if (!resolved) {
          cloud = { kind: "chooseProvider", providers: cloudRoutes };
        } else if (app.localOnly) {
          cloud = { kind: "switch", enabled: false, canSwitch: true, detail: "On this PC only" };
        } else {
          const name = DOOR_ROUTE_META[resolved].shortLabel;
          cloud = { kind: "switch", enabled: true, canSwitch: true, detail: resolved === primary ? name : `${name} instead` };
        }
        return { id: app.id, name: app.name, cloud };
      });
  }

  setPinnedAppCloud(appId: string, cloud: boolean, provider: DoorRoute | null): void {
    const app = this.apps.find((a) => a.id === appId);
    if (!app) throw new Error("That app isn't connected anymore.");
    app.localOnly = !cloud;
    if (provider) app.route = provider;
    this.recompute();
  }

  setAppRules(appId: string, rules: AppRulesDto): void {
    const app = this.apps.find((a) => a.id === appId);
    if (!app) throw new Error("That app isn't connected anymore.");
    if (rules.localOnly !== null) app.localOnly = rules.localOnly;
    app.route = rules.route;
    const model = rules.modelOverride.trim();
    app.modelOverride = model === "" ? null : model;
    app.allowedAlternatives = rules.allowedAlternatives.filter(
      (alt, i, all) => alt !== rules.route && all.indexOf(alt) === i
    );
    app.dailyLimitMicroUsd = rules.dailyLimitMicroUsd;
    app.monthlyLimitMicroUsd = rules.monthlyLimitMicroUsd;
    app.perRequestLimitMicroUsd = rules.perRequestLimitMicroUsd;
    app.projectId = rules.projectId ?? null;
    app.paused = rules.paused;
    const wanted = app.route ?? this.state.defaultRoute;
    app.effectiveRoute =
      !app.localOnly && routeAllowedInProfile(wanted, this.state.securityProfile)
        ? wanted
        : "local";
    this.recompute();
  }

  /** A newly added app: the default route and no rules of its own. */
  private newApp(id: string, name: string, keyPrefix: string): ConnectedAppDto {
    return {
      id,
      name,
      keyPrefix,
      route: null,
      effectiveRoute: this.state.defaultRoute,
      localOnly: false,
      modelOverride: null,
      allowedAlternatives: [],
      paused: false,
      pinned: false,
      spentTodayMicroUsd: 0,
      reservedTodayMicroUsd: 0,
      spentThisMonthMicroUsd: 0,
      reservedThisMonthMicroUsd: 0,
      dailyLimitMicroUsd: null,
      monthlyLimitMicroUsd: null,
      perRequestLimitMicroUsd: null,
      projectId: null,
      createdAt: new Date().toISOString(),
    };
  }

  listRecentActivity(): ActivityEntryDto[] {
    return structuredClone(this.activity);
  }

  scrubPreview(text: string, maskEntities: boolean): ScrubPreviewResult {
    return browserScrub(text, maskEntities, this.effectivePrivateWords());
  }

  readChats(): SavedChats {
    return {
      saving: this.chatSaving,
      chats: structuredClone([...this.savedChats.values()]).sort((a, b) => b.created - a.created),
    };
  }

  createChat(id: string, created: number, continuedFrom: ChatLink | null): boolean {
    if (!this.chatSaving) return false;
    this.savedChats.set(id, { id, created, messages: [], continuedFrom, unreadable: false });
    return true;
  }

  deleteChat(id: string): void {
    this.savedChats.delete(id);
  }

  setChatSaving(saving: boolean): void {
    this.chatSaving = saving;
    if (!saving) this.savedChats.clear();
  }

  saveChatMessage(chat: string, message: ChatMessage): void {
    const saved = this.savedChats.get(chat);
    if (saved && !saved.messages.some((m) => m.id === message.id)) {
      saved.messages.push(structuredClone(message));
    }
  }

  async sendChatTurn(request: ChatTurnRequest, onReply: (piece: string) => void): Promise<ChatTurnResponse> {
    const stop = new AbortController();
    // Every turn but a Boundless Tempo one can be stopped, as in the app.
    if (request.route !== "tempo") this.chatStops.set(request.turnId, stop);
    try {
      return await this.answerChatTurn(request, onReply, stop.signal);
    } finally {
      this.chatStops.delete(request.turnId);
    }
  }

  stopChatTurn(turnId: string): void {
    this.chatStops.get(turnId)?.abort();
  }

  /**
   * Plays a short made-up task: three steps, the task as the door would have reworded it with the
   * first, then an answer, unless Stop or the Sealed VM's stop ends it first.
   */
  async startAgentTask(request: AgentTaskRequest, onUpdate: (update: AgentTaskUpdate) => void): Promise<AgentTaskEnd> {
    if (request.route !== "zkapi" && request.route !== "tempo") {
      throw new Error("Agent tasks run in zkAPI and Boundless chats.");
    }
    if (this.agentStops.has(request.chatId)) throw new Error("A task is running in this chat.");
    if (this.phase3Status.vmState !== "running") return { kind: "cloakStopped" };
    const run = { stop: new AbortController(), why: null as "owner" | "cloak" | null };
    this.agentStops.set(request.chatId, run);
    const steps: AgentStep[] = [
      { tool: "bash", detail: "ls -la" },
      { tool: "read", detail: "README.md" },
      { tool: "write", detail: "notes/summary.md" },
    ];
    try {
      for (const [i, step] of steps.entries()) {
        if (!(await waitUnlessStopped(900, run.stop.signal))) break;
        this.agentRan.add(request.chatId);
        onUpdate({ kind: "step", step });
        if (i === 0) onUpdate({ kind: "reworded", text: standInRewrite(request.task) });
      }
      if (!run.stop.signal.aborted && (await waitUnlessStopped(700, run.stop.signal))) {
        return {
          kind: "answered",
          answer: "I listed the folder, read **README.md** and wrote a short summary to `notes/summary.md`.",
        };
      }
      return run.why === "cloak" ? { kind: "cloakStopped" } : { kind: "stopped" };
    } finally {
      this.agentStops.delete(request.chatId);
    }
  }

  stopAgentTask(chatId: string): void {
    const run = this.agentStops.get(chatId);
    if (!run) return;
    run.why ??= "owner";
    run.stop.abort();
  }

  ranAgentChats(): string[] {
    return [...this.agentRan];
  }

  /** The new message as it leaves, as the back end's `sent_text` decides it: reworded, or as written only when the person chose so. */
  private sentText(request: ChatTurnRequest): string {
    const { wording } = request;
    const written = request.prompt.trim();
    const profile = this.state.securityProfile;
    const locked = () =>
      new Error(`Prompt rewriting is locked ON with the '${SECURITY_PROFILE_META[profile].title}' security profile.`);
    if (wording.kind === "reworded") {
      if (wording.text.trim() === "") throw new Error("Reword it to send.");
      return wording.text.trim();
    }
    if (wording.kind === "original") {
      if (enforcesPromptRewriting(profile)) throw locked();
      return written;
    }
    if (!routeRewords(request.route)) return written;
    if (enforcesPromptRewriting(profile)) throw locked();
    if (this.state.firewallSnapshot.rewriteMode === "off") return written;
    throw new Error("Rewording is on, so this message goes only once it is reworded on this PC.");
  }

  /** The checks and secret scan a turn gets before anything leaves, shared by a review and a send. */
  private prepareTurn(request: ChatTurnRequest): BrowserScrub {
    const attached = [request, ...request.history].flatMap((m) => m.attachments.map((file) => file.text));
    if (request.route !== "local" && attached.length > 0) {
      throw new Error("Attached files stay on this PC. Use them in a Local AI chat.");
    }
    return browserScrub(
      [this.sentText(request), ...request.history.map((m) => m.reworded ?? m.content), ...attached].join("\n\n"),
      this.state.firewallSnapshot.maskEntities,
      this.effectivePrivateWords(),
    );
  }

  private blocksBeforeSend(request: ChatTurnRequest, scrub: ScrubPreviewResult): boolean {
    return (
      request.route !== "local" &&
      this.state.firewallSnapshot.blockSecrets &&
      scrub.secretCount > 0 &&
      !request.allowScrubAndSend
    );
  }

  getNeuralPiiStatus(): NeuralPiiStatusSnapshot {
    const installed = this.neuralPiiInstalled;
    const loaded = installed && Boolean(this.state.neuralPii);
    return {
      status: installed ? (loaded ? { state: "ready" } : { state: "installed" }) : { state: "notDownloaded" },
      totalBytes: 12_110_000,
      formattedSize: "12.1 MB",
      modelVersion: "1.1.0",
      isInstalledOnDisk: installed,
      isLoaded: loaded,
      buildInfo: installed ? "preview" : null,
    };
  }

  downloadNeuralPiiModel(): NeuralPiiStatusSnapshot {
    this.neuralPiiInstalled = true;
    this.updateFirewallRule({ neuralPii: true });
    return this.getNeuralPiiStatus();
  }

  removeNeuralPiiModel(): NeuralPiiStatusSnapshot {
    this.neuralPiiInstalled = false;
    this.updateFirewallRule({ neuralPii: false });
    return this.getNeuralPiiStatus();
  }

  getOfflineVoiceStatus(): OfflineVoiceStatusDto {
    const installed = this.offlineVoiceInstalled;
    return {
      state: installed ? "installed" : "notDownloaded",
      downloadedBytes: installed ? 398_653_248 : 0,
      totalBytes: 398_653_248,
      currentFile: null,
      error: null,
      modelId: "supertonic-3",
      revision: "3cadd1ee6394adea1bd021217a0e650ede09a323",
      voiceName: "F1",
      loaded: false,
    };
  }

  downloadOfflineVoice(): OfflineVoiceStatusDto {
    this.offlineVoiceInstalled = true;
    return this.getOfflineVoiceStatus();
  }

  removeOfflineVoice(): OfflineVoiceStatusDto {
    this.offlineVoiceInstalled = false;
    this.setLocalUseDownloadedVoice(false);
    return this.getOfflineVoiceStatus();
  }

  private neuralPiiCheck(request: ChatTurnRequest): {
    blockedReason: string | null;
    degradedReason: string | null;
  } {
    if (
      request.route === "local" ||
      !this.state.firewallSnapshot.maskEntities ||
      !this.state.neuralPii ||
      this.neuralPiiInstalled
    ) {
      return { blockedReason: null, degradedReason: null };
    }
    const unavailable =
      "Smart masking is unavailable (not downloaded). Download the 12.1 MB model in Apps & Firewall or send with basic regex checks.";
    if (this.state.firewallSnapshot.neuralPiiFailurePolicyIsBlock && !request.allowDegradedNeural) {
      return { blockedReason: unavailable, degradedReason: null };
    }
    return {
      blockedReason: null,
      degradedReason: "Smart masking is unavailable; basic regex masking was used.",
    };
  }

  reviewChatTurn(request: ChatTurnRequest): ChatTurnReview {
    if (request.route === "local") throw new Error("Local AI requests stay on this PC.");
    const scrub = this.prepareTurn(request);
    if (this.blocksBeforeSend(request, scrub)) return { state: "blocked", reason: secretBlockReason(scrub) };
    const neural = this.neuralPiiCheck(request);
    if (neural.blockedReason) {
      return { state: "blocked", reason: neural.blockedReason, neuralPiiBlocked: true };
    }
    const sent = this.sentRequestFor(request, scrub);
    const earlier = request.history.map((m) => ({
      role: m.role,
      content: browserScrub(m.reworded ?? m.content, this.state.firewallSnapshot.maskEntities, this.effectivePrivateWords()).scrubbed,
    }));
    const fingerprint = JSON.stringify([sent.route, sent.viaTor, sent.model, sent.message, earlier]);
    const totalChars = sent.message.length + earlier.reduce((sum, m) => sum + m.content.length, 0);
    const approxInputTokens = Math.max(1, Math.ceil(totalChars / 4));
    const typicalReplyMinTokens = 200;
    const typicalReplyMaxTokens = 1000;
    const rateIn =
      request.route === "surplus" ? 0.15 : request.route === "venice" ? 0.45 : request.route === "near" ? 0.3 : request.route === "tempo" ? 0.45 : 1.0;
    const rateOut =
      request.route === "surplus" ? 0.6 : request.route === "venice" ? 1.8 : request.route === "near" ? 1.2 : request.route === "tempo" ? 1.9 : 3.0;
    const lowMicroUSD = Math.max(100, Math.round(approxInputTokens * rateIn + typicalReplyMinTokens * rateOut));
    const highMicroUSD = Math.max(lowMicroUSD, Math.round(approxInputTokens * rateIn + typicalReplyMaxTokens * rateOut));
    const overCap =
      this.state.spendPolicy.enabled &&
      highMicroUSD > this.state.spendPolicy.perCallLimitMicroUsd;
    const costEstimate: CloudCostEstimate = {
      route: request.route,
      model: request.model,
      approxInputTokens,
      typicalReplyMinTokens,
      typicalReplyMaxTokens,
      lowMicroUSD,
      highMicroUSD,
      fundingSourceLabel:
        request.route === "surplus"
          ? "Surplus isolated Base USDC / API key"
          : request.route === "venice"
            ? "Venice DIEM / USD credits or Base USDC"
            : request.route === "near"
              ? "NEAR AI account credits"
              : request.route === "tempo"
                ? "Boundless Tempo USDC.e"
                : "zkAPI ETH deposit",
      availableCapacityNote: overCap
        ? "Estimated turn ceiling exceeds your per-request spend cap."
        : null,
      isCapacityWarning: overCap,
      displayRange: `Est. $${(lowMicroUSD / 1_000_000).toFixed(4)} – $${(highMicroUSD / 1_000_000).toFixed(4)}`,
    };
    return {
      state: "ready",
      request: sent,
      earlier,
      fingerprint,
      costEstimate,
      degradedPrivacyReason: neural.degradedReason,
    };
  }

  private async answerChatTurn(
    request: ChatTurnRequest,
    onReply: (piece: string) => void,
    stop: AbortSignal,
  ): Promise<ChatTurnResponse> {
    const fw = this.state.firewallSnapshot;
    const scrub = this.prepareTurn(request);
    const earlier = `Received ${request.history.length} earlier message${request.history.length === 1 ? "" : "s"} from this chat.`;
    const id = request.turnId;
    const timestamp = new Date().toISOString();

    if (this.blocksBeforeSend(request, scrub)) {
      const reason = secretBlockReason(scrub);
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
        summary: `Blocked ${plural(scrub.secretCount, "secret", "secrets")} before ${DOOR_ROUTE_META[request.route].label}`,
        destinationHost: request.route === "near" ? "cloud-api.near.ai" : "api.venice.ai",
        privacyMode: "Blocked before sending",
        signatureStatus: null,
        redactedWirePreview: `Found ${scrub.secretKinds.join(", ")}. Nothing was sent.`,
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
        tokens: null,
        restoredCount: 0,
        nearSignature: null,
        sentRequest: null,
        guarantees: ["Nothing sent", "Secret never saved"],
        timestamp,
        failure: null,
        stopped: false,
      };
    }

    const neural = this.neuralPiiCheck(request);
    if (neural.blockedReason) {
      return {
        id,
        route: request.route,
        model: request.model,
        reply: neural.blockedReason,
        blocked: true,
        blockReason: neural.blockedReason,
        neuralPiiBlocked: true,
        secretsDetected: scrub.secretCount,
        secretKinds: scrub.secretKinds,
        entitiesMasked: scrub.entityCount,
        costMicroUsd: 0,
        tokens: null,
        restoredCount: 0,
        nearSignature: null,
        sentRequest: null,
        guarantees: ["Nothing sent", "Smart masking required"],
        timestamp,
        failure: null,
        stopped: false,
      };
    }

    // A reviewed request goes out only as the person saw it.
    if (request.route !== "local" && request.reviewed !== undefined) {
      const review = this.reviewChatTurn({ ...request, reviewed: undefined });
      if (review.state !== "ready" || review.fingerprint !== request.reviewed) {
        throw new Error(`${REVIEW_CHANGED}`);
      }
    }

    // Preview failures: Direct Venice without what pays for it (the Venice wallet, or a saved
    // key), or with Tor routing on while Cloak is stopped, stops before sending.
    const venicePays = request.pays ?? this.state.venicePays;
    const veniceUnpaid =
      venicePays === "key"
        ? !this.credentialsStatus.hasVeniceKey
        : !this.vaultWallets.some((w) => w.kind === "venice");
    const veniceStop: string | null =
      request.route !== "venice"
        ? null
        : veniceUnpaid
          ? venicePays === "key"
            ? "Add your Venice key in Private Cloud."
            : "Create a Venice wallet in Private Cloud."
          : fw.tokenTor && this.phase3Status.vmState !== "running"
            ? "Start Cloak, then try again."
            : null;
    const veniceGuarantees = [
      fw.tokenTor ? "Over Tor" : "Direct connection",
      "Zero retention",
      ...(venicePays === "wallet" ? ["Pays per prompt in USDC on Base"] : []),
    ];
    // NEAR without its key, or with NEAR's Tor switch on while Cloak's Tor isn't running, stops before sending.
    const nearStop: string | null =
      request.route !== "near"
        ? null
        : !this.credentialsStatus.hasNearKey
          ? "Add your NEAR key in Private Cloud."
          : fw.nearTor && this.phase3Status.torState !== "running"
            ? "Start Cloak to route NEAR AI through Tor."
            : null;
    const nearGuarantees = ["Encrypted end to end", fw.nearTor ? "Over Tor" : "Direct connection"];
    const stopBeforeSending = veniceStop ?? nearStop;
    if (stopBeforeSending !== null) {
      return {
        id,
        route: request.route,
        model: request.model,
        reply: stopBeforeSending,
        blocked: false,
        blockReason: null,
        secretsDetected: scrub.secretCount,
        secretKinds: scrub.secretKinds,
        entitiesMasked: scrub.entityCount,
        costMicroUsd: 0,
        tokens: null,
        restoredCount: 0,
        nearSignature: null,
        sentRequest: null,
        guarantees: request.route === "near" ? nearGuarantees : veniceGuarantees,
        timestamp,
        failure: "notSent",
        stopped: false,
      };
    }

    const isLocal = request.route === "local";
    const cost = isLocal
      ? 0
      : request.route === "zkapi"
        ? 18_000
        : request.route === "surplus"
          ? 7_200
          : 12_000;
    const guarantees = isLocal
      ? ["Stayed on this PC", this.state.localServerUrl ? "Local server" : "Built-in model (CUDA)", "$0.00"]
      : request.route === "near"
        ? nearGuarantees
        : request.route === "surplus"
          ? [
              this.state.surplusRequireZdr !== false ? "Zero-data-retention (ZDR) enforced" : "Standard privacy",
              fw.tokenTor ? "Over Tor" : "Direct connection",
              "Isolated Base USDC wallet / API key",
            ]
          : request.route === "zkapi"
            ? [
                "Runs in the Sealed VM, which has no network card",
                "Tor and Cover Traffic always on",
                "Nothing links to your account or wallet",
              ]
            : request.route === "tempo"
              ? [fw.tokenTor ? "Over Tor" : "Direct connection", "Pays per prompt in USDC.e on Tempo"]
              : veniceGuarantees;

    // A turn starts after 300 ms, a cloud one announcing what it sends. Local AI
    // and Venice then write their reply in pieces; the others answer whole.
    if (!(await waitUnlessStopped(300, stop))) {
      return this.stoppedTurn(request, scrub, null, guarantees, timestamp);
    }
    const sentRequest = isLocal ? null : this.sentRequestFor(request, scrub);
    if (sentRequest) this.outgoingListeners.forEach((cb) => cb(structuredClone(sentRequest)));
    const streams = isLocal || request.route === "venice";
    if (!(await waitUnlessStopped(streams ? 600 : 1200, stop))) {
      return this.stoppedTurn(request, scrub, sentRequest, guarantees, timestamp);
    }

    // Typing "signature unavailable" or "signature invalid" previews those NEAR results.
    const prompt = request.prompt.toLowerCase();
    const nearSignature: NearSignature | null =
      request.route !== "near"
        ? null
        : prompt.includes("signature invalid")
          ? { state: "invalidBlocked" }
          : prompt.includes("signature unavailable")
            ? fw.nearRequireSignature
              ? { state: "unavailableBlocked" }
              : { state: "unavailable", completion: "chatcmpl-7f3a9c2e41b84d0a" }
            : { state: "modelVerified", ...PREVIEW_NEAR_SIGNED };
    if (nearSignature?.state === "invalidBlocked" || nearSignature?.state === "unavailableBlocked") {
      return {
        id,
        route: request.route,
        model: request.model,
        reply: "Cloak blocked this NEAR reply before showing it.",
        blocked: false,
        blockReason: null,
        secretsDetected: scrub.secretCount,
        secretKinds: scrub.secretKinds,
        entitiesMasked: scrub.entityCount,
        costMicroUsd: 0,
        tokens: null,
        restoredCount: 0,
        nearSignature,
        sentRequest,
        guarantees,
        timestamp,
        failure: "mayHaveSent",
        stopped: false,
      };
    }

    const citations: RagCitationDto[] | undefined =
      isLocal && !request.continued && request.useRag && this.ragFolders.length > 0
        ? [
            {
              relativePath: "Architecture/Windows-Security.md",
              citation: "L14-L38",
              snippet:
                "All API keys and self-custodial wallets are encrypted at rest via Windows DPAPI and owner-only DACL.",
            },
          ]
        : undefined;

    // A cloud provider answers with the placeholders it was sent, and Cloak puts the masked text back.
    const { text: reply, restored } = isLocal
      ? {
          text: `Local AI (${request.model}) answered on this PC.${citations ? " It used your Library notes, and nothing left this PC." : ""}\n\n${earlier}\n\nThis is a preview reply.\n\n${PREVIEW_FORMATTING}`,
          restored: 0,
        }
      : browserRestore(
          `${request.route.toUpperCase()} (${request.model}) got your message with private details masked, and Cloak put them back here:\n\n"${scrub.scrubbed.slice(0, 160)}"\n\n${earlier}`,
          scrub.masked,
        );

    // Four words every 35 ms, until the reply is whole or the turn is stopped.
    if (streams) {
      const words = reply.match(/\S+\s*|\s+/g) ?? [];
      for (let i = 0; i < words.length; i += 4) {
        onReply(words.slice(i, i + 4).join(""));
        if (!(await waitUnlessStopped(35, stop))) {
          return this.stoppedTurn(request, scrub, sentRequest, guarantees, timestamp);
        }
      }
    }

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
        : `Answered by ${DOOR_ROUTE_META[request.route].label} (${request.model})`,
      destinationHost: isLocal ? "This PC" : request.route,
      privacyMode: guarantees.join(" · "),
      signatureStatus:
        nearSignature?.state === "modelVerified"
          ? "Model signature verified"
          : nearSignature
            ? "Signature unavailable"
            : null,
      redactedWirePreview: scrub.scrubbed.slice(0, 220),
    });
    this.recompute();

    const attestationSummary =
      request.route === "near"
        ? "NEAR TEE verified (4 servers, 8 GPUs · PQ-TLS)"
        : null;

    const surplusReceipt =
      request.route === "surplus"
        ? {
            requestedModel: request.model,
            actualModel: request.model,
            provider: "deepinfra-zdr-us-west",
            providerFamily: "deepinfra",
            requestId: `surp-${id.slice(0, 8)}`,
            marketplaceAttempts: 1,
            routingDecisionMs: 14,
            buyerCostMicroUsd: cost,
            listCostMicroUsd: Math.round(cost / 0.6),
            costUsd: (cost / 1_000_000).toFixed(4),
            discountPct: 40,
            paymentScheme: "exact" as const,
            adaptedParams: null,
            modelMismatch: false,
          }
        : null;

    const usageReceipt = !isLocal
      ? {
          fundingKind:
            request.route === "venice" && venicePays === "key"
              ? ("account_credit" as const)
              : request.route === "near"
                ? ("account_credit" as const)
                : ("wallet_payment" as const),
          costSource: "reported" as const,
          status: "settled" as const,
          promptTokens: 1204,
          completionTokens: 356,
          totalTokens: 1560,
          computeValueMicroUSD: cost,
          railLabel: sentRequest?.spendingMethod ?? request.route,
          note:
            request.route === "surplus"
              ? "40% saved vs list price · ZDR"
              : null,
        }
      : null;

    return {
      id,
      route: request.route,
      model: request.model,
      reply,
      blocked: false,
      blockReason: null,
      failure: null,
      stopped: false,
      secretsDetected: scrub.secretCount,
      secretKinds: scrub.secretKinds,
      entitiesMasked: scrub.entityCount,
      costMicroUsd: cost,
      // Preview counts, on the providers that report them (NEAR, Venice, and Surplus).
      tokens:
        request.route === "near" || request.route === "venice" || request.route === "surplus"
          ? { input: 1204, output: 356 }
          : null,
      restoredCount: restored,
      nearSignature,
      sentRequest,
      guarantees,
      timestamp,
      citations,
      attestationSummary,
      surplusReceipt,
      usageReceipt,
      degradedPrivacyReason: neural.degradedReason,
    };
  }

  /** A turn the person stopped. Once its request went out, it may have reached the provider. */
  private stoppedTurn(
    request: ChatTurnRequest,
    scrub: ScrubPreviewResult,
    sentRequest: SentRequest | null,
    guarantees: string[],
    timestamp: string,
  ): ChatTurnResponse {
    const isLocal = request.route === "local";
    this.activity.unshift({
      id: request.turnId,
      timestamp,
      appName: "Cloak Chat",
      route: request.route,
      model: request.model,
      status: scrub.secretCount > 0 || scrub.entityCount > 0 ? "scrubbed" : "allowed",
      secretsBlocked: scrub.secretCount,
      entitiesMasked: scrub.entityCount,
      secretKinds: scrub.secretKinds,
      costMicroUsd: 0,
      summary: `Stopped before ${DOOR_ROUTE_META[request.route].label} ${isLocal ? "finished" : "answered"}`,
      destinationHost: isLocal ? "This PC" : request.route,
      privacyMode: guarantees.join(" · "),
      signatureStatus: null,
      redactedWirePreview: scrub.scrubbed.slice(0, 220),
    });
    this.recompute();
    return {
      id: request.turnId,
      route: request.route,
      model: request.model,
      // As on the Mac, a stopped local reply keeps none of its text.
      reply: isLocal ? "" : "You stopped this message.",
      blocked: false,
      blockReason: null,
      failure: isLocal || sentRequest ? "mayHaveSent" : "notSent",
      stopped: true,
      secretsDetected: scrub.secretCount,
      secretKinds: scrub.secretKinds,
      entitiesMasked: scrub.entityCount,
      costMicroUsd: 0,
      tokens: null,
      restoredCount: 0,
      nearSignature: null,
      sentRequest,
      guarantees,
      timestamp,
    };
  }

  private sentRequestFor(request: ChatTurnRequest, scrub: ScrubPreviewResult): SentRequest {
    const fw = this.state.firewallSnapshot;
    const scrubSecrets = Boolean(request.allowScrubAndSend) && scrub.secretCount > 0;
    const [spendingMethod, spendingDetail] =
      request.route === "venice"
        ? PREVIEW_VENICE_SPENDING[request.pays ?? this.state.venicePays]
        : PREVIEW_SPENDING[request.route];
    return {
      turnId: request.turnId,
      sentAt: new Date().toISOString(),
      route: request.route,
      model: request.model,
      destination: PREVIEW_DESTINATIONS[request.route],
      viaTor: request.route === "near" ? fw.nearTor : request.route === "zkapi" || fw.tokenTor,
      message: browserScrub(this.sentText(request), fw.maskEntities, this.state.privateWords).scrubbed,
      rewrittenLocally: request.wording.kind === "reworded",
      maskedCount: scrub.entityCount,
      maskedKinds: [],
      secretsScrubbed: scrubSecrets ? scrub.secretCount : 0,
      secretKinds: scrubSecrets ? scrub.secretKinds : [],
      earlierMessages: request.history.length,
      noteFiles: [],
      spendingMethod,
      spendingDetail,
    };
  }

  discoverLocalServers(): DiscoveredLocalServerDto[] {
    return structuredClone(this.localServers);
  }

  setLocalServer(baseUrl: string | null, model?: string): AppStateSnapshot {
    if (baseUrl !== null) {
      const parsed = new URL(baseUrl);
      if (parsed.hostname !== "127.0.0.1" && parsed.hostname !== "localhost") {
        throw new Error("Cloak only works with model servers on this PC. Pick another one.");
      }
    }
    this.state.localServerUrl = baseUrl;
    this.credentialsStatus.activeLocalServerUrl = baseUrl ?? this.managedLlama.baseUrl;
    this.localServers = this.localServers.map((s) => ({
      ...s,
      active: baseUrl !== null && s.baseUrl === baseUrl,
    }));
    if (model && model.trim()) {
      this.state.defaultModel = model.trim();
      this.state.defaultRoute = "local";
    }
    return this.recompute();
  }

  listRagFolders(): RagFolderDto[] {
    return structuredClone(this.ragFolders);
  }

  addRagFolder(path: string): RagFolderDto {
    const trimmed = path.trim();
    if (!trimmed) throw new Error("Choose a folder.");
    const parts = trimmed.split(/[\\/]/).filter(Boolean);
    const name = parts[parts.length - 1] ?? "LocalFolder";
    const folder: RagFolderDto = {
      id: `rag-${Date.now()}`,
      path: trimmed,
      name,
      fileCount: 14,
      chunkCount: 92,
      tagCount: 7,
      wikilinkCount: 18,
      lastIndexedAt: new Date().toISOString(),
      watching: true,
    };
    this.ragFolders.push(folder);
    return structuredClone(folder);
  }

  removeRagFolder(folderId: string): boolean {
    const before = this.ragFolders.length;
    this.ragFolders = this.ragFolders.filter((f) => f.id !== folderId);
    return this.ragFolders.length < before;
  }

  reindexRagFolder(folderId: string): RagFolderDto {
    const folder = this.ragFolders.find((f) => f.id === folderId);
    if (!folder) throw new Error("That folder isn't in the Library anymore.");
    folder.lastIndexedAt = new Date().toISOString();
    if (folder.fileCount === 0) {
      Object.assign(folder, { fileCount: 14, chunkCount: 92, tagCount: 7, wikilinkCount: 18 });
    } else {
      folder.chunkCount += 2;
    }
    return structuredClone(folder);
  }

  getRagIndexSize(): RagIndexSize {
    const fileCount = this.ragFolders.reduce((sum, f) => sum + f.fileCount, 0);
    const chunkCount = this.ragFolders.reduce((sum, f) => sum + f.chunkCount, 0);
    return { fileCount, chunkCount, bytes: 94_208 + chunkCount * 3_300 };
  }

  clearRagIndex(): RagIndexSize {
    for (const folder of this.ragFolders) {
      Object.assign(folder, {
        fileCount: 0,
        chunkCount: 0,
        tagCount: 0,
        wikilinkCount: 0,
        lastIndexedAt: null,
      });
    }
    return this.getRagIndexSize();
  }

  searchRag(query: string, limit = 6): RagHitDto[] {
    const q = query.trim().toLowerCase();
    if (!q || this.ragFolders.every((f) => f.chunkCount === 0)) return [];
    const folder = this.ragFolders[0];
    const samples: RagHitDto[] = [
      {
        folderId: folder.id,
        relativePath: "Architecture/Windows-Security.md",
        citation: "L14-L38",
        snippet: `Matched "${query.trim()}" — DPAPI CryptProtectData and owner-only DACL protect stored keys and .cloakvault exports on Windows 11.`,
        score: 9.42,
        title: "Windows Security Posture",
        tags: ["security", "windows", "dpapi"],
        wikilinks: ["CloakVault Format", "Privacy Shield"],
      },
      {
        folderId: folder.id,
        relativePath: "Notes/Local-RAG-Design.md",
        citation: "L41-L67",
        snippet: `SQLite FTS5 BM25 indexing with Obsidian frontmatter tags and [[wikilink]] neighbor expansion stays 100% on-device.`,
        score: 7.85,
        title: "Local Folder RAG Design",
        tags: ["rag", "obsidian", "sqlite"],
        wikilinks: ["Windows Security Posture"],
      },
      {
        folderId: folder.id,
        relativePath: "Runbooks/Coding-Agents.md",
        citation: "L8-L29",
        snippet: `CloakDoor binds strictly to 127.0.0.1:8742 and checks Origin headers before forwarding Claude Code or Codex turns.`,
        score: 6.14,
        title: "Coding Agent Wiring",
        tags: ["agents", "wsl2"],
        wikilinks: ["Privacy Shield"],
      },
    ];
    return samples.slice(0, Math.max(1, limit));
  }

  getProviderCredentialsStatus(): ProviderCredentialsStatusDto {
    return structuredClone(this.credentialsStatus);
  }

  setNearApiKey(apiKey: string | null): ProviderCredentialsStatusDto {
    this.credentialsStatus.hasNearKey = Boolean(apiKey && apiKey.trim().length > 0);
    return structuredClone(this.credentialsStatus);
  }

  verifyNearTee(model?: string): NearAttestationResultDto {
    if (this.state.securityProfile !== "privateCloud") {
      throw new Error("NEAR TEE verification is blocked by current Security Profile.");
    }
    return {
      ok: true,
      model: model ?? "Qwen/Qwen3.8-27B",
      modelServers: 4,
      gpus: 8,
      modelKeyFingerprint: "ed25519:7a4f…c91e",
      gatewayTlsSha256: "sha256:9c2e…41b0",
      tlsProtocol: "TLSv1.3",
      tlsKeyExchange: "X25519MLKEM768",
      hybridPqc: true,
      summary: "Verified 4 Intel TDX servers (8 GPUs) · X25519MLKEM768 hybrid PQC · Ed25519 model key pinned.",
    };
  }

  setVeniceApiKey(apiKey: string | null): ProviderCredentialsStatusDto {
    this.credentialsStatus.hasVeniceKey = Boolean(apiKey && apiKey.trim().length > 0);
    return structuredClone(this.credentialsStatus);
  }

  testVeniceConnection(): VeniceConnectionCheckDto {
    if (this.state.securityProfile !== "privateCloud") {
      throw new Error("Venice connection test is blocked by current Security Profile.");
    }
    if (!this.credentialsStatus.hasVeniceKey) {
      return {
        ok: false,
        modelCount: 0,
        sampleModels: [],
        viaTor: this.state.firewallSnapshot.tokenTor,
        latencyMs: 0,
        summary: "Save a Venice API key first to verify Direct Venice connectivity.",
      };
    }
    const viaTor = this.state.firewallSnapshot.tokenTor;
    if (viaTor && this.phase3Status.vmState !== "running") {
      return {
        ok: false,
        modelCount: 0,
        sampleModels: [],
        viaTor,
        latencyMs: 0,
        summary: "Start Cloak, then try again.",
      };
    }
    return {
      ok: true,
      modelCount: 18,
      sampleModels: ["qwen3-235b-a22b", "llama-3.3-70b", "deepseek-r1-671b"],
      viaTor,
      latencyMs: viaTor ? 412 : 138,
      summary: `Connected to Venice (${viaTor ? "via Tor" : "Direct HTTPS"}) · 18 models ready.`,
    };
  }

  async listProviderModels(route: CloudRoute): Promise<unknown> {
    await new Promise((resolve) => setTimeout(resolve, 700));
    const fw = this.state.firewallSnapshot;
    const torRunning = this.phase3Status.torState === "running";
    if (!routeAllowedInProfile(route, this.state.securityProfile)) {
      throw new Error("This provider is turned off by Allowed connections.");
    }
    if (route === "near" && fw.nearTor && !torRunning) {
      throw new Error("Tor isn't running. Start Tor in Private Cloud.");
    }
    if (route === "venice" && fw.tokenTor && this.phase3Status.vmState !== "running") {
      throw new Error("Start Cloak to load Venice models.");
    }
    if (route === "tempo") {
      if (!this.vaultWallets.some((w) => w.kind === "tempo")) {
        throw new Error("Boundless lists its models once a Tempo wallet is set up in Funds.");
      }
      if (fw.tokenTor && this.phase3Status.vmState !== "running") {
        throw new Error("Start Cloak to load the Boundless models.");
      }
    }
    if (route === "zkapi" && !this.phase3Status.zkapiReady) {
      throw new Error("zkAPI lists its models once Tor and the Sealed VM are running.");
    }
    return structuredClone(PREVIEW_PROVIDER_MODELS[route]);
  }

  listVaultWallets(): VaultWalletDto[] {
    return structuredClone(this.vaultWallets);
  }

  createLocalWallet(kind: VaultWalletKind, label: string): VaultWalletDto {
    const trimmed = label.trim();
    if (!trimmed) throw new Error("Wallet label cannot be empty.");
    const hex = Array.from({ length: 40 }, () =>
      Math.floor(Math.random() * 16).toString(16)
    ).join("");
    const wallet: VaultWalletDto = {
      id: `wal-${kind}-${Date.now()}`,
      kind,
      address: `0x${hex}`,
      label: trimmed,
      createdAt: new Date().toISOString(),
    };
    this.vaultWallets.push(wallet);
    return structuredClone(wallet);
  }

  exportCloakvault(passphrase: string, destinationPath: string): VaultExportResultDto {
    if (passphrase.length < 12) {
      throw new Error("Passphrase must be at least 12 characters.");
    }
    if (!destinationPath.trim()) {
      throw new Error("Choose where to save the backup.");
    }
    const entries = structuredClone(this.vaultWallets);
    const exportedAt = new Date().toISOString();
    this.exportedVaults.set(destinationPath.trim(), {
      passphrase,
      version: 1,
      exportedAt,
      entries,
    });
    return {
      path: destinationPath.trim(),
      entryCount: entries.length,
      sha256Prefix: "e4a91f0c82b3",
      summary: `Exported ${plural(entries.length, "encrypted wallet", "encrypted wallets")} to ${destinationPath.trim()}`,
    };
  }

  inspectCloakvault(sourcePath: string, passphrase: string): VaultInspectResultDto {
    const trimmed = sourcePath.trim();
    const saved = this.exportedVaults.get(trimmed);
    if (saved) {
      if (saved.passphrase !== passphrase) {
        throw new Error("Wrong passphrase or backup file was tampered with.");
      }
      return {
        version: saved.version,
        exportedAt: saved.exportedAt,
        entries: structuredClone(saved.entries),
      };
    }
    if (passphrase.length < 12) {
      throw new Error("Wrong passphrase or backup file was tampered with.");
    }
    return {
      version: 1,
      exportedAt: new Date().toISOString(),
      entries: [
        {
          id: "wal-imported-arc",
          kind: "arc",
          address: "0x90F8bf6A479f320ead074411a4B0e7944Ea8c9C1",
          label: "Mac Exported Arc Wallet",
          createdAt: new Date().toISOString(),
        },
      ],
    };
  }

  importCloakvault(sourcePath: string, passphrase: string): VaultImportResultDto {
    const inspected = this.inspectCloakvault(sourcePath, passphrase);
    let importedCount = 0;
    let skippedDuplicates = 0;
    for (const entry of inspected.entries) {
      const exists = this.vaultWallets.some(
        (w) => w.address.toLowerCase() === entry.address.toLowerCase() && w.kind === entry.kind
      );
      if (exists) {
        skippedDuplicates += 1;
      } else {
        this.vaultWallets.push({ ...entry, id: `wal-imp-${Date.now()}-${importedCount}` });
        importedCount += 1;
      }
    }
    return {
      importedCount,
      skippedDuplicates,
      wallets: structuredClone(this.vaultWallets),
    };
  }

  // -------------------------------------------------------------------------
  // Phase-2 Completion & Phase-3 Mock Methods (#36–#51)
  // -------------------------------------------------------------------------

  getWalletBalances(): ChainBalanceSummaryDto {
    const profile = this.state.securityProfile;
    const addrOf = (kind: VaultWalletKind): string | null =>
      this.vaultWallets.find((w) => w.kind === kind)?.address ?? null;

    if (profile === "localOnly") {
      return {
        totalFormattedUsd: "$0.00",
        totalEthText: null,
        isEthOnly: false,
        isLowBalance: false,
        exceedsBetaGuidance: false,
        chains: [],
      };
    }

    if (profile === "anonCloud") {
      return {
        totalFormattedUsd: "$0.00",
        totalEthText: "0.0085 ETH",
        isEthOnly: true,
        isLowBalance: false,
        exceedsBetaGuidance: false,
        chains: [
          {
            id: "ethereum",
            name: "Ethereum",
            assetLabel: "ETH · zkAPI",
            amountText: "0.0085 ETH",
            detailText: "0.0050 ETH private · 0.0035 ETH funding",
            hasBalance: true,
            address: addrOf("zkapi"),
          },
        ],
      };
    }

    return {
      totalFormattedUsd: "$18.40",
      totalEthText: "0.0085 ETH",
      isEthOnly: false,
      isLowBalance: false,
      exceedsBetaGuidance: false,
      chains: [
        {
          id: "arc",
          name: "Arc",
          assetLabel: "USDC",
          amountText: "$5.00",
          detailText: null,
          hasBalance: true,
          address: addrOf("arc"),
        },
        {
          id: "base",
          name: "Base",
          assetLabel: "USDC · Venice",
          amountText: "$8.40",
          detailText: "$3.40 wallet · $5.00 credit",
          hasBalance: true,
          address: addrOf("venice"),
        },
        {
          id: "tempo",
          name: "Tempo",
          assetLabel: "USDC.e · Boundless",
          amountText: "$5.00",
          detailText: "$3.00 wallet · $2.00 deposit",
          hasBalance: true,
          address: addrOf("tempo"),
        },
        {
          id: "ethereum",
          name: "Ethereum",
          assetLabel: "ETH · zkAPI",
          amountText: "0.0085 ETH",
          detailText: "0.0050 ETH private · 0.0035 ETH funding",
          hasBalance: true,
          address: addrOf("zkapi"),
        },
      ],
    };
  }

  quoteChainBridge(request: BridgeQuoteRequestDto): BridgeQuoteDto {
    if (this.state.securityProfile !== "privateCloud") {
      throw new Error(
        `Bridging to other chains is disabled under ${SECURITY_PROFILE_META[this.state.securityProfile].title}. Switch to Cloud allowed in General to enable bridging.`
      );
    }
    if (request.origin === request.destination) {
      throw new Error("Choose two different networks to bridge between.");
    }
    const amt = Number(request.amountText.trim());
    if (!Number.isFinite(amt) || amt <= 0) {
      throw new Error(`Enter a valid positive ${BRIDGE_ASSET_META[request.origin].symbol} amount.`);
    }
    if (request.customRecipient) {
      const r = request.customRecipient.trim();
      if (!/^0x[a-fA-F0-9]{40}$/.test(r)) {
        throw new Error("Enter a recipient address that starts with 0x.");
      }
    }

    const isEthIn = request.origin === "ethereumETH";
    const isEthOut = request.destination === "ethereumETH";
    const inSym =
      request.origin === "tempoUSDCe"
        ? "USDC.e"
        : isEthIn
          ? "ETH"
          : "USDC";
    const outSym =
      request.destination === "tempoUSDCe"
        ? "USDC.e"
        : isEthOut
          ? "ETH"
          : "USDC";

    const usdIn = isEthIn ? amt * 2800 : amt;
    const feeVal = Math.min(24.99, Math.max(0.05, usdIn * 0.006));
    const usdOut = Math.max(0, usdIn - feeVal);
    const outFormatted = isEthOut ? (usdOut / 2800).toFixed(5) : usdOut.toFixed(2);
    const inFormatted = isEthIn ? amt.toFixed(5) : amt.toFixed(2);

    const isArcBasePair =
      (request.origin === "arcUSDC" && request.destination === "baseUSDC") ||
      (request.origin === "baseUSDC" && request.destination === "arcUSDC");

    return {
      requestId: `rel_${Math.random().toString(16).slice(2, 10)}`,
      origin: request.origin,
      destination: request.destination,
      amountInFormatted: inFormatted,
      amountInSymbol: inSym,
      amountOutFormatted: outFormatted,
      amountOutSymbol: outSym,
      feeUsd: `$${feeVal.toFixed(2)}`,
      etaSeconds: 3,
      gaslessPermit: request.origin === "baseUSDC",
      depositAddress: "0xa5f565650890fba1824ee0f21ebbbf660a179934",
      privacyNotice:
        isEthIn || isEthOut
          ? "This bridge runs in public through Relay.link. Bridging to or from Ethereum links your wallet addresses where anyone can see. zkAPI's privacy starts once you deposit ETH into zkAPI."
          : `This bridge runs in public through Relay.link (${BRIDGE_ASSET_META[request.origin].shortLabel} to ${BRIDGE_ASSET_META[request.destination].shortLabel}). Anyone can see both wallet addresses.`,
      circleNote: isArcBasePair ? "Circle Gateway also moves USDC between Arc and Base." : null,
    };
  }

  executeChainBridge(request: BridgeExecuteRequestDto): BridgeTransferRecordDto {
    const quote = this.quoteChainBridge(request);
    const now = new Date().toISOString();
    const record: BridgeTransferRecordDto = {
      requestId: request.requestId || quote.requestId,
      origin: request.origin,
      destination: request.destination,
      amountInFormatted: quote.amountInFormatted,
      amountInSymbol: quote.amountInSymbol,
      amountOutFormatted: quote.amountOutFormatted,
      amountOutSymbol: quote.amountOutSymbol,
      feeUsd: quote.feeUsd,
      status: "submitted",
      txHash: `0x${Array.from({ length: 32 }, () => Math.floor(Math.random() * 16).toString(16)).join("")}`,
      summary: `Submitted ${quote.amountInFormatted} ${quote.amountInSymbol} → ${quote.amountOutFormatted} ${quote.amountOutSymbol} via Relay.link`,
      createdAt: now,
      updatedAt: now,
    };
    this.bridgeTransfers.unshift(record);
    return structuredClone(record);
  }

  listBridgeTransfers(): BridgeTransferRecordDto[] {
    return structuredClone(this.bridgeTransfers);
  }

  refreshBridgeTransferStatus(requestId: string): BridgeTransferRecordDto {
    const rec = this.bridgeTransfers.find((r) => r.requestId === requestId);
    if (!rec) throw new Error("Couldn't find this bridge transfer.");
    rec.status = "completed";
    rec.updatedAt = new Date().toISOString();
    rec.summary = `Completed ${rec.amountInFormatted} ${rec.amountInSymbol} → ${rec.amountOutFormatted} ${rec.amountOutSymbol}`;
    return structuredClone(rec);
  }

  listGgufCatalog(): GgufCatalogSnapshotDto {
    const snap = structuredClone(this.ggufCatalog);
    snap.activeDownloads = Array.from(this.downloadStops.keys()).sort();
    return snap;
  }

  async downloadGgufModel(modelId: string): Promise<GgufModelStatusDto> {
    const target = this.ggufCatalog.models.find((m) => m.id === modelId);
    if (!target) throw new Error("That model isn't in Cloak's list.");
    await this.runDownload(modelId, target.name, target.filename, target);
    if (target.installed) target.localPath = `${this.ggufCatalog.modelsDir}\\${target.filename}`;
    return structuredClone(target);
  }

  async downloadUnfilteredAdapter(modelId: string): Promise<UnfilteredAdapterDto> {
    const target = this.ggufCatalog.models.find((m) => m.id === modelId);
    if (!target) throw new Error("That model isn't in Cloak's list.");
    const adapter = target.unfiltered;
    if (!adapter) throw new Error(`${target.name} has no Unfiltered adapter.`);
    await this.runDownload(adapter.id, "Unfiltered adapter", "Inkling-2-Mini-Uncensored-LoRA.gguf", adapter);
    return structuredClone(adapter);
  }

  /**
   * Downloads `item` under `id` until it ends, installed, or Pause or Cancel stops it. The window
   * hears of the ending last, so what it reads next is already so.
   */
  private async runDownload(
    id: string,
    name: string,
    fileName: string,
    item: { downloadedBytes: number; totalBytes: number; installed: boolean }
  ): Promise<void> {
    if (this.downloadStops.has(id)) throw new Error(`${name} is already downloading.`);
    this.downloadStops.set(id, null);
    const emit = (phase: string, message: string) => {
      const ev: ModelDownloadProgressEvent = {
        modelId: id,
        fileName,
        downloadedBytes: item.downloadedBytes,
        totalBytes: item.totalBytes,
        percent: (item.downloadedBytes / item.totalBytes) * 100,
        phase,
        message,
      };
      this.downloadListeners.forEach((cb) => cb(ev));
    };
    try {
      emit("downloading", `Starting download of ${name}…`);
      while (item.downloadedBytes < item.totalBytes) {
        await new Promise((r) => window.setTimeout(r, 400));
        const stop = this.downloadStops.get(id);
        if (stop === "pause") {
          emit("paused", `Paused ${name}`);
          return;
        }
        if (stop === "cancel") {
          item.downloadedBytes = 0;
          emit("cancelled", `Cancelled ${name}`);
          return;
        }
        item.downloadedBytes = Math.min(item.totalBytes, item.downloadedBytes + item.totalBytes / 16);
        emit(item.downloadedBytes < item.totalBytes ? "downloading" : "verifying", `Downloading ${name}`);
      }
    } finally {
      this.downloadStops.delete(id);
    }
    item.installed = true;
    this.clearModelStop(id);
    emit("complete", `SHA-256 verified · ${name} ready to run locally`);
  }

  stopGgufDownload(modelId: string, stop: "pause" | "cancel"): boolean {
    if (!this.downloadStops.has(modelId)) return false;
    this.downloadStops.set(modelId, stop);
    return true;
  }

  deleteGgufModel(modelId: string): boolean {
    const target = this.ggufCatalog.models.find((m) => m.id === modelId);
    if (!target) return false;
    target.installed = false;
    target.downloadedBytes = 0;
    target.localPath = null;
    if (this.managedLlama.running && this.managedLlama.modelId === modelId) {
      this.stopManagedLlama();
    }
    this.clearModelStop(modelId);
    return true;
  }

  /** Forgets the stop of `modelId`, once its files are downloaded again or deleted. */
  private clearModelStop(modelId: string) {
    if (this.managedLlama.stop?.modelId === modelId) this.managedLlama.stop = null;
  }

  showGgufModel(modelId: string): void {
    if (!this.ggufCatalog.models.some((m) => m.id === modelId)) {
      throw new Error(`model '${modelId}' not found in catalog`);
    }
    this.note("model", `showed the folder of ${modelId}`);
  }

  /** The rewording model on the stand-in's PC, which has room for it on its drive. */
  getRewordingModel(): RewordingModelDto {
    const id = "small-lead-gguf-grammar";
    const needsMemoryGb = 14;
    const fits = (this.ggufCatalog.memoryGb ?? needsMemoryGb) >= needsMemoryGb;
    const { downloadedBytes, totalBytes, installed } = this.rewording;
    return {
      id,
      name: "Qwen 3.5 9B",
      state: this.downloadStops.has(id) ? "downloading" : installed ? "installed" : "notInstalled",
      totalBytes,
      downloadedBytes,
      needsMemoryGb,
      fits,
      blocked: fits ? null : "This PC can't run the model.",
      canReword: installed && fits,
    };
  }

  async downloadRewordingModel(): Promise<RewordingModelDto> {
    const { id, name, blocked } = this.getRewordingModel();
    if (blocked) throw new Error(blocked);
    await this.runDownload(id, name, "Qwen3.5-9B-Q4_K_M.gguf", this.rewording);
    return this.getRewordingModel();
  }

  /** Tidies each text after a short wait, as a stand-in for the rewording model. */
  async rewordTexts(rewordId: string, texts: string[]): Promise<RewordOutcomeDto> {
    const characters = texts.reduce((n, text) => n + [...text].length, 0);
    const outcome = await this.reword(rewordId, texts, characters);
    this.note(
      "reword",
      outcome.outcome === "reworded"
        ? `reworded ${texts.length} texts, ${characters} characters`
        : `${outcome.reason}, ${characters} characters`
    );
    return outcome;
  }

  private async reword(rewordId: string, texts: string[], characters: number): Promise<RewordOutcomeDto> {
    const stopped = (reason: RewordStopReason, title: string, detail: string): RewordOutcomeDto => ({
      outcome: "stopped",
      reason,
      title,
      detail,
    });
    if (characters > 10_000) {
      const count = characters.toLocaleString("en-US");
      const detail = `It has ${count} characters; the most is 10,000. Shorten it, then try again.`;
      return stopped("tooLong", "This message is too long.", detail);
    }
    if (texts.length === 0) return { outcome: "reworded", texts: [] };
    if (!this.getRewordingModel().canReword) return stopped("stopped", "The model stopped.", "Try again.");
    const stop = new AbortController();
    this.rewordStops.set(rewordId, stop);
    try {
      if (!(await waitUnlessStopped(900, stop.signal))) return stopped("cancelled", "Rewriting cancelled.", "");
    } finally {
      this.rewordStops.delete(rewordId);
    }
    const reworded = texts.map(standInRewrite);
    if (reworded.some((text) => text === "")) {
      return stopped("refused", "Couldn't rewrite this prompt.", "Try again.");
    }
    return { outcome: "reworded", texts: reworded };
  }

  cancelReword(rewordId: string): void {
    this.rewordStops.get(rewordId)?.abort();
  }

  /** Cloak with its window and helpers, plus Tor, the local model and the Sealed VM while each runs. */
  readMemory(): MemoryDto {
    const mib = 1024 * 1024;
    const parts: MemoryPart[] = [
      { name: "Cloak", bytes: Math.round((38 + Math.random() * 4) * mib) },
      { name: "Window and helpers", bytes: Math.round((258 + Math.random() * 20) * mib) },
    ];
    if (this.phase3Status.torState === "running") {
      parts.push({ name: "Tor", bytes: Math.round((38 + Math.random() * 6) * mib) });
    }
    if (this.managedLlama.running) {
      parts.push({ name: "Local model", bytes: Math.round((5120 + Math.random() * 160) * mib) });
    }
    if (this.phase3Status.vmState === "running") {
      parts.push({ name: "Sealed VM", bytes: 2048 * mib });
    }
    return { parts, total: parts.reduce((total, part) => total + (part.bytes ?? 0), 0) };
  }

  getManagedLlamaStatus(): ManagedLlamaStatusDto {
    return structuredClone(this.managedLlama);
  }

  startManagedLlama(modelId: string): ManagedLlamaStatusDto {
    this.managedLlama.stop = null;
    const target = this.ggufCatalog.models.find((m) => m.id === modelId);
    if (!target) throw new Error("That model isn't in Cloak's list.");
    if (!target.installed) {
      this.managedLlama.stop = {
        modelId: target.id,
        title: `${target.name} isn't installed.`,
        remedy: "Its download may not have finished. Download the model, then start again.",
        fix: "download",
      };
      throw new Error(`Download ${target.name} to start it.`);
    }
    if (this.state.unfilteredLocal && target.unfiltered && !target.unfiltered.installed) {
      throw new Error(`Download the Unfiltered adapter to start ${target.name}, or turn Unfiltered off.`);
    }
    this.managedLlama = {
      running: true,
      modelId: target.id,
      modelName: target.name,
      baseUrl: "http://127.0.0.1:8080",
      gpuBackend: this.ggufCatalog.gpuBackend,
      hasVisionMmproj: target.hasVisionMmproj,
      summary: `Running ${target.name} on http://127.0.0.1:8080 (${this.ggufCatalog.gpuBackend}${target.hasVisionMmproj ? " + Vision" : ""})`,
      stop: null,
    };
    this.setLocalServer(null, target.name);
    this.note("model", `started ${target.name}`);
    this.llamaCommand = [
      "C:\\Program Files\\Regents Cloak\\llama-runtime\\llama-server.exe",
      "--host", "127.0.0.1", "--port", "8080",
      "--model", target.localPath ?? `C:\\Users\\you\\AppData\\Local\\Regents\\Cloak\\models\\${target.id}.gguf`,
      "--alias", target.name, "--ctx-size", "8192",
      "--device", "none", "--offline", "--no-webui", "--parallel", "1", "--n-gpu-layers", "0",
    ];
    return structuredClone(this.managedLlama);
  }

  stopManagedLlama(): ManagedLlamaStatusDto {
    this.note("model", "stopped");
    this.managedLlama = {
      running: false,
      modelId: null,
      modelName: null,
      baseUrl: null,
      gpuBackend: this.ggufCatalog.gpuBackend,
      hasVisionMmproj: false,
      summary: "Local engine ready. Start a downloaded model to chat offline.",
      stop: this.managedLlama.stop,
    };
    this.credentialsStatus.activeLocalServerUrl = this.state.localServerUrl;
    return structuredClone(this.managedLlama);
  }

  getPhase3RuntimeStatus(): Phase3RuntimeStatusDto {
    return structuredClone(this.phase3Status);
  }

  startedCommands(): string[][] {
    return [this.torCommand, this.llamaCommand].filter((command) => command !== null);
  }

  /** The stand-in logs one more fetch each time the log is read while its Tor runs with cover traffic on. */
  getCoverLog(): CoverEntry[] {
    if (this.phase3Status.torState === "running" && this.state.firewallSnapshot.cover) {
      const pages = ["https://lobste.rs/", "https://arxiv.org/list/cs.CR/new", "https://text.npr.org/"];
      const count = this.coverLog.length;
      this.coverLog.push({
        id: crypto.randomUUID(),
        timestamp: new Date().toISOString().replace(/\.\d+Z$/, "Z"),
        url: pages[count % pages.length],
        ...(count % 4 === 3
          ? { bytes: 0, durationMs: 25_004, error: "timed out" }
          : { status: 200, bytes: 18_240 + count * 911, durationMs: 840 + count * 37 }),
      });
    }
    return structuredClone(this.coverLog);
  }

  clearCoverLog(which: "lastHour" | "all"): CoverEntry[] {
    const cutoff = Date.now() - 3_600_000;
    this.coverLog = which === "all" ? [] : this.coverLog.filter((entry) => Date.parse(entry.timestamp) < cutoff);
    return structuredClone(this.coverLog);
  }

  private offlineDataset(id: string) {
    const dataset = OFFLINE_STAND_IN.find((d) => d.id === id);
    const state = this.offline.get(id);
    if (!dataset || !state) throw new Error(`No offline dataset ${id}.`);
    return { dataset, state, level: (level: number) => Math.min(Math.max(level, 1), dataset.tiers.length) };
  }

  private offlineFolder(id: string): string {
    return `C:\\Users\\you\\AppData\\Local\\Regents\\Cloak\\offline-data\\${id}`;
  }

  /** Each dataset as the back end's `get_offline_data` answers, from the stand-in's state. */
  getOfflineData(): OfflineDatasetDto[] {
    return OFFLINE_STAND_IN.map((d) => {
      const { state } = this.offlineDataset(d.id);
      const upTo = (level: number) => d.files.filter(([, , min]) => min <= level);
      const missing = (level: number) => upTo(level).filter(([name]) => !state.installed.has(name));
      const bytes = (files: typeof d.files) => files.reduce((total, [, size]) => total + size, 0);
      let downloadedLevel = 0;
      while (downloadedLevel < d.tiers.length && missing(downloadedLevel + 1).length === 0) downloadedLevel++;
      return {
        id: d.id,
        name: d.name,
        subtitle: d.subtitle,
        websiteUrl: d.websiteUrl,
        sourceLabel: d.sourceLabel,
        searchable: d.searchable,
        folder: this.offlineFolder(d.id),
        tiers: d.tiers.map(([label, summary], index) => ({
          level: index + 1,
          label,
          summary,
          totalBytes: bytes(upTo(index + 1)),
          missingBytes: bytes(missing(index + 1)),
        })),
        selectedLevel: state.level ?? Math.max(downloadedLevel, 1),
        downloadedLevel,
        hasFiles: state.installed.size > 0,
        progress: state.progress && { ...state.progress },
        error: null,
      };
    });
  }

  subscribeOfflineData(cb: (datasets: OfflineDatasetDto[]) => void): UnlistenFn {
    this.offlineListeners.add(cb);
    return () => this.offlineListeners.delete(cb);
  }

  private emitOfflineData(): void {
    const datasets = this.getOfflineData();
    for (const cb of this.offlineListeners) cb(datasets);
  }

  setOfflineDataLevel(id: string, level: number): OfflineDatasetDto[] {
    const offline = this.offlineDataset(id);
    offline.state.level = offline.level(level);
    return this.getOfflineData();
  }

  /** Downloads the missing files in eight steps, 400 ms apart; finished files stay on Cancel. */
  downloadOfflineData(id: string, level: number): OfflineDatasetDto[] {
    const offline = this.offlineDataset(id);
    const { state } = offline;
    if (state.progress) return this.getOfflineData();
    const target = offline.level(level);
    state.level = target;
    const missing = offline.dataset.files.filter(([name, , min]) => min <= target && !state.installed.has(name));
    if (!missing.length) return this.getOfflineData();
    const totalBytes = missing.reduce((total, [, size]) => total + size, 0);
    state.progress = { fileName: missing[0][0], completedBytes: 0, totalBytes, completedFiles: 0, totalFiles: missing.length };
    let completedBytes = 0;
    const step = () => {
      completedBytes = Math.min(totalBytes, completedBytes + Math.ceil(totalBytes / 8));
      let finished = 0;
      let completedFiles = 0;
      for (const [name, size] of missing) {
        if (finished + size > completedBytes) break;
        finished += size;
        completedFiles++;
        state.installed.add(name);
      }
      if (completedFiles === missing.length) {
        state.progress = null;
        state.timer = undefined;
        this.note("offline-data", `${offline.dataset.name} downloaded`);
      } else {
        state.progress = { fileName: missing[completedFiles][0], completedBytes, totalBytes, completedFiles, totalFiles: missing.length };
        state.timer = window.setTimeout(step, 400);
      }
      this.emitOfflineData();
    };
    state.timer = window.setTimeout(step, 400);
    return this.getOfflineData();
  }

  cancelOfflineData(id: string): OfflineDatasetDto[] {
    const { state } = this.offlineDataset(id);
    window.clearTimeout(state.timer);
    state.timer = undefined;
    state.progress = null;
    return this.getOfflineData();
  }

  /** Deletes a dataset's files and takes its folder out of the Library, as the back end does. */
  removeOfflineData(id: string): OfflineDatasetDto[] {
    const { state } = this.offlineDataset(id);
    window.clearTimeout(state.timer);
    this.offline.set(id, { installed: new Set<string>(), progress: null });
    const folder = this.offlineFolder(id);
    this.ragFolders = this.ragFolders.filter((f) => f.path !== folder);
    return this.getOfflineData();
  }

  /** Adds a line to the stand-in's session log, as the back end's `session_log::note` does. */
  private note(part: string, message: string): void {
    const time = new Date().toLocaleTimeString([], { hour12: false });
    this.sessionLog.push(`${time} ${part} ${message}`);
  }

  readSessionLog(): string[] {
    return [...this.sessionLog];
  }

  /** Whether the stand-in's Windows starts Cloak at sign-in. */
  launchAtLogin = false;

  setLaunchAtLogin(on: boolean): boolean {
    this.launchAtLogin = on;
    return on;
  }

  startTorDaemon(): Phase3RuntimeStatusDto {
    this.note("tor", "started");
    const data = "C:\\Users\\you\\AppData\\Local\\Regents\\Cloak\\tor";
    this.torCommand = [
      "C:\\Program Files\\Regents Cloak\\tor.exe",
      "--defaults-torrc", `${data}\\torrc`, "--ignore-missing-torrc", "-f", `${data}\\torrc`,
      "--SocksPort", "127.0.0.1:9050 IsolateSOCKSAuth", "--CircuitBuildTimeout", "20", "--SocksTimeout", "30",
      "--DataDirectory", data, "--Log", "notice stdout", "--__OwningControllerProcess", "4242",
    ];
    this.phase3Status.torState = "running";
    this.phase3Status.torBootstrapPercent = 100;
    this.phase3Status.torSocksAddr = "127.0.0.1:9050";
    this.phase3Status.torSummary = "Connected to Tor.";
    this.credentialsStatus.torSocksAvailable = true;
    this.credentialsStatus.torSocksAddr = this.phase3Status.torSocksAddr;
    this.phase3Status.zkapiReady =
      this.phase3Status.torState === "running" &&
      this.phase3Status.vmState === "running";
    this.recompute();
    return structuredClone(this.phase3Status);
  }

  stopTorDaemon(): Phase3RuntimeStatusDto {
    this.note("tor", "stopped");
    this.phase3Status.torState = "stopped";
    this.phase3Status.torBootstrapPercent = 0;
    this.phase3Status.torSocksAddr = null;
    this.phase3Status.torSummary = "Tor is stopped.";
    this.credentialsStatus.torSocksAvailable = false;
    this.credentialsStatus.torSocksAddr = null;
    this.phase3Status.zkapiReady = false;
    this.recompute();
    return structuredClone(this.phase3Status);
  }

  startZkapiVm(): Phase3RuntimeStatusDto {
    if (this.phase3Status.torState !== "running") {
      this.startTorDaemon();
    }
    this.note("vm", "started the Sealed VM");
    // A new guest has none of the agent's earlier work.
    if (this.phase3Status.vmState !== "running") this.agentRan.clear();
    this.phase3Status.vmState = "running";
    this.phase3Status.vmLastCheck = { passed: true, at: new Date().toISOString() };
    this.phase3Status.vmSummary = "The Sealed VM is running.";
    this.phase3Status.zkapiReady = true;
    this.recompute();
    return structuredClone(this.phase3Status);
  }

  stopZkapiVm(): Phase3RuntimeStatusDto {
    this.note("vm", "stopped the Sealed VM");
    for (const run of this.agentStops.values()) {
      run.why ??= "cloak";
      run.stop.abort();
    }
    this.phase3Status.vmState = "stopped";
    this.phase3Status.vmSummary = "The Sealed VM is stopped.";
    this.phase3Status.zkapiReady = false;
    this.recompute();
    return structuredClone(this.phase3Status);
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

  // Parity browser stand-in methods (Projects, NEAR Traces, Clipboard Guard, Local Memory, Diagnostics, Funds)
  private effectivePrivateWords(): string {
    const active = this.state.projectProfiles.find((p) => p.id === this.state.activeProjectId);
    return [this.state.privateWords.trim(), active?.privateTerms.trim() ?? ""]
      .filter(Boolean)
      .join("\n");
  }

  upsertProjectProfile(input: ProjectProfileInputDto): AppStateSnapshot {
    const name = input.name.trim();
    if (!name) throw new Error("Project name cannot be empty.");
    const now = new Date().toISOString();
    const id = input.id?.trim() || crypto.randomUUID();
    const existing = this.state.projectProfiles.find((p) => p.id === id);
    const next: ProjectProfileDto = {
      id,
      name,
      approvedFolders: [...new Set(input.approvedFolders.map((f) => f.trim()).filter(Boolean))],
      privateTerms: input.privateTerms.trim(),
      route: input.route,
      doorModelOverride: input.doorModelOverride.trim(),
      localNotes: input.localNotes.slice(0, 1500),
      createdAt: existing?.createdAt ?? now,
      updatedAt: now,
    };
    if (existing) {
      this.state.projectProfiles = this.state.projectProfiles.map((p) => (p.id === id ? next : p));
    } else {
      this.state.projectProfiles = [...this.state.projectProfiles, next];
    }
    return this.recompute();
  }

  deleteProjectProfile(projectId: string): AppStateSnapshot {
    this.state.projectProfiles = this.state.projectProfiles.filter((p) => p.id !== projectId);
    if (this.state.activeProjectId === projectId) this.state.activeProjectId = null;
    this.apps.forEach((a) => {
      if (a.projectId === projectId) a.projectId = null;
    });
    return this.recompute();
  }

  setActiveProjectProfile(projectId: string | null): AppStateSnapshot {
    this.state.activeProjectId = projectId;
    return this.recompute();
  }

  listNearTraces(): NearTracesSnapshotDto {
    return {
      shareTraces: this.state.nearShareTraces,
      tracesDir: "C:\\Users\\Preview\\AppData\\Local\\RegentsCloak\\Traces",
      exported: [...this.exportedTraces.values()],
    };
  }

  exportNearTrace(chatId: string, _model: string, _createdMs: number, turns: NearTraceTurnInput[]): NearTracesSnapshotDto {
    const eligible = turns.filter((t) => t.sent.trim() && t.answer.trim());
    if (eligible.length === 0) throw new Error("Wait for at least one reply before exporting this chat.");
    const bytes = new TextEncoder().encode(JSON.stringify(eligible)).length + 120;
    this.exportedTraces.set(chatId, {
      chatId,
      turnCount: eligible.length,
      bytes,
      exportedAt: new Date().toISOString(),
    });
    if (!this.state.nearShareTraces) {
      this.state.nearShareTraces = true;
      this.recompute();
    }
    return this.listNearTraces();
  }

  removeNearTrace(chatId: string): NearTracesSnapshotDto {
    this.exportedTraces.delete(chatId);
    return this.listNearTraces();
  }

  setNearShareTraces(enabled: boolean, deleteFiles: boolean): NearTracesSnapshotDto {
    this.state.nearShareTraces = enabled;
    if (!enabled && deleteFiles) this.exportedTraces.clear();
    this.recompute();
    return this.listNearTraces();
  }

  scrubClipboardSecrets(): ClipboardScrubResultDto {
    return { scrubbedCount: 1 };
  }

  readLocalMemory(): LocalMemorySnapshotDto {
    return {
      userMd: this.localUserMd,
      memoryMd: this.localMemoryMd,
      userLimit: 1375,
      memoryLimit: 2200,
      hasHermesMemories: true,
      memoriesDir: "C:\\Users\\Preview\\AppData\\Local\\RegentsCloak\\memories",
      useMemory: this.state.localUseMemory,
      syncHermes: this.state.localSyncHermesMemory,
      shareMachineInfo: this.state.localShareMachineInfo,
    };
  }

  saveLocalMemory(userMd: string, memoryMd: string): LocalMemorySnapshotDto {
    this.localUserMd = userMd.slice(0, 1375);
    this.localMemoryMd = memoryMd.slice(0, 2200);
    return this.readLocalMemory();
  }

  importHermesMemory(): LocalMemorySnapshotDto {
    this.localUserMd = "Role: Windows developer testing Regents Cloak.\nPreferences: concise answers.";
    this.localMemoryMd = "Current project: Cloak Windows parity verification.";
    return this.readLocalMemory();
  }

  setLocalContextSettings(opts: { useMemory?: boolean; useAiProfile?: boolean; syncHermes?: boolean; shareMachineInfo?: boolean }): AppStateSnapshot {
    if (opts.useMemory !== undefined) this.state.localUseMemory = opts.useMemory;
    if (opts.useAiProfile !== undefined) this.state.localUseAiProfile = opts.useAiProfile;
    if (opts.syncHermes !== undefined) this.state.localSyncHermesMemory = opts.syncHermes;
    if (opts.shareMachineInfo !== undefined) this.state.localShareMachineInfo = opts.shareMachineInfo;
    return this.recompute();
  }

  checkLatestCrash(): CrashNoticeDto | null {
    return null;
  }

  generateDiagnosticReport(): DiagnosticReportDto {
    const now = new Date().toISOString();
    return {
      generatedAt: now,
      hasCrash: false,
      text: [
        "=== Regents Cloak Diagnostic Report ===",
        `Generated: ${now}`,
        "Telemetry: none (local user-initiated export)",
        "",
        "[System & App]",
        "Release: 0.6.11 (Browser Stand-in Preview)",
        `Door: ${this.state.doorPaused ? "paused" : this.state.door.state} on 127.0.0.1:${this.state.doorPort}`,
        `Security Profile: ${this.state.securityProfile}`,
        `Firewall Level: ${this.state.firewallLevel}`,
      ].join("\n"),
    };
  }

  readLicenseNotices(): string {
    return "# Regents Cloak License\n\nApache-2.0 / MIT (see LICENSE and THIRD_PARTY_NOTICES.md in the Regents Cloak bundle).";
  }

  acceptWalletTerms(): AppStateSnapshot {
    this.state.walletTermsAccepted = true;
    this.state.walletTermsAcceptedAt = new Date().toISOString();
    return this.recompute();
  }

  setAutoWithdrawBeforeExpiry(on: boolean): AppStateSnapshot {
    this.state.autoWithdrawBeforeExpiry = on;
    return this.recompute();
  }

  revealWalletPrivateKey(walletId: string): RevealedPrivateKeyDto | null {
    if (!this.state.walletTermsAccepted) throw new Error("Accept the wallet terms in Private Cloud first.");
    // Stands in for the Windows Hello prompt; a cancel shows nothing.
    if (!window.confirm("Windows Hello\n\nConfirm it's you to show this wallet's private key.")) {
      return null;
    }
    const wallet = this.vaultWallets.find((w) => w.id === walletId);
    if (!wallet) throw new Error("Wallet not found.");
    return {
      walletId: wallet.id,
      address: wallet.address,
      privateKeyHex: "0x1111111111111111111111111111111111111111111111111111111111111111",
    };
  }

  /** The stand-in zkAPI deposit: none, or held. */
  private zkapiHeld = false;

  private zkapiWallet(): ZkApiWalletStatusDto {
    if (!this.state.walletTermsAccepted) throw new Error("Accept the wallet terms in Private Cloud first.");
    if (this.phase3Status.vmState !== "running") throw new Error("Start Tor and the Sealed VM first.");
    const held = this.zkapiHeld;
    const expiryTs = Math.floor(Date.now() / 1000) + 18 * 86_400;
    const address = "0x5aAeb6053F3E94C9b9A09f33669435E7Ef1BeAed";
    const wallet: ZkApiWallet = {
      view: {
        wallet: { hasNote: held, pendingRequest: false, note: held ? { noteId: 42, expiryTs } : null },
        chain: {
          block: 21_000_000,
          time: Math.floor(Date.now() / 1000),
          paused: false,
          balanceWei: "15000000000000000",
          note: held ? { status: "active", expiryTs } : null,
        },
      },
      funding: {
        address,
        chainId: 1,
        ethBalance: "15000000000000000",
        amount: null,
        phase: held ? "active" : "ready",
        depositStage: null,
        transactionHash: null,
      },
      withdrawal: {
        ethBalance: "15000000000000000",
        privateBalance: held ? 3_100_000 : 0,
        destination: null,
        noteId: held ? 42 : null,
        phase: held ? "ready" : "no_note",
        transactionHash: null,
      },
      returning: { ethBalance: "15000000000000000", phase: "ready", destination: null, transactionHash: null },
    };
    return { wallet, state: held ? { kind: "ready" } : { kind: "none" }, stop: null };
  }

  getZkapiWalletStatus(): ZkApiWalletStatusDto {
    return this.zkapiWallet();
  }

  zkapiQuote(kind: ZkApiRoute, principalWei: string, inputMicroUsd: number | null, destination: string | null): ZkApiQuote {
    this.zkapiWallet();
    return {
      inputMicroUsd,
      id: `q-${kind}-${Date.now()}`,
      kind,
      amount: Number(BigInt(principalWei) / 1_000_000_000n),
      destination,
      noteId: kind === "withdrawal" ? 42 : null,
      principalWei,
      requiredFeeWei: "420000000000000",
      requiredTotalWei: (BigInt(principalWei) + 420_000_000_000_000n).toString(),
      shortfallWei: "0",
      expiresAt: Date.now() + 30_000,
    };
  }

  approveZkapiQuote(route: ZkApiRoute): ZkApiApproveOutcome {
    this.zkapiWallet();
    if (route === "funding") this.zkapiHeld = true;
    if (route === "withdrawal") this.zkapiHeld = false;
    return { outcome: "sent", transaction: "0x9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08" };
  }

  getVeniceCreditBalance(): VeniceCreditBalanceDto {
    const hasKey = this.credentialsStatus.hasVeniceKey;
    if (!hasKey && !this.state.walletTermsAccepted) {
      throw new Error("Accept Wallet Terms first.");
    }
    const nextEpoch = new Date(Date.now() + 11 * 3600_000 + 24 * 60_000).toISOString();
    const expiry = new Date(Date.now() + 18 * 86_400_000).toISOString();
    return {
      apiKeyUsd: hasKey ? this.veniceCreditUsd : null,
      apiKeyDiem: hasKey ? 1.2 : null,
      apiKeyBundledCredits: hasKey ? 0.5 : null,
      apiKeyCanSpend: hasKey ? true : null,
      apiKeyNextEpochBegins: hasKey ? nextEpoch : null,
      apiKeyExpiration: hasKey ? expiry : null,
      apiKeyRateLimits: hasKey
        ? [
            {
              model: "qwen3-235b",
              requestsPerMinute: 60,
              requestsPerDay: 2000,
              tokensPerMinute: 120_000,
              tokensPerDay: 2_000_000,
            },
            {
              model: "llama-3.3-70b",
              requestsPerMinute: 80,
              requestsPerDay: 4000,
              tokensPerMinute: 180_000,
              tokensPerDay: 4_000_000,
            },
          ]
        : [],
      apiKeyCheckedAt: hasKey ? new Date().toISOString() : null,
      apiKeyStop: null,
      walletCreditUsd: this.state.walletTermsAccepted ? this.veniceCreditUsd : null,
      walletCanConsume: this.state.walletTermsAccepted ? true : null,
      walletCreditStop: null,
      walletBaseUsdcMicro: this.state.walletTermsAccepted ? 12_500_000 : null,
      topUpLeastMicroUsd: this.state.walletTermsAccepted ? 5_000_000 : null,
      viaTor: this.state.firewallSnapshot.tokenTor,
    };
  }

  getVeniceOnchainHoldings(address: string): VeniceOnChainHoldingsDto {
    const clean = address.trim();
    if (!/^0x[0-9a-fA-F]{40}$/.test(clean)) {
      throw new Error("Enter a valid 0x Base address.");
    }
    return {
      address: clean,
      vvvWei: "125000000000000000000",
      svvvWei: "42500000000000000000",
      diemWei: "2750000000000000000",
      vvvFormatted: "125",
      svvvFormatted: "42.5",
      diemFormatted: "2.75",
      checkedAt: new Date().toISOString(),
      viaTor: this.state.firewallSnapshot.tokenTor,
    };
  }

  getCloudSpendSummary(timeframe: string, provider: string): CloudSpendSummaryDto {
    const now = Date.now();
    const cutoff =
      timeframe === "today"
        ? new Date(new Date().setHours(0, 0, 0, 0)).getTime()
        : timeframe === "7d"
          ? now - 7 * 86_400_000
          : timeframe === "30d"
            ? now - 30 * 86_400_000
            : 0;
    const pFilter = provider.toLowerCase();
    const list = this.state.spendSnapshot.recentReceipts.filter((r) => {
      if (new Date(r.timestamp).getTime() < cutoff) return false;
      if (pFilter && pFilter !== "all") {
        const rp = (r.provider ?? "venice").toLowerCase();
        if (!rp.includes(pFilter)) return false;
      }
      return true;
    });
    let diemCreditsMicroUsd = 0;
    let accountCreditsUsdMicroUsd = 0;
    let walletStablecoinMicroUsd = 0;
    let totalComputeMicroUsd = 0;
    let reportedCount = 0;
    let estimatedCount = 0;
    let unresolvedCount = 0;
    const byProvider = new Map<
      string,
      {
        providerId: string;
        providerName: string;
        requestCount: number;
        reportedCount: number;
        estimatedCount: number;
        unresolvedCount: number;
        diemMicroUsd: number;
        accountCreditUsdMicroUsd: number;
        walletStablecoinMicroUsd: number;
        totalComputeMicroUsd: number;
      }
    >();
    const labelFor = (id: string) =>
      id === "venice"
        ? "Venice"
        : id === "surplus"
          ? "Surplus"
          : id === "boundless"
            ? "Boundless"
            : id === "near"
              ? "NEAR AI"
              : id === "zkapi"
                ? "Anon Inference"
                : id;
    for (const r of list) {
      const pid = (r.provider ?? "venice").toLowerCase();
      const row = byProvider.get(pid) ?? {
        providerId: pid,
        providerName: labelFor(pid),
        requestCount: 0,
        reportedCount: 0,
        estimatedCount: 0,
        unresolvedCount: 0,
        diemMicroUsd: 0,
        accountCreditUsdMicroUsd: 0,
        walletStablecoinMicroUsd: 0,
        totalComputeMicroUsd: 0,
      };
      row.requestCount += 1;
      if (r.status === "ambiguous" || r.costSource === "unknown") {
        unresolvedCount += 1;
        row.unresolvedCount += 1;
      } else if (r.status === "settled") {
        if (r.costSource === "estimated") {
          estimatedCount += 1;
          row.estimatedCount += 1;
        } else {
          reportedCount += 1;
          row.reportedCount += 1;
        }
        const charge = r.actualChargeMicroUsd ?? 0;
        totalComputeMicroUsd += charge;
        row.totalComputeMicroUsd += charge;
        if (r.fundingKind === "accountCredit") {
          const diem = r.diemCreditsMicroUsd ?? 0;
          const usd = r.usdCreditsMicroUsd ?? (diem === 0 ? charge : 0);
          diemCreditsMicroUsd += diem;
          accountCreditsUsdMicroUsd += usd;
          row.diemMicroUsd += diem;
          row.accountCreditUsdMicroUsd += usd;
        } else if (pid !== "zkapi") {
          walletStablecoinMicroUsd += charge;
          row.walletStablecoinMicroUsd += charge;
        }
      }
      byProvider.set(pid, row);
    }
    return {
      timeframe,
      providerFilter: provider,
      generatedAt: new Date().toISOString(),
      totalRequests: list.length,
      reportedCount,
      estimatedCount,
      unresolvedCount,
      diemCreditsMicroUsd,
      accountCreditsUsdMicroUsd,
      walletStablecoinMicroUsd,
      totalComputeMicroUsd,
      providerBreakdowns: Array.from(byProvider.values()).map((row) => ({
        ...row,
        shareOfCompute:
          totalComputeMicroUsd > 0 ? row.totalComputeMicroUsd / totalComputeMicroUsd : 0,
      })),
    };
  }

  exportCloudSpendReport(format: "csv" | "json", timeframe: string, provider: string): CloudSpendExportResultDto {
    const summary = this.getCloudSpendSummary(timeframe, provider);
    return {
      fileName: `cloak-cloud-activity-preview.${format}`,
      entryCount: summary.totalRequests,
      format,
    };
  }

  topUpVeniceCredit(amountMicroUsd: number): VeniceTopUpOutcome {
    if (!this.state.walletTermsAccepted) throw new Error("Accept the wallet terms in Private Cloud first.");
    if (this.state.veniceUncertainTopUp) {
      return {
        outcome: "stopped",
        message: "An earlier Venice top-up is still unconfirmed. Check balances or clear the alert before trying again.",
        uncertain: true,
      };
    }
    const credited = amountMicroUsd / 1_000_000;
    this.veniceCreditUsd = Number((this.veniceCreditUsd + credited).toFixed(2));
    return { outcome: "added", credited, balance: this.veniceCreditUsd };
  }

  clearVeniceUncertainTopUp(): AppStateSnapshot {
    this.state = { ...this.state, veniceUncertainTopUp: null };
    return structuredClone(this.state);
  }

  withdrawBoundlessChannel(): BoundlessWithdrawReceipt {
    if (!this.state.walletTermsAccepted) throw new Error("Accept the wallet terms in Private Cloud first.");
    return { step: "requested", transaction: `0x${"b".repeat(64)}` };
  }

  sendArcUsdc(to: string, amountMicroUsd: number): ArcTransferReceipt {
    if (!this.state.walletTermsAccepted) throw new Error("Accept the wallet terms in Private Cloud first.");
    return {
      txHash: `0x${"a".repeat(64)}`,
      blockNumber: 1_234_567,
      from: `0x${"1".repeat(40)}`,
      to: to.trim(),
      amount: String(amountMicroUsd),
    };
  }

  circleGatewayDeposit(amountMicroUsd: number): CircleGatewayDepositReceipt {
    if (!this.state.walletTermsAccepted) throw new Error("Accept the wallet terms in Private Cloud first.");
    return { depositTxHash: `0x${"c".repeat(64)}`, sourceDomain: 26, amount: String(amountMicroUsd) };
  }

  circleGatewayEstimate(): GatewayBridgeQuote {
    return {
      baseFeeUSDC: "0.01",
      forwardingFeeUSDC: "0.02",
      totalFeeUSDC: "0.03",
      totalFeeMicros: 30_000,
      maxBlockHeight: "99999999",
      maxFeeMicros: 250_000,
    };
  }

  circleGatewayTransfer(recipient: string, amountMicroUsd: number): CircleGatewayTransferReceipt {
    if (!this.state.walletTermsAccepted) throw new Error("Accept the wallet terms in Private Cloud first.");
    const transferId = `4f6a2c1e-preview-${Date.now()}`;
    this.arcBridges.gatewayTransfers = [
      {
        transferId,
        recipient: recipient.trim(),
        amountMicroUnits: amountMicroUsd,
        feeUsdc: "0.03",
        status: "forwarding",
        mintTxHash: null,
        createdAt: new Date().toISOString(),
      },
      ...this.arcBridges.gatewayTransfers,
    ].slice(0, 10);
    return {
      transferId,
      attestation: null,
      operatorSignature: null,
      totalFeeUSDC: "0.03",
      mintTxHash: null,
      sourceDomain: 26,
      destinationDomain: 6,
      amount: String(amountMicroUsd),
    };
  }

  circleGatewayStatus(transferId: string): CircleGatewayStatus {
    const id = transferId.trim();
    const mintTxHash = `0x${"d".repeat(64)}`;
    this.arcBridges.gatewayTransfers = this.arcBridges.gatewayTransfers.map((t) =>
      t.transferId === id ? { ...t, status: "complete", mintTxHash } : t
    );
    return { transferId: id, status: "complete", mintTxHash, hasAttestation: true };
  }

  listArcBridges(): ArcBridges {
    if (!this.state.walletTermsAccepted) throw new Error("Accept the wallet terms in Private Cloud first.");
    return structuredClone(this.arcBridges);
  }

  private keepCctpBurn(burnTxHash: string, recipient: string, amountMicroUnits: number) {
    this.arcBridges.cctpBurns = [
      { burnTxHash, recipient, amountMicroUnits, createdAt: new Date().toISOString(), ready: false },
      ...this.arcBridges.cctpBurns.filter((b) => b.burnTxHash.toLowerCase() !== burnTxHash.toLowerCase()),
    ].slice(0, 10);
  }

  circleCctpBurn(recipient: string, amountMicroUsd: number): CircleCctpBurnReceipt {
    if (!this.state.walletTermsAccepted) throw new Error("Accept the wallet terms in Private Cloud first.");
    if (amountMicroUsd <= 0) throw new Error("Bridge amount must be greater than $0.00.");
    const burnTxHash = `0x${Date.now().toString(16).padStart(64, "e")}`;
    this.keepCctpBurn(burnTxHash, recipient.trim().toLowerCase(), amountMicroUsd);
    return {
      burnTxHash,
      sourceDomain: 26,
      destinationDomain: 6,
      recipient: recipient.trim().toLowerCase(),
      amount: String(amountMicroUsd),
      confirmed: true,
    };
  }

  /** The stand-in Circle finishes every burn at once. */
  checkCctpBurn(burnTxHash: string): CctpBurnCheck {
    const hash = burnTxHash.trim();
    if (!/^0x[0-9a-fA-F]{64}$/.test(hash)) throw new Error("That transaction does not read. Check it, then try again.");
    if (!this.arcBridges.cctpBurns.some((b) => b.burnTxHash.toLowerCase() === hash.toLowerCase())) {
      this.keepCctpBurn(hash, `0x${"1".repeat(40)}`, 0);
    }
    this.arcBridges.cctpBurns = this.arcBridges.cctpBurns.map((b) =>
      b.burnTxHash.toLowerCase() === hash.toLowerCase() ? { ...b, ready: true } : b
    );
    return { status: "complete", ready: true, alreadyMinted: false };
  }

  /** Reads the burn with the stand-in Circle, which has finished every burn, then mints. */
  circleCctpMint(burnTxHash: string, _gasWallet?: CctpMintGasWallet): CircleCctpMintReceipt {
    const hash = burnTxHash.trim().toLowerCase();
    this.checkCctpBurn(hash);
    this.clearCctpBurn(hash);
    return { mintTxHash: `0x${"f".repeat(64)}`, destinationDomain: 6, alreadyMinted: false };
  }

  clearCctpBurn(burnTxHash: string): void {
    const hash = burnTxHash.trim().toLowerCase();
    this.arcBridges.cctpBurns = this.arcBridges.cctpBurns.filter((b) => b.burnTxHash.toLowerCase() !== hash);
  }

  /** Two words for each second of 16 kHz PCM, so a longer recording reads as more words. */
  async transcribeVoiceWav(wavBytes: Uint8Array): Promise<string> {
    await new Promise((r) => setTimeout(r, 350));
    const words = "Dictated on this PC while you speak, and each new word is shown in the message box.".split(" ");
    const count = Math.floor(((wavBytes.length - 44) / 32_000) * 2);
    if (count <= 0) throw new Error("Windows Speech found no words in this recording.");
    return Array.from({ length: count }, (_, i) => words[i % words.length]).join(" ");
  }

  listVoiceNotes(): VoiceNoteDto[] {
    return structuredClone(this.voiceNotes);
  }

  saveVoiceTranscript(input: VoiceNoteInputDto): VoiceNoteDto {
    const title = input.title.trim();
    if (!title || [...title].length > 256) {
      throw new Error("Give the voice note a title under 256 characters.");
    }
    if (!Number.isFinite(input.durationSeconds) || input.durationSeconds < 0) {
      throw new Error("The recording length is unreadable.");
    }
    if (!input.transcript.trim() || new TextEncoder().encode(input.transcript).length > 128_000) {
      throw new Error("The transcript is empty or over 128 KB.");
    }
    const note: VoiceNoteDto = {
      ...input,
      title,
      created: new Date().toISOString(),
      localSummary: null,
      actionItems: [],
      modelUsed: null,
    };
    this.voiceNotes.unshift(note);
    return structuredClone(note);
  }

  /** Answers from the model Chat's Local AI would use, as the Windows app does. */
  async summarizeVoiceNote(id: string): Promise<VoiceNoteDto> {
    const model =
      this.state.localServerUrl !== null
        ? this.state.defaultModel
        : this.managedLlama.running
          ? this.managedLlama.modelName
          : null;
    if (!model) {
      throw new Error("Download a local model in Local Models to summarize offline.");
    }
    await new Promise((r) => setTimeout(r, 900));
    const note = this.voiceNotes.find((n) => n.id === id);
    if (!note) throw new Error("This voice note is unavailable.");
    // A stand-in answer: the opening sentences as the summary, the rest as action items.
    const sentences = note.transcript.split(/(?<=[.!?])\s+/).filter(Boolean);
    note.localSummary = sentences.slice(0, 2).join(" ");
    note.actionItems = sentences.slice(2, 5);
    note.modelUsed = model;
    return structuredClone(note);
  }

  deleteVoiceNote(id: string): void {
    this.voiceNotes = this.voiceNotes.filter((n) => n.id !== id);
  }

  getRegentsAccountState(): RegentsAccountStatusDto {
    const allowed = this.state.securityProfile === "privateCloud";
    if (!allowed) {
      this.regentsPending = null;
    }
    const notice = allowed
      ? null
      : this.regentsConnected
        ? "Regents Account paused under this Security Profile (zero background requests)."
        : this.state.securityProfile === "localOnly"
          ? "Local PC only blocks Regents Account (Privy). Switch Allowed connections to Cloud allowed to link your account."
          : "zkAPI only blocks Regents Account (Privy). Switch Allowed connections to Cloud allowed to link your account.";
    return {
      connected: this.regentsConnected !== null,
      suspendedByProfile: this.regentsConnected !== null && !allowed,
      allowedInCurrentProfile: allowed,
      profileNotice: notice,
      deviceId: this.regentsDeviceId,
      account: this.regentsConnected ? structuredClone(this.regentsConnected) : null,
      sessionExpiresAtUnix: this.regentsSessionExpiresAt,
    };
  }

  startRegentsDeviceLink(): PendingDeviceLinkDto {
    if (this.state.securityProfile !== "privateCloud") {
      throw new Error("Switch Allowed connections to Cloud allowed to connect a Regents Account.");
    }
    const nowSec = Math.floor(Date.now() / 1000);
    const shortCode = `RGT-${String(Math.floor(1000 + Math.random() * 9000))}`;
    const linkId = `lnk_demo_${Date.now().toString(36)}`;
    this.regentsPollCount = 0;
    this.regentsPending = {
      linkId,
      shortCode,
      qrUrl: `https://regents.sh/link?id=${linkId}&c=${shortCode}`,
      pollIntervalSeconds: 2,
      expiresAtUnix: nowSec + 300,
      requestedScopes: ["identity:read", "devices:pair", "wallets:read"],
    };
    return structuredClone(this.regentsPending);
  }

  pollRegentsDeviceLink(): RegentsAccountPollResultDto {
    if (this.state.securityProfile !== "privateCloud") {
      this.regentsPending = null;
      throw new Error("Switch Allowed connections to Cloud allowed to connect a Regents Account.");
    }
    if (!this.regentsPending) {
      throw new Error("No active Regents device link challenge. Start a new QR code.");
    }
    this.regentsPollCount += 1;
    if (this.regentsPollCount < 2) {
      return {
        poll: { state: "pending", expiresAtUnix: this.regentsPending.expiresAtUnix },
        status: this.getRegentsAccountState(),
      };
    }
    const nowSec = Math.floor(Date.now() / 1000);
    this.regentsDeviceId = "dev_desktop_preview_01";
    this.regentsSessionExpiresAt = nowSec + 30 * 86_400;
    this.regentsConnected = {
      privyUserId: "did:privy:preview001",
      handle: "builder.regents",
      displayName: "Regents Builder",
      linkedWallets: [
        {
          chainType: "ethereum",
          address: "0x71C7656EC7ab88b098defB751B7401B5f6d8976F",
          walletClientType: "privy",
          readOnly: true,
        },
      ],
      linkedDevices: [
        {
          deviceId: "dev_ios_preview_01",
          platform: "ios",
          label: "Regents iOS",
          boxPubKeyB64Url: "preview_x25519_key",
          lastSeenAtUnix: nowSec - 90,
        },
      ],
    };
    this.regentsPending = null;
    return {
      poll: {
        state: "approved",
        deviceId: this.regentsDeviceId,
        account: structuredClone(this.regentsConnected),
      },
      status: this.getRegentsAccountState(),
    };
  }

  cancelRegentsDeviceLink(): void {
    this.regentsPending = null;
  }

  refreshRegentsAccount(): RegentsAccountStatusDto {
    if (this.state.securityProfile !== "privateCloud") {
      throw new Error("Regents Account is paused under this Security Profile.");
    }
    return this.getRegentsAccountState();
  }

  disconnectRegentsAccount(): RegentsAccountStatusDto {
    this.regentsPending = null;
    this.regentsConnected = null;
    this.regentsDeviceId = null;
    this.regentsSessionExpiresAt = null;
    return this.getRegentsAccountState();
  }

  getPhoneCompanionStatus(): PhoneCompanionStatusDto {
    return structuredClone(this.phoneCompanion);
  }

  createPhonePairingInvite(tailscaleOrigin?: string | null): PhonePairingInviteDto {
    const cleanTs = tailscaleOrigin?.trim() || null;
    if (cleanTs) {
      let parsed: URL;
      try {
        parsed = new URL(cleanTs);
      } catch {
        throw new Error("Tailscale address must be an HTTPS *.ts.net URL (or leave blank for LAN-only pairing).");
      }
      if (parsed.protocol !== "https:" || !parsed.hostname.endsWith(".ts.net")) {
        throw new Error("Tailscale address must be an HTTPS *.ts.net URL (or leave blank for LAN-only pairing).");
      }
    }
    this.phoneCompanion.savedTailscaleOrigin = cleanTs ? cleanTs.replace(/\/+$/, "") : null;
    this.phoneCompanion.inviting = true;
    const invite = "preview_cloak_invite_token_v2_32bytes";
    const params = new URLSearchParams({
      v: "2",
      invite,
    });
    if (this.phoneCompanion.detectedLanOrigin) {
      params.set("lan", this.phoneCompanion.detectedLanOrigin);
    }
    if (this.phoneCompanion.savedTailscaleOrigin) {
      params.set("server", this.phoneCompanion.savedTailscaleOrigin);
    }
    params.set("name", this.phoneCompanion.deviceName);
    params.set("fp", this.phoneCompanion.fingerprint);
    return {
      url: `regentsmobile://cloak-pair?${params.toString()}`,
      invite,
      lanOrigin: this.phoneCompanion.detectedLanOrigin,
      tailscaleOrigin: this.phoneCompanion.savedTailscaleOrigin,
      fingerprint: this.phoneCompanion.fingerprint,
      expiresAt: new Date(Date.now() + 5 * 60_000).toISOString(),
    };
  }

  approvePhonePairing(requestId: string): PhoneCompanionStatusDto {
    this.phoneCompanion.pairedDeviceName = this.phoneCompanion.pendingDeviceName ?? "Sean's iPhone";
    this.phoneCompanion.pendingDeviceName = null;
    this.phoneCompanion.requestId = requestId;
    this.phoneCompanion.inviting = false;
    return this.getPhoneCompanionStatus();
  }

  revokePhonePairing(): PhoneCompanionStatusDto {
    this.phoneCompanion.pairedDeviceName = null;
    this.phoneCompanion.pendingDeviceName = null;
    this.phoneCompanion.requestId = null;
    this.phoneCompanion.inviting = false;
    this.phoneCompanion.hasGuardianBundle = false;
    this.phoneCompanion.inbox = [];
    this.phoneCompanion.approvals = [];
    this.phoneCompanion.outboxCount = 0;
    return this.getPhoneCompanionStatus();
  }

  stagePhoneGuardianVault(passphrase: string): PhoneCompanionStatusDto {
    if (passphrase.trim().length < 12) {
      throw new Error("Use a recovery passphrase of at least 12 characters.");
    }
    this.phoneCompanion.hasGuardianBundle = true;
    return this.getPhoneCompanionStatus();
  }

  clearPhoneGuardianVault(): PhoneCompanionStatusDto {
    this.phoneCompanion.hasGuardianBundle = false;
    return this.getPhoneCompanionStatus();
  }

  cancelPhoneApproval(approvalId: string): PhoneCompanionStatusDto {
    this.phoneCompanion.approvals = this.phoneCompanion.approvals.map((a) =>
      a.id === approvalId ? { ...a, status: "cancelled" } : a
    );
    return this.getPhoneCompanionStatus();
  }

  ackPhoneTransfer(transferId: string): PhoneCompanionStatusDto {
    this.phoneCompanion.inbox = this.phoneCompanion.inbox.filter((t) => t.id !== transferId);
    return this.getPhoneCompanionStatus();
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

  getNeuralPiiStatus: (): Promise<NeuralPiiStatusSnapshot> =>
    isTauriRuntime()
      ? invoke("get_neural_pii_status")
      : Promise.resolve(mock.getNeuralPiiStatus()),

  downloadNeuralPiiModel: (): Promise<NeuralPiiStatusSnapshot> =>
    isTauriRuntime()
      ? invoke("download_neural_pii_model")
      : Promise.resolve().then(() => mock.downloadNeuralPiiModel()),

  removeNeuralPiiModel: (): Promise<NeuralPiiStatusSnapshot> =>
    isTauriRuntime()
      ? invoke("remove_neural_pii_model")
      : Promise.resolve().then(() => mock.removeNeuralPiiModel()),

  updateSpendPolicy: (patch: SpendPolicyPatch): Promise<AppStateSnapshot> =>
    isTauriRuntime()
      ? invoke("update_spend_policy", { patch })
      : Promise.resolve(mock.updateSpendPolicy(patch)),

  setDoorPaused: (paused: boolean): Promise<AppStateSnapshot> =>
    isTauriRuntime()
      ? invoke("set_door_paused", { paused })
      : Promise.resolve(mock.setDoorPaused(paused)),

  setLocalVoiceAutoSpeak: (enabled: boolean): Promise<AppStateSnapshot> =>
    isTauriRuntime()
      ? invoke("set_local_voice_auto_speak", { enabled })
      : Promise.resolve(mock.setLocalVoiceAutoSpeak(enabled)),

  setLocalUseDownloadedVoice: (enabled: boolean): Promise<AppStateSnapshot> =>
    isTauriRuntime()
      ? invoke("set_local_use_downloaded_voice", { enabled })
      : Promise.resolve(mock.setLocalUseDownloadedVoice(enabled)),

  getOfflineVoiceStatus: (): Promise<OfflineVoiceStatusDto> =>
    isTauriRuntime()
      ? invoke("get_offline_voice_status")
      : Promise.resolve(mock.getOfflineVoiceStatus()),

  downloadOfflineVoice: (): Promise<OfflineVoiceStatusDto> =>
    isTauriRuntime()
      ? invoke("download_offline_voice")
      : Promise.resolve().then(() => mock.downloadOfflineVoice()),

  pauseOfflineVoiceDownload: (): Promise<OfflineVoiceStatusDto> =>
    isTauriRuntime()
      ? invoke("pause_offline_voice_download")
      : Promise.resolve({
          state: "paused",
          downloadedBytes: 120_000_000,
          totalBytes: 398_653_248,
          currentFile: null,
          error: null,
          modelId: "supertonic-3",
          revision: "3cadd1ee6394adea1bd021217a0e650ede09a323",
          voiceName: "F1",
          loaded: false,
        }),

  cancelOfflineVoiceDownload: (): Promise<OfflineVoiceStatusDto> =>
    isTauriRuntime()
      ? invoke("cancel_offline_voice_download")
      : Promise.resolve({
          state: "notDownloaded",
          downloadedBytes: 0,
          totalBytes: 398_653_248,
          currentFile: null,
          error: null,
          modelId: "supertonic-3",
          revision: "3cadd1ee6394adea1bd021217a0e650ede09a323",
          voiceName: "F1",
          loaded: false,
        }),

  removeOfflineVoice: (): Promise<OfflineVoiceStatusDto> =>
    isTauriRuntime()
      ? invoke("remove_offline_voice")
      : Promise.resolve().then(() => mock.removeOfflineVoice()),

  onVoiceDownloadProgress: async (
    cb: (status: OfflineVoiceStatusDto) => void
  ): Promise<UnlistenFn> => {
    if (!isTauriRuntime()) return () => {};
    return listen<OfflineVoiceStatusDto>(EVENT_VOICE_DOWNLOAD_PROGRESS, (e) => cb(e.payload));
  },

  setResponseEffort: (effort: ResponseEffort): Promise<AppStateSnapshot> =>
    isTauriRuntime()
      ? invoke("set_response_effort", { effort })
      : Promise.resolve(mock.setResponseEffort(effort)),

  /** Makes `shortcut` ("Ctrl+Shift+K") the Quick Bar's shortcut, or clears it with null. */
  setQuickBarShortcut: (shortcut: string | null): Promise<AppStateSnapshot> =>
    isTauriRuntime()
      ? invoke("set_quick_bar_shortcut", { shortcut })
      : Promise.resolve(mock.setQuickBarShortcut(shortcut)),

  /** Turns the daily update check on or off; turned on, it looks at once. */
  setCheckUpdatesAutomatically: (on: boolean): Promise<AppStateSnapshot> =>
    isTauriRuntime()
      ? invoke("set_check_updates_automatically", { on })
      : Promise.resolve(mock.setCheckUpdatesAutomatically(on)),

  setUnfilteredLocal: (on: boolean): Promise<AppStateSnapshot> =>
    isTauriRuntime()
      ? invoke("set_unfiltered_local", { on })
      : Promise.resolve(mock.setUnfilteredLocal(on)),

  setFreeMemory: (freeMemory: FreeMemory): Promise<AppStateSnapshot> =>
    isTauriRuntime()
      ? invoke("set_free_memory", { freeMemory })
      : Promise.resolve(mock.setFreeMemory(freeMemory)),

  /** Moves the door for connected apps to another port on 127.0.0.1. */
  setDoorPort: (port: number): Promise<AppStateSnapshot> =>
    isTauriRuntime()
      ? invoke("set_door_port", { port })
      : Promise.resolve().then(() => mock.setDoorPort(port)),

  /** Turns the door again after it couldn't open; its new state arrives as a state change. */
  openDoorAgain: (): Promise<void> =>
    isTauriRuntime() ? invoke("open_door_again") : Promise.resolve(),

  /** Clears finished receipts; spending totals and limits stay. */
  clearSpendReceipts: (): Promise<AppStateSnapshot> =>
    isTauriRuntime()
      ? invoke("clear_spend_receipts")
      : Promise.resolve(mock.clearSpendReceipts()),

  /** Shows the kept copy of an unreadable spending ledger in File Explorer. */
  revealLedgerBackup: (): Promise<void> =>
    isTauriRuntime() ? invoke("reveal_ledger_backup") : Promise.resolve(),

  /** Starts a new, empty spending ledger after a quarantine; the backup stays. */
  resetSpendLedger: (): Promise<AppStateSnapshot> =>
    isTauriRuntime()
      ? invoke("reset_spend_ledger")
      : Promise.resolve(mock.resetSpendLedger()),

  /** Saves the model every connected app is given when its own rules name none. */
  setDoorModel: (model: string): Promise<AppStateSnapshot> =>
    isTauriRuntime()
      ? invoke("set_door_model", { model })
      : Promise.resolve(mock.setDoorModel(model)),

  /** Lists Venice's Anonymous models beside its Private and TEE ones, or stops listing them. */
  setVeniceAllTiers: (on: boolean): Promise<AppStateSnapshot> =>
    isTauriRuntime()
      ? invoke("set_venice_all_tiers", { on })
      : Promise.resolve(mock.setVeniceAllTiers(on)),

  /** Sets how new Venice chats are paid; a chat already begun keeps its own choice. */
  setVenicePays: (pays: VenicePays): Promise<AppStateSnapshot> =>
    isTauriRuntime()
      ? invoke("set_venice_pays", { pays })
      : Promise.resolve(mock.setVenicePays(pays)),

  /** Sets how long a passed NEAR hardware check is used again. */
  setProofFreshness: (freshness: ProofFreshness): Promise<AppStateSnapshot> =>
    isTauriRuntime()
      ? invoke("set_proof_freshness", { freshness })
      : Promise.resolve(mock.setProofFreshness(freshness)),

  /** Puts every setting back to its default and forgets the approved folders. */
  restoreDefaults: (): Promise<AppStateSnapshot> =>
    isTauriRuntime()
      ? invoke("restore_defaults")
      : Promise.resolve(mock.restoreDefaults()),

  /** Records that the welcome tour has been shown. */
  markWelcomed: (): Promise<AppStateSnapshot> =>
    isTauriRuntime() ? invoke("mark_welcomed") : Promise.resolve(mock.markWelcomed()),

  /** Records that the 3-step Coding-Agent Protection Quickstart has been completed. */
  markCodingAgentQuickstartCompleted: (): Promise<AppStateSnapshot> =>
    isTauriRuntime()
      ? invoke("mark_coding_agent_quickstart_completed")
      : Promise.resolve(mock.markCodingAgentQuickstartCompleted()),

  /** The text read by Windows' own voice, as WAV bytes. */
  synthesizeSpeech: (text: string): Promise<ArrayBuffer> =>
    isTauriRuntime()
      ? invoke("synthesize_speech", { text })
      : mock.synthesizeSpeech(text),

  setDefaultRoute: (route: DoorRoute, smartAutoFailover?: boolean): Promise<AppStateSnapshot> =>
    isTauriRuntime()
      ? invoke("set_default_route", { route, smartAutoFailover })
      : Promise.resolve(mock.setDefaultRoute(route, smartAutoFailover)),

  /** Saves the model picked in Chat for one cloud provider, so new chats start on it. */
  setChatModel: (route: CloudRoute, model: string): Promise<AppStateSnapshot> =>
    isTauriRuntime()
      ? invoke("set_chat_model", { route, model })
      : Promise.resolve(mock.setChatModel(route, model)),

  /** Each Smart Private Cloud preset's cloud provider for Chat, in the order Coding, Reasoning, Quick. */
  smartPrivateSuggestions: (): Promise<SmartPrivateSuggestionDto[]> =>
    isTauriRuntime()
      ? invoke("smart_private_suggestions")
      : Promise.resolve(mock.smartPrivateSuggestions()),

  /** Saves the preset picked in Chat; connected apps fail over in its order, which the stand-in does not run. */
  setSmartPrivatePreset: (preset: SmartPrivatePreset): Promise<void> =>
    isTauriRuntime() ? invoke("set_smart_private_preset", { preset }) : Promise.resolve(),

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

  setAppPinned: (appId: string, pinned: boolean): Promise<void> =>
    isTauriRuntime()
      ? invoke("set_app_pinned", { appId, pinned })
      : Promise.resolve(mock.setAppPinned(appId, pinned)),

  setAppPaused: (appId: string, paused: boolean): Promise<void> =>
    isTauriRuntime()
      ? invoke("set_app_paused", { appId, paused })
      : Promise.resolve(mock.setAppPaused(appId, paused)),

  /** The apps pinned to the tray, each with its private cloud as the tray menu shows it. */
  getPinnedApps: (): Promise<PinnedAppDto[]> =>
    isTauriRuntime() ? invoke("get_pinned_apps") : Promise.resolve(mock.getPinnedApps()),

  /** Turns a pinned app's private cloud on or off; a provider also becomes its route. */
  setPinnedAppCloud: (appId: string, cloud: boolean, provider: DoorRoute | null): Promise<void> =>
    isTauriRuntime()
      ? invoke("set_pinned_app_cloud", { appId, cloud, provider })
      : Promise.resolve(mock.setPinnedAppCloud(appId, cloud, provider)),

  setAppRules: (appId: string, rules: AppRulesDto): Promise<void> =>
    isTauriRuntime()
      ? invoke("set_app_rules", { appId, rules })
      : Promise.resolve(mock.setAppRules(appId, rules)),

  listRecentActivity: (): Promise<ActivityEntryDto[]> =>
    isTauriRuntime()
      ? invoke("list_recent_activity")
      : Promise.resolve(mock.listRecentActivity()),

  scrubPreview: (text: string, maskEntities: boolean): Promise<ScrubPreviewResult> =>
    isTauriRuntime()
      ? invoke("scrub_preview", { text, maskEntities })
      : Promise.resolve(mock.scrubPreview(text, maskEntities)),

  /**
   * The clipboard's text, or null when it holds none or cannot be read, as the
   * Mac's `NSPasteboard.string(forType:)` answers. The app reads it through the
   * clipboard plugin, which reports an empty clipboard as an error; a browser
   * may refuse the stand-in the clipboard, which reads as no text too.
   */
  readClipboardText: (): Promise<string | null> =>
    (isTauriRuntime()
      ? invoke<string>("plugin:clipboard-manager|read_text")
      : navigator.clipboard.readText()
    ).catch(() => null),

  /** Answers one turn, handing `onReply` each piece of reply text as it is written. */
  sendChatTurn: (request: ChatTurnRequest, onReply: (piece: string) => void): Promise<ChatTurnResponse> => {
    if (!isTauriRuntime()) return mock.sendChatTurn(request, onReply);
    const pieces = new Channel<string>();
    pieces.onmessage = onReply;
    return invoke("send_chat_turn", { request, onReply: pieces });
  },

  /** The exact request a cloud turn would send, worked out on this PC with nothing sent. */
  reviewChatTurn: (request: ChatTurnRequest): Promise<ChatTurnReview> =>
    isTauriRuntime()
      ? invoke("review_chat_turn", { request })
      : Promise.resolve().then(() => mock.reviewChatTurn(request)),

  /** The text of a file attached to a Chat message, read on this PC. */
  readChatAttachment: (path: string): Promise<ChatAttachment> =>
    isTauriRuntime() ? invoke("read_chat_attachment", { path }) : mock.readChatAttachment(path),

  /** Stops a turn while it is being answered; one that has ended is left as it is. */
  stopChatTurn: (turnId: string): Promise<void> =>
    isTauriRuntime()
      ? invoke("stop_chat_turn", { turnId })
      : Promise.resolve(mock.stopChatTurn(turnId)),

  /**
   * Runs a task in the Sealed VM, handing `onUpdate` each tool the agent starts using and the task
   * as the door reworded it; how it ended comes back.
   */
  startAgentTask: (request: AgentTaskRequest, onUpdate: (update: AgentTaskUpdate) => void): Promise<AgentTaskEnd> => {
    if (!isTauriRuntime()) return mock.startAgentTask(request, onUpdate);
    const updates = new Channel<AgentTaskUpdate>();
    updates.onmessage = onUpdate;
    return invoke("start_agent_task", { request, onUpdate: updates });
  },

  /** Ends the task under way in the chat, and everything it started. */
  stopAgentTask: (chatId: string): Promise<void> =>
    isTauriRuntime()
      ? invoke("stop_agent_task", { chatId })
      : Promise.resolve(mock.stopAgentTask(chatId)),

  /** The chats that ran a task since the Sealed VM last started; only theirs remember the earlier tasks. */
  ranAgentChats: (): Promise<string[]> =>
    isTauriRuntime() ? invoke("ran_agent_chats") : Promise.resolve(mock.ranAgentChats()),

  /** Saves a receipt where the person picks; the start of its digest, or null when cancelled. */
  exportChatReceipt: (
    request: SentRequest,
    signature: NearSignature | null,
    restoredCount?: number | null,
  ): Promise<string | null> =>
    invoke("export_chat_receipt", {
      request,
      signature,
      restoredCount: restoredCount ?? null,
    }),

  readChats: (): Promise<SavedChats> =>
    isTauriRuntime() ? invoke("read_chats") : Promise.resolve(mock.readChats()),

  createChat: (id: string, created: number, continuedFrom: ChatLink | null): Promise<boolean> =>
    isTauriRuntime()
      ? invoke("create_chat", { id, created, continuedFrom })
      : Promise.resolve(mock.createChat(id, created, structuredClone(continuedFrom))),

  deleteChat: (id: string, turnIds?: string[]): Promise<void> =>
    isTauriRuntime()
      ? invoke("delete_chat", { id, turnIds: turnIds ?? null })
      : Promise.resolve(mock.deleteChat(id)),

  setChatSaving: (saving: boolean, turnIds?: string[]): Promise<void> =>
    isTauriRuntime()
      ? invoke("set_chat_saving", { saving, turnIds: turnIds ?? null })
      : Promise.resolve(mock.setChatSaving(saving)),

  prepareForUpdate: (): Promise<void> =>
    isTauriRuntime() ? invoke("prepare_for_update") : Promise.resolve(),

  saveChatMessage: (chat: string, message: ChatMessage): Promise<void> =>
    isTauriRuntime()
      ? invoke("save_chat_message", { chat, message })
      : Promise.resolve(mock.saveChatMessage(chat, message)),

  toggleQuickBar: (): Promise<void> =>
    isTauriRuntime() ? invoke("toggle_quick_bar") : Promise.resolve(),

  toggleCommandWheel: (): Promise<void> =>
    isTauriRuntime() ? invoke("toggle_command_wheel") : Promise.resolve(),

  /** Opens `text` in a new Chat conversation's message box in the main window. */
  openChatWithDraft: (text: string): Promise<void> =>
    isTauriRuntime()
      ? invoke("open_chat_with_draft", { text })
      : Promise.resolve(mock.openChatWithDraft(text)),

  /** Shows the main window on one of the tray's screens. The stand-in has no other window. */
  openMainWindow: (screen: TrayScreen): Promise<void> =>
    isTauriRuntime() ? invoke("open_main_window", { screen }) : Promise.resolve(),

  /** Opens a new chat on `route` in the main window. The stand-in has no other window. */
  openNewChat: (route: DoorRoute): Promise<void> =>
    isTauriRuntime() ? invoke("open_new_chat", { route }) : Promise.resolve(),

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

  // -------------------------------------------------------------------------
  // Phase-2 IPC Commands (19–35 in docs/windows-plan.md Section 4)
  // -------------------------------------------------------------------------

  discoverLocalServers: (): Promise<DiscoveredLocalServerDto[]> =>
    isTauriRuntime()
      ? invoke("discover_local_servers")
      : Promise.resolve(mock.discoverLocalServers()),

  setLocalServer: (
    baseUrl: string | null,
    model?: string
  ): Promise<AppStateSnapshot> =>
    isTauriRuntime()
      ? invoke("set_local_server", { baseUrl, model })
      : Promise.resolve(mock.setLocalServer(baseUrl, model)),

  listRagFolders: (): Promise<RagFolderDto[]> =>
    isTauriRuntime()
      ? invoke("list_rag_folders")
      : Promise.resolve(mock.listRagFolders()),

  addRagFolder: (path: string): Promise<RagFolderDto> =>
    isTauriRuntime()
      ? invoke("add_rag_folder", { path })
      : Promise.resolve(mock.addRagFolder(path)),

  removeRagFolder: (folderId: string): Promise<boolean> =>
    isTauriRuntime()
      ? invoke("remove_rag_folder", { folderId })
      : Promise.resolve(mock.removeRagFolder(folderId)),

  reindexRagFolder: (folderId: string): Promise<RagFolderDto> =>
    isTauriRuntime()
      ? invoke("reindex_rag_folder", { folderId })
      : Promise.resolve(mock.reindexRagFolder(folderId)),

  getRagIndexSize: (): Promise<RagIndexSize> =>
    isTauriRuntime()
      ? invoke("get_rag_index_size")
      : Promise.resolve(mock.getRagIndexSize()),

  clearRagIndex: (): Promise<RagIndexSize> =>
    isTauriRuntime()
      ? invoke("clear_rag_index")
      : Promise.resolve(mock.clearRagIndex()),

  searchRag: (query: string, limit?: number): Promise<RagHitDto[]> =>
    isTauriRuntime()
      ? invoke("search_rag", { query, limit })
      : Promise.resolve(mock.searchRag(query, limit)),

  getProviderCredentialsStatus: (): Promise<ProviderCredentialsStatusDto> =>
    isTauriRuntime()
      ? invoke("get_provider_credentials_status")
      : Promise.resolve(mock.getProviderCredentialsStatus()),

  setNearApiKey: (apiKey: string | null): Promise<ProviderCredentialsStatusDto> =>
    isTauriRuntime()
      ? invoke("set_near_api_key", { apiKey })
      : Promise.resolve(mock.setNearApiKey(apiKey)),

  verifyNearTee: (model?: string): Promise<NearAttestationResultDto> =>
    isTauriRuntime()
      ? invoke("verify_near_tee", { model })
      : Promise.resolve(mock.verifyNearTee(model)),

  setVeniceApiKey: (apiKey: string | null): Promise<ProviderCredentialsStatusDto> =>
    isTauriRuntime()
      ? invoke("set_venice_api_key", { apiKey })
      : Promise.resolve(mock.setVeniceApiKey(apiKey)),

  testVeniceConnection: (): Promise<VeniceConnectionCheckDto> =>
    isTauriRuntime()
      ? invoke("test_venice_connection")
      : Promise.resolve(mock.testVeniceConnection()),

  /** A cloud provider's model list, exactly as the provider answers it. */
  listProviderModels: (route: CloudRoute): Promise<unknown> =>
    isTauriRuntime()
      ? invoke("list_provider_models", { route })
      : mock.listProviderModels(route),

  listVaultWallets: (): Promise<VaultWalletDto[]> =>
    isTauriRuntime()
      ? invoke("list_vault_wallets")
      : Promise.resolve(mock.listVaultWallets()),

  createLocalWallet: (
    kind: VaultWalletKind,
    label: string
  ): Promise<VaultWalletDto> =>
    isTauriRuntime()
      ? invoke("create_local_wallet", { kind, label })
      : Promise.resolve(mock.createLocalWallet(kind, label)),

  exportCloakvault: (
    passphrase: string,
    destinationPath: string
  ): Promise<VaultExportResultDto> =>
    isTauriRuntime()
      ? invoke("export_cloakvault", { passphrase, destinationPath })
      : Promise.resolve(mock.exportCloakvault(passphrase, destinationPath)),

  inspectCloakvault: (
    sourcePath: string,
    passphrase: string
  ): Promise<VaultInspectResultDto> =>
    isTauriRuntime()
      ? invoke("inspect_cloakvault", { sourcePath, passphrase })
      : Promise.resolve(mock.inspectCloakvault(sourcePath, passphrase)),

  importCloakvault: (
    sourcePath: string,
    passphrase: string
  ): Promise<VaultImportResultDto> =>
    isTauriRuntime()
      ? invoke("import_cloakvault", { sourcePath, passphrase })
      : Promise.resolve(mock.importCloakvault(sourcePath, passphrase)),

  // -------------------------------------------------------------------------
  // Phase-2 Completion & Phase-3 IPC Commands (36–51 in docs/windows-plan.md)
  // -------------------------------------------------------------------------

  getWalletBalances: (): Promise<ChainBalanceSummaryDto> =>
    isTauriRuntime()
      ? invoke("get_wallet_balances")
      : Promise.resolve(mock.getWalletBalances()),

  quoteChainBridge: (request: BridgeQuoteRequestDto): Promise<BridgeQuoteDto> =>
    isTauriRuntime()
      ? invoke("quote_chain_bridge", { request })
      : Promise.resolve(mock.quoteChainBridge(request)),

  executeChainBridge: (
    request: BridgeExecuteRequestDto
  ): Promise<BridgeTransferRecordDto> =>
    isTauriRuntime()
      ? invoke("execute_chain_bridge", { request })
      : Promise.resolve(mock.executeChainBridge(request)),

  listBridgeTransfers: (): Promise<BridgeTransferRecordDto[]> =>
    isTauriRuntime()
      ? invoke("list_bridge_transfers")
      : Promise.resolve(mock.listBridgeTransfers()),

  refreshBridgeTransferStatus: (
    requestId: string
  ): Promise<BridgeTransferRecordDto> =>
    isTauriRuntime()
      ? invoke("refresh_bridge_transfer_status", { requestId })
      : Promise.resolve(mock.refreshBridgeTransferStatus(requestId)),

  listGgufCatalog: (): Promise<GgufCatalogSnapshotDto> =>
    isTauriRuntime()
      ? invoke("list_gguf_catalog")
      : Promise.resolve(mock.listGgufCatalog()),

  downloadGgufModel: (modelId: string): Promise<GgufModelStatusDto> =>
    isTauriRuntime()
      ? invoke("download_gguf_model", { modelId })
      : mock.downloadGgufModel(modelId),

  /** Downloads the Unfiltered adapter of `modelId`; Pause takes the adapter's id. */
  downloadUnfilteredAdapter: (modelId: string): Promise<UnfilteredAdapterDto> =>
    isTauriRuntime()
      ? invoke("download_unfiltered_adapter", { modelId })
      : mock.downloadUnfilteredAdapter(modelId),

  /** Pauses a download under way; Download continues it. Answers whether one was under way. */
  pauseGgufDownload: (modelId: string): Promise<boolean> =>
    isTauriRuntime()
      ? invoke("pause_gguf_download", { modelId })
      : Promise.resolve(mock.stopGgufDownload(modelId, "pause")),

  /** Cancels a download under way and deletes what it fetched. Answers whether one was under way. */
  cancelGgufDownload: (modelId: string): Promise<boolean> =>
    isTauriRuntime()
      ? invoke("cancel_gguf_download", { modelId })
      : Promise.resolve(mock.stopGgufDownload(modelId, "cancel")),

  deleteGgufModel: (modelId: string): Promise<boolean> =>
    isTauriRuntime()
      ? invoke("delete_gguf_model", { modelId })
      : Promise.resolve(mock.deleteGgufModel(modelId)),

  /** Shows the model's folder in File Explorer, beside Repair Model. */
  showGgufModel: (modelId: string): Promise<void> =>
    isTauriRuntime()
      ? invoke("show_gguf_model", { modelId })
      : Promise.resolve(mock.showGgufModel(modelId)),

  /** The model that rewords a message on this PC, and whether it can reword now. */
  getRewordingModel: (): Promise<RewordingModelDto> =>
    isTauriRuntime()
      ? invoke("get_rewording_model")
      : Promise.resolve(mock.getRewordingModel()),

  /** Downloads the rewording model; Pause and Cancel take its id. */
  downloadRewordingModel: (): Promise<RewordingModelDto> =>
    isTauriRuntime()
      ? invoke("download_rewording_model")
      : mock.downloadRewordingModel(),

  /** Rewords one message's texts on this PC; `cancelReword` with the same id ends it. */
  rewordTexts: (rewordId: string, texts: string[]): Promise<RewordOutcomeDto> =>
    isTauriRuntime()
      ? invoke("reword_texts", { rewordId, texts })
      : mock.rewordTexts(rewordId, texts),

  cancelReword: (rewordId: string): Promise<void> =>
    isTauriRuntime()
      ? invoke("cancel_reword", { rewordId })
      : Promise.resolve(mock.cancelReword(rewordId)),

  getManagedLlamaStatus: (): Promise<ManagedLlamaStatusDto> =>
    isTauriRuntime()
      ? invoke("get_managed_llama_status")
      : Promise.resolve(mock.getManagedLlamaStatus()),

  startManagedLlama: (modelId: string): Promise<ManagedLlamaStatusDto> =>
    isTauriRuntime()
      ? invoke("start_managed_llama", { modelId })
      : Promise.resolve(mock.startManagedLlama(modelId)),

  stopManagedLlama: (): Promise<ManagedLlamaStatusDto> =>
    isTauriRuntime()
      ? invoke("stop_managed_llama")
      : Promise.resolve(mock.stopManagedLlama()),

  /** The programs Cloak started, each with its arguments: Tor, then the local model server. */
  startedCommands: (): Promise<string[][]> =>
    isTauriRuntime() ? invoke("started_commands") : Promise.resolve(mock.startedCommands()),

  /** What Cloak, and the Tor, local model and Sealed VM it started, hold in memory now. */
  readMemory: (): Promise<MemoryDto> =>
    isTauriRuntime() ? invoke("read_memory") : Promise.resolve(mock.readMemory()),

  getPhase3RuntimeStatus: (): Promise<Phase3RuntimeStatusDto> =>
    isTauriRuntime()
      ? invoke("get_phase3_runtime_status")
      : Promise.resolve(mock.getPhase3RuntimeStatus()),

  startTorDaemon: (): Promise<Phase3RuntimeStatusDto> =>
    isTauriRuntime()
      ? invoke("start_tor_daemon")
      : Promise.resolve(mock.startTorDaemon()),

  stopTorDaemon: (): Promise<Phase3RuntimeStatusDto> =>
    isTauriRuntime()
      ? invoke("stop_tor_daemon")
      : Promise.resolve(mock.stopTorDaemon()),

  startZkapiVm: (): Promise<Phase3RuntimeStatusDto> =>
    isTauriRuntime()
      ? invoke("start_zkapi_vm")
      : Promise.resolve(mock.startZkapiVm()),

  stopZkapiVm: (): Promise<Phase3RuntimeStatusDto> =>
    isTauriRuntime()
      ? invoke("stop_zkapi_vm")
      : Promise.resolve(mock.stopZkapiVm()),

  onModelDownloadProgress: async (
    handler: (event: ModelDownloadProgressEvent) => void
  ): Promise<UnlistenFn> => {
    if (isTauriRuntime()) {
      return listen<ModelDownloadProgressEvent>(
        EVENT_MODEL_DOWNLOAD_PROGRESS,
        (event) => handler(event.payload)
      );
    }
    return mock.subscribeModelDownload(handler);
  },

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

  onChatOutgoing: async (handler: (sent: SentRequest) => void): Promise<UnlistenFn> => {
    if (isTauriRuntime()) {
      return listen<SentRequest>(EVENT_CHAT_OUTGOING, (event) => handler(event.payload));
    }
    return mock.subscribeChatOutgoing(handler);
  },

  /** Text the Quick Bar opens in a new Chat conversation. */
  onChatCompose: async (handler: (text: string) => void): Promise<UnlistenFn> => {
    if (isTauriRuntime()) {
      return listen<string>(EVENT_CHAT_COMPOSE, (event) => handler(event.payload));
    }
    return mock.subscribeChatCompose(handler);
  },

  /** The provider the tray panel's "Try a cloud model…" opens a new chat on. The browser stand-in has no tray. */
  onChatNew: async (handler: (route: DoorRoute) => void): Promise<UnlistenFn> =>
    isTauriRuntime() ? listen<DoorRoute>(EVENT_CHAT_NEW, (event) => handler(event.payload)) : () => {},

  /** A tray item's screen. The browser stand-in has no tray. */
  onOpenScreen: async (handler: (screen: TrayScreen) => void): Promise<UnlistenFn> =>
    isTauriRuntime()
      ? listen<TrayScreen>(EVENT_OPEN_SCREEN, (event) => handler(event.payload))
      : () => {},

  /** Tor started or stopped, from Private Cloud or the tray. */
  onTorChanged: async (handler: () => void): Promise<UnlistenFn> =>
    isTauriRuntime() ? listen(EVENT_TOR_CHANGED, handler) : () => {},

  /** Command Wheel opened via global shortcut, tray, or CLI (`{ holdMode }`). */
  onCommandWheelOpened: async (
    handler: (payload: { holdMode: boolean }) => void,
  ): Promise<UnlistenFn> =>
    isTauriRuntime()
      ? listen<{ holdMode: boolean }>(EVENT_COMMAND_WHEEL_OPENED, (event) =>
          handler(event.payload),
        )
      : () => {},

  /** Command Wheel global hold shortcut released (commits hovered Ring 2 action or dismisses). */
  onCommandWheelReleased: async (handler: () => void): Promise<UnlistenFn> =>
    isTauriRuntime() ? listen(EVENT_COMMAND_WHEEL_RELEASED, handler) : () => {},

  /** Command Wheel hidden by backend (focus loss, toggle, or close). */
  onCommandWheelHidden: async (handler: () => void): Promise<UnlistenFn> =>
    isTauriRuntime() ? listen(EVENT_COMMAND_WHEEL_HIDDEN, handler) : () => {},

  /** The cover fetches kept on this PC, oldest first. */
  getCoverLog: (): Promise<CoverEntry[]> =>
    isTauriRuntime() ? invoke("get_cover_log") : Promise.resolve(mock.getCoverLog()),

  /** Removes the last hour's cover fetches, or all of them, and returns what is left. */
  clearCoverLog: (which: "lastHour" | "all"): Promise<CoverEntry[]> =>
    isTauriRuntime() ? invoke("clear_cover_log", { which }) : Promise.resolve(mock.clearCoverLog(which)),

  /** A cover fetch finished and was logged. */
  onCoverLogChanged: async (handler: () => void): Promise<UnlistenFn> =>
    isTauriRuntime() ? listen(EVENT_COVER_LOG_CHANGED, handler) : () => {},

  /** Every offline dataset: its scales and sizes, what is on this PC, and any download under way. */
  getOfflineData: (): Promise<OfflineDatasetDto[]> =>
    isTauriRuntime() ? invoke("get_offline_data") : Promise.resolve(mock.getOfflineData()),

  /** Remembers the scale picked on a dataset's slider. */
  setOfflineDataLevel: (datasetId: string, level: number): Promise<OfflineDatasetDto[]> =>
    isTauriRuntime()
      ? invoke("set_offline_data_level", { datasetId, level })
      : Promise.resolve(mock.setOfflineDataLevel(datasetId, level)),

  /** Starts downloading what a dataset is missing up to `level`; progress arrives as changes. */
  downloadOfflineData: (datasetId: string, level: number): Promise<OfflineDatasetDto[]> =>
    isTauriRuntime()
      ? invoke("download_offline_data", { datasetId, level })
      : Promise.resolve(mock.downloadOfflineData(datasetId, level)),

  /** Stops a dataset's download; what it downloaded stays for Download to continue. */
  cancelOfflineData: (datasetId: string): Promise<OfflineDatasetDto[]> =>
    isTauriRuntime()
      ? invoke("cancel_offline_data", { datasetId })
      : Promise.resolve(mock.cancelOfflineData(datasetId)),

  /** Deletes a dataset's files and takes its folder out of the Library. */
  removeOfflineData: (datasetId: string): Promise<OfflineDatasetDto[]> =>
    isTauriRuntime()
      ? invoke("remove_offline_data", { datasetId })
      : Promise.resolve(mock.removeOfflineData(datasetId)),

  /** Opens a dataset's folder in File Explorer. The stand-in has no folders to open. */
  openOfflineDataFolder: (datasetId: string): Promise<void> =>
    isTauriRuntime() ? invoke("open_offline_data_folder", { datasetId }) : Promise.resolve(),

  /** A dataset download moved on, ended or failed. */
  onOfflineDataChanged: async (handler: (datasets: OfflineDatasetDto[]) => void): Promise<UnlistenFn> =>
    isTauriRuntime()
      ? listen<OfflineDatasetDto[]>(EVENT_OFFLINE_DATA_CHANGED, (event) => handler(event.payload))
      : mock.subscribeOfflineData(handler),

  /** This session's log lines, oldest first: the time, the part and the message. */
  readSessionLog: (): Promise<string[]> =>
    isTauriRuntime() ? invoke("read_session_log") : Promise.resolve(mock.readSessionLog()),

  /** Whether Windows starts Cloak when its owner signs in. */
  getLaunchAtLogin: (): Promise<boolean> =>
    isTauriRuntime() ? invoke("get_launch_at_login") : Promise.resolve(mock.launchAtLogin),

  /** Turns Launch at login on or off and returns what Windows has after; rejects with Windows' refusal. */
  setLaunchAtLogin: (on: boolean): Promise<boolean> =>
    isTauriRuntime() ? invoke("set_launch_at_login", { on }) : Promise.resolve(mock.setLaunchAtLogin(on)),

  /** Alt+Space or the tray hid the Quick Bar. The stand-in closes its bar by removing it. */
  onQuickBarHidden: async (handler: () => void): Promise<UnlistenFn> =>
    isTauriRuntime() ? listen(EVENT_QUICKBAR_HIDDEN, handler) : () => {},

  /**
   * What Trust & Proofs shows. The stand-in has the preview's settings and
   * deposit, and nothing it could prove: no check, release facts or receipts.
   */
  getTrustProofsSnapshot: async (): Promise<TrustProofsSnapshotDto> => {
    if (isTauriRuntime()) return invoke("get_trust_proofs_snapshot");
    const state = mock.getAppState();
    const runtime = mock.getPhase3RuntimeStatus();
    const deposit = (): TrustProofsSnapshotDto["expiry"] => {
      if (!routeAllowedInProfile("zkapi", state.securityProfile)) return { state: "off" };
      if (!runtime.zkapiReady) return { state: "notRunning" };
      try {
        const note = mock.getZkapiWalletStatus().wallet.view.wallet.note;
        return note
          ? { state: "deposit", expiresAt: new Date(note.expiryTs * 1000).toISOString() }
          : { state: "noDeposit" };
      } catch (err) {
        return { state: "unreadable", reason: err instanceof Error ? err.message : String(err) };
      }
    };
    const expiry = deposit();
    const nowSec = Math.floor(Date.now() / 1000);
    const expirySec =
      expiry.state === "deposit" ? Math.floor(new Date(expiry.expiresAt).getTime() / 1000) : null;
    const mockMarks: { days: number; tag: "10d" | "5d" | "2d" | "1d"; title: string }[] = [
      { days: 10, tag: "10d", title: "Deposit expiring" },
      { days: 5, tag: "5d", title: "Deposit expiring" },
      { days: 2, tag: "2d", title: "Action needed" },
      { days: 1, tag: "1d", title: "Final reminder" },
    ];
    const reminders =
      expirySec && expirySec > nowSec
        ? mockMarks
            .map((mark) => ({ ...mark, at: expirySec - mark.days * 86_400 }))
            .filter((mark) => mark.at > nowSec)
            .map((mark) => ({
              tag: mark.tag,
              fireAt: new Date(mark.at * 1000).toISOString(),
              title: mark.title,
            }))
        : [];
    return {
      profile: state.securityProfile,
      hardware: {
        allowsNear: routeAllowedInProfile("near", state.securityProfile),
        model: state.chatModels.near?.trim() ? state.chatModels.near : NEAR_DEFAULT_MODEL,
        nearTor: state.firewallSnapshot.nearTor,
        torRunning: runtime.torSocksAddr !== null,
        helperInstalled: false,
        requireSignature: state.firewallSnapshot.nearRequireSignature,
        freshness: state.proofFreshness,
        check: null,
        checkStop: null,
        sessions: [],
      },
      release: {
        version: "",
        binarySha256: null,
        signature: {
          status: "unverified",
          detail: "Signature checks run on Windows.",
          signer: null,
          thumbprint: null,
        },
        updateKeyId: null,
        commands: [],
      },
      expiry,
      expiryCare: {
        status: reminders.length === 0 ? "cleared" : "unverified",
        scheduledCount: 0,
        expectedCount: reminders.length,
        detail:
          reminders.length === 0
            ? "No upcoming zkAPI deposit expiry reminders are scheduled."
            : "Windows scheduled expiry alerts run on Windows.",
        autoWithdrawBeforeExpiry: state.autoWithdrawBeforeExpiry,
        reminders,
      },
      receipts: [],
    };
  },

  /** Saves this session's receipts as the Mac app does. `null` when the save is cancelled. */
  exportTrustReceiptBundle: (): Promise<ExportTrustBundleResultDto | null> =>
    isTauriRuntime()
      ? invoke("export_trust_receipt_bundle")
      : Promise.reject(new Error("Saving receipts works in the Cloak app on Windows.")),

  /** Checks a saved receipt file has not changed. `null` when no file is chosen. */
  verifyTrustReceiptFile: (): Promise<VerifyReceiptBundleResultDto | null> =>
    isTauriRuntime()
      ? invoke("verify_trust_receipt_file")
      : Promise.reject(new Error("Checking receipts works in the Cloak app on Windows.")),

  /** Asks Windows to show a test alert and says what Windows answered. */
  sendExpiryTestAlert: (): Promise<ExpiryTestAlertResultDto> =>
    isTauriRuntime()
      ? invoke("send_expiry_test_alert")
      : Promise.resolve({
          ok: false,
          message: "Test alerts work in the Cloak app on Windows.",
        }),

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

  // -------------------------------------------------------------------------
  // Parity IPC Commands (100–138: Voice, Projects, NEAR Traces, Clipboard, Memory, Diagnostics, Funds)
  // -------------------------------------------------------------------------

  transcribeVoiceWav: (wavBytes: Uint8Array): Promise<string> =>
    isTauriRuntime() ? invoke("transcribe_voice_wav", wavBytes) : mock.transcribeVoiceWav(wavBytes),

  listVoiceNotes: (): Promise<VoiceNoteDto[]> =>
    isTauriRuntime() ? invoke("list_voice_notes") : Promise.resolve(mock.listVoiceNotes()),

  saveVoiceTranscript: (input: VoiceNoteInputDto): Promise<VoiceNoteDto> =>
    isTauriRuntime()
      ? invoke("save_voice_transcript", { ...input })
      : Promise.resolve(mock.saveVoiceTranscript(input)),

  /** Summary and action items from Chat's Local AI only. */
  summarizeVoiceNote: (id: string): Promise<VoiceNoteDto> =>
    isTauriRuntime() ? invoke("summarize_voice_note", { id }) : mock.summarizeVoiceNote(id),

  deleteVoiceNote: (id: string): Promise<void> =>
    isTauriRuntime()
      ? invoke("delete_voice_note", { id })
      : Promise.resolve(mock.deleteVoiceNote(id)),

  upsertProjectProfile: (input: ProjectProfileInputDto): Promise<AppStateSnapshot> =>
    isTauriRuntime()
      ? invoke("upsert_project_profile", { input })
      : Promise.resolve(mock.upsertProjectProfile(input)),

  deleteProjectProfile: (projectId: string): Promise<AppStateSnapshot> =>
    isTauriRuntime()
      ? invoke("delete_project_profile", { projectId })
      : Promise.resolve(mock.deleteProjectProfile(projectId)),

  setActiveProjectProfile: (projectId: string | null): Promise<AppStateSnapshot> =>
    isTauriRuntime()
      ? invoke("set_active_project_profile", { projectId })
      : Promise.resolve(mock.setActiveProjectProfile(projectId)),

  listNearTraces: (): Promise<NearTracesSnapshotDto> =>
    isTauriRuntime() ? invoke("list_near_traces") : Promise.resolve(mock.listNearTraces()),

  exportNearTrace: (
    chatId: string,
    model: string,
    createdMs: number,
    turns: NearTraceTurnInput[]
  ): Promise<NearTracesSnapshotDto> =>
    isTauriRuntime()
      ? invoke("export_near_trace", { chatId, model, createdMs, turns })
      : Promise.resolve(mock.exportNearTrace(chatId, model, createdMs, turns)),

  removeNearTrace: (chatId: string): Promise<NearTracesSnapshotDto> =>
    isTauriRuntime()
      ? invoke("remove_near_trace", { chatId })
      : Promise.resolve(mock.removeNearTrace(chatId)),

  setNearShareTraces: (enabled: boolean, deleteFiles: boolean): Promise<NearTracesSnapshotDto> =>
    isTauriRuntime()
      ? invoke("set_near_share_traces", { enabled, deleteFiles })
      : Promise.resolve(mock.setNearShareTraces(enabled, deleteFiles)),

  openNearTracesFolder: (): Promise<void> =>
    isTauriRuntime() ? invoke("open_near_traces_folder") : Promise.resolve(),

  scrubClipboardSecrets: (): Promise<ClipboardScrubResultDto> =>
    isTauriRuntime()
      ? invoke("scrub_clipboard_secrets")
      : Promise.resolve(mock.scrubClipboardSecrets()),

  clearClipboard: (): Promise<void> =>
    isTauriRuntime() ? invoke("clear_clipboard") : Promise.resolve(),

  copyPrivateKey: (privateKeyHex: string): Promise<void> =>
    isTauriRuntime()
      ? invoke("copy_private_key", { privateKeyHex })
      : navigator.clipboard.writeText(privateKeyHex),

  onClipboardSecretDetected: async (
    handler: (alert: ClipboardSecretAlertDto) => void
  ): Promise<UnlistenFn> => {
    if (isTauriRuntime()) {
      return listen<ClipboardSecretAlertDto>(EVENT_CLIPBOARD_SECRET, (event) =>
        handler(event.payload)
      );
    }
    return mock.subscribeClipboardSecret(handler);
  },

  readLocalMemory: (): Promise<LocalMemorySnapshotDto> =>
    isTauriRuntime() ? invoke("read_local_memory") : Promise.resolve(mock.readLocalMemory()),

  saveLocalMemory: (userMd: string, memoryMd: string): Promise<LocalMemorySnapshotDto> =>
    isTauriRuntime()
      ? invoke("save_local_memory", { userMd, memoryMd })
      : Promise.resolve(mock.saveLocalMemory(userMd, memoryMd)),

  importHermesMemory: (): Promise<LocalMemorySnapshotDto> =>
    isTauriRuntime()
      ? invoke("import_hermes_memory")
      : Promise.resolve(mock.importHermesMemory()),

  openLocalMemoryFolder: (): Promise<void> =>
    isTauriRuntime() ? invoke("open_local_memory_folder") : Promise.resolve(),

  setLocalContextSettings: (opts: {
    useMemory?: boolean;
    useAiProfile?: boolean;
    syncHermes?: boolean;
    shareMachineInfo?: boolean;
  }): Promise<AppStateSnapshot> =>
    isTauriRuntime()
      ? invoke("set_local_context_settings", opts)
      : Promise.resolve(mock.setLocalContextSettings(opts)),

  checkLatestCrash: (): Promise<CrashNoticeDto | null> =>
    isTauriRuntime() ? invoke("check_latest_crash") : Promise.resolve(mock.checkLatestCrash()),

  generateDiagnosticReport: (): Promise<DiagnosticReportDto> =>
    isTauriRuntime()
      ? invoke("generate_diagnostic_report")
      : Promise.resolve(mock.generateDiagnosticReport()),

  readLicenseNotices: (): Promise<string> =>
    isTauriRuntime()
      ? invoke("read_license_notices")
      : Promise.resolve(mock.readLicenseNotices()),

  acceptWalletTerms: (): Promise<AppStateSnapshot> =>
    isTauriRuntime() ? invoke("accept_wallet_terms") : Promise.resolve(mock.acceptWalletTerms()),

  revealWalletPrivateKey: (walletId: string): Promise<RevealedPrivateKeyDto | null> =>
    isTauriRuntime()
      ? invoke("reveal_wallet_private_key", { walletId })
      : Promise.resolve(mock.revealWalletPrivateKey(walletId)),

  getZkapiWalletStatus: (retry = false): Promise<ZkApiWalletStatusDto> =>
    isTauriRuntime()
      ? invoke("get_zkapi_wallet_status", { retry })
      : Promise.resolve().then(() => mock.getZkapiWalletStatus()),

  quoteZkapiDeposit: (microUsd: number): Promise<ZkApiQuote> =>
    isTauriRuntime()
      ? invoke("quote_zkapi_deposit", { microUsd })
      : Promise.resolve().then(() =>
          mock.zkapiQuote("funding", ((BigInt(microUsd) * 10n ** 18n) / 3_000_000_000n).toString(), microUsd, null)
        ),

  estimateZkapiWithdrawalFee: (): Promise<ZkApiWithdrawalFee> =>
    isTauriRuntime()
      ? invoke("estimate_zkapi_withdrawal_fee")
      : Promise.resolve({
          balanceWei: "15000000000000000",
          gasLimit: 180_000,
          expectedFeeWei: "300000000000000",
          requiredFeeWei: "420000000000000",
          feeReserveWei: "500000000000000",
          shortfallWei: "0",
        }),

  quoteZkapiWithdrawal: (): Promise<ZkApiQuote> =>
    isTauriRuntime()
      ? invoke("quote_zkapi_withdrawal")
      : Promise.resolve().then(() =>
          mock.zkapiQuote("withdrawal", "3100000000000000", null, "0x5aAeb6053F3E94C9b9A09f33669435E7Ef1BeAed")
        ),

  quoteZkapiSendEth: (destination: string, amountWei: string): Promise<ZkApiQuote> =>
    isTauriRuntime()
      ? invoke("quote_zkapi_send_eth", { destination, amountWei })
      : Promise.resolve().then(() =>
          mock.zkapiQuote("return", amountWei || "14580000000000000", null, destination)
        ),

  approveZkapiQuote: (route: ZkApiRoute, quoteId: string): Promise<ZkApiApproveOutcome> =>
    isTauriRuntime()
      ? invoke("approve_zkapi_quote", { route, quoteId })
      : Promise.resolve().then(() => mock.approveZkapiQuote(route)),

  setAutoWithdrawBeforeExpiry: (on: boolean): Promise<AppStateSnapshot> =>
    isTauriRuntime()
      ? invoke("set_auto_withdraw_before_expiry", { on })
      : Promise.resolve(mock.setAutoWithdrawBeforeExpiry(on)),

  getVeniceCreditBalance: (): Promise<VeniceCreditBalanceDto> =>
    isTauriRuntime()
      ? invoke("get_venice_credit_balance")
      : Promise.resolve(mock.getVeniceCreditBalance()),

  getVeniceOnchainHoldings: (address: string): Promise<VeniceOnChainHoldingsDto> =>
    isTauriRuntime()
      ? invoke("get_venice_onchain_holdings", { address })
      : Promise.resolve().then(() => mock.getVeniceOnchainHoldings(address)),

  getCloudSpendSummary: (timeframe: string, provider: string): Promise<CloudSpendSummaryDto> =>
    isTauriRuntime()
      ? invoke("get_cloud_spend_summary", { timeframe, provider })
      : Promise.resolve(mock.getCloudSpendSummary(timeframe, provider)),

  exportCloudSpendReport: (
    format: "csv" | "json",
    timeframe: string,
    provider: string
  ): Promise<CloudSpendExportResultDto | null> =>
    isTauriRuntime()
      ? invoke("export_cloud_spend_report", { format, timeframe, provider })
      : Promise.resolve(mock.exportCloudSpendReport(format, timeframe, provider)),

  topUpVeniceCredit: (amountMicroUsd: number): Promise<VeniceTopUpOutcome> =>
    isTauriRuntime()
      ? invoke("top_up_venice_credit", { amountMicroUsd })
      : Promise.resolve(mock.topUpVeniceCredit(amountMicroUsd)),

  clearVeniceUncertainTopUp: (): Promise<AppStateSnapshot> =>
    isTauriRuntime()
      ? invoke("clear_venice_uncertain_top_up")
      : Promise.resolve(mock.clearVeniceUncertainTopUp()),

  closeBoundlessChannel: (model: string): Promise<void> =>
    isTauriRuntime() ? invoke("close_boundless_channel", { model }) : Promise.resolve(),

  withdrawBoundlessChannel: (): Promise<BoundlessWithdrawReceipt> =>
    isTauriRuntime()
      ? invoke("withdraw_boundless_channel")
      : Promise.resolve(mock.withdrawBoundlessChannel()),

  sendArcUsdc: (to: string, amountMicroUsd: number): Promise<ArcTransferReceipt> =>
    isTauriRuntime()
      ? invoke("send_arc_usdc", { to, amountMicroUsd })
      : Promise.resolve(mock.sendArcUsdc(to, amountMicroUsd)),

  circleGatewayDeposit: (amountMicroUsd: number): Promise<CircleGatewayDepositReceipt> =>
    isTauriRuntime()
      ? invoke("circle_gateway_deposit", { amountMicroUsd })
      : Promise.resolve(mock.circleGatewayDeposit(amountMicroUsd)),

  circleGatewayEstimate: (recipient: string, amountMicroUsd: number): Promise<GatewayBridgeQuote> =>
    isTauriRuntime()
      ? invoke("circle_gateway_estimate", { recipient, amountMicroUsd })
      : Promise.resolve(mock.circleGatewayEstimate()),

  circleGatewayTransfer: (
    recipient: string,
    amountMicroUsd: number,
    maxFeeMicroUsd: number
  ): Promise<CircleGatewayTransferReceipt> =>
    isTauriRuntime()
      ? invoke("circle_gateway_transfer", { recipient, amountMicroUsd, maxFeeMicroUsd })
      : Promise.resolve(mock.circleGatewayTransfer(recipient, amountMicroUsd)),

  circleGatewayStatus: (transferId: string): Promise<CircleGatewayStatus> =>
    isTauriRuntime()
      ? invoke("circle_gateway_status", { transferId })
      : Promise.resolve(mock.circleGatewayStatus(transferId)),

  listArcBridges: (): Promise<ArcBridges> =>
    isTauriRuntime() ? invoke("list_arc_bridges") : Promise.resolve(mock.listArcBridges()),

  circleCctpBurn: (recipient: string, amountMicroUsd: number): Promise<CircleCctpBurnReceipt> =>
    isTauriRuntime()
      ? invoke("circle_cctp_burn", { recipient, amountMicroUsd })
      : Promise.resolve(mock.circleCctpBurn(recipient, amountMicroUsd)),

  checkCctpBurn: (burnTxHash: string): Promise<CctpBurnCheck> =>
    isTauriRuntime()
      ? invoke("check_cctp_burn", { burnTxHash })
      : Promise.resolve(mock.checkCctpBurn(burnTxHash)),

  circleCctpMint: (burnTxHash: string, gasWallet?: CctpMintGasWallet): Promise<CircleCctpMintReceipt> =>
    isTauriRuntime()
      ? invoke("circle_cctp_mint", { burnTxHash, gasWallet: gasWallet ?? null })
      : Promise.resolve(mock.circleCctpMint(burnTxHash, gasWallet)),

  clearCctpBurn: (burnTxHash: string): Promise<void> =>
    isTauriRuntime() ? invoke("clear_cctp_burn", { burnTxHash }) : Promise.resolve(mock.clearCctpBurn(burnTxHash)),

  // Optional Regents Account (Privy QR / Browser PKCE Device Link — shared Windows + Linux)
  getRegentsAccountState: (): Promise<RegentsAccountStatusDto> =>
    isTauriRuntime()
      ? invoke("get_regents_account_state")
      : Promise.resolve(mock.getRegentsAccountState()),

  startRegentsDeviceLink: (): Promise<PendingDeviceLinkDto> =>
    isTauriRuntime()
      ? invoke("start_regents_device_link")
      : Promise.resolve().then(() => mock.startRegentsDeviceLink()),

  pollRegentsDeviceLink: (): Promise<RegentsAccountPollResultDto> =>
    isTauriRuntime()
      ? invoke("poll_regents_device_link")
      : Promise.resolve().then(() => mock.pollRegentsDeviceLink()),

  cancelRegentsDeviceLink: (): Promise<void> =>
    isTauriRuntime()
      ? invoke("cancel_regents_device_link")
      : Promise.resolve(mock.cancelRegentsDeviceLink()),

  openRegentsDeviceLinkBrowser: (): Promise<void> =>
    isTauriRuntime()
      ? invoke("open_regents_device_link_browser")
      : Promise.resolve(),

  refreshRegentsAccount: (): Promise<RegentsAccountStatusDto> =>
    isTauriRuntime()
      ? invoke("refresh_regents_account")
      : Promise.resolve().then(() => mock.refreshRegentsAccount()),

  disconnectRegentsAccount: (): Promise<RegentsAccountStatusDto> =>
    isTauriRuntime()
      ? invoke("disconnect_regents_account")
      : Promise.resolve(mock.disconnectRegentsAccount()),

  // Regents iOS 3.0 Companion (`cloak-handoff` v2 — shared Windows + Linux)
  getPhoneCompanionStatus: (): Promise<PhoneCompanionStatusDto> =>
    isTauriRuntime()
      ? invoke("get_phone_companion_status")
      : Promise.resolve(mock.getPhoneCompanionStatus()),

  createPhonePairingInvite: (tailscaleOrigin?: string | null): Promise<PhonePairingInviteDto> =>
    isTauriRuntime()
      ? invoke("create_phone_pairing_invite", { tailscaleOrigin: tailscaleOrigin ?? null })
      : Promise.resolve().then(() => mock.createPhonePairingInvite(tailscaleOrigin)),

  approvePhonePairing: (requestId: string): Promise<PhoneCompanionStatusDto> =>
    isTauriRuntime()
      ? invoke("approve_phone_pairing", { requestId })
      : Promise.resolve(mock.approvePhonePairing(requestId)),

  revokePhonePairing: (): Promise<PhoneCompanionStatusDto> =>
    isTauriRuntime()
      ? invoke("revoke_phone_pairing")
      : Promise.resolve(mock.revokePhonePairing()),

  stagePhoneGuardianVault: (passphrase: string): Promise<PhoneCompanionStatusDto> =>
    isTauriRuntime()
      ? invoke("stage_phone_guardian_vault", { passphrase })
      : Promise.resolve().then(() => mock.stagePhoneGuardianVault(passphrase)),

  clearPhoneGuardianVault: (): Promise<PhoneCompanionStatusDto> =>
    isTauriRuntime()
      ? invoke("clear_phone_guardian_vault")
      : Promise.resolve(mock.clearPhoneGuardianVault()),

  cancelPhoneApproval: (approvalId: string): Promise<PhoneCompanionStatusDto> =>
    isTauriRuntime()
      ? invoke("cancel_phone_approval", { approvalId })
      : Promise.resolve(mock.cancelPhoneApproval(approvalId)),

  ackPhoneTransfer: (transferId: string): Promise<PhoneCompanionStatusDto> =>
    isTauriRuntime()
      ? invoke("ack_phone_transfer", { transferId })
      : Promise.resolve(mock.ackPhoneTransfer(transferId)),

  onPhoneCompanionUpdated: async (handler: () => void): Promise<UnlistenFn> => {
    if (!isTauriRuntime()) {
      return () => {};
    }
    return listen("cloak://phone-companion-updated", () => handler());
  },
};
