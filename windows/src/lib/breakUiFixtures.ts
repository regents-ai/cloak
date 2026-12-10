// Dev-only `/break-ui` dataset engine (`pnpm dev` outside Tauri). Never imported in production builds.
import type * as T from "../types/cloak";
import type * as SW from "../types/shieldedWallet";
import type { ChatMessage, SavedChats } from "./chatHistory";
import { IDLE_NETWORK_TELEMETRY } from "./networkTelemetry";

export type BreakDataset = "demo" | "worst" | "empty" | "one" | "huge";
export type PreviewOs = "windows" | "linux";
export type PreviewDir = "ltr" | "rtl";
export interface PreviewConfig { dataset: BreakDataset; os: PreviewOs; dir: PreviewDir; }
const VALID_DATASETS = new Set<BreakDataset>(["demo", "worst", "empty", "one", "huge"]), VALID_OS = new Set<PreviewOs>(["windows", "linux"]), VALID_DIR = new Set<PreviewDir>(["ltr", "rtl"]);
export function readPreviewConfig(): PreviewConfig {
  if (typeof window === "undefined") return { dataset: "demo", os: "windows", dir: "ltr" };
  const p = new URLSearchParams(window.location.search), d = p.get("data") as BreakDataset | null, o = p.get("os") as PreviewOs | null, r = p.get("dir") as PreviewDir | null;
  return { dataset: d && VALID_DATASETS.has(d) ? d : "demo", os: o && VALID_OS.has(o) ? o : "windows", dir: r && VALID_DIR.has(r) ? r : "ltr" };
}
let activeConfig: PreviewConfig = readPreviewConfig();
const listeners = new Map<string, Set<(payload: unknown) => void>>();
export function setPreviewConfig(next: Partial<PreviewConfig>): PreviewConfig {
  activeConfig = { ...activeConfig, ...next };
  if (typeof window !== "undefined") {
    const url = new URL(window.location.href); url.searchParams.set("data", activeConfig.dataset); url.searchParams.set("os", activeConfig.os);
    if (activeConfig.dir === "rtl") url.searchParams.set("dir", "rtl"); else url.searchParams.delete("dir");
    window.history.replaceState(null, "", url.toString()); document.documentElement.dir = activeConfig.dir;
  }
  resetMutableState(); window.setTimeout(emitDevEvents, 20); return activeConfig;
}
export const getPreviewConfig = (): PreviewConfig => activeConfig;
export function subscribePreviewEvent<TPayload>(eventName: string, handler: (payload: TPayload) => void): () => void {
  let set = listeners.get(eventName); if (!set) { set = new Set(); listeners.set(eventName, set); }
  const wrapped = handler as (payload: unknown) => void; set.add(wrapped);
  window.setTimeout(() => { const payload = buildDevEventPayload(eventName, activeConfig); if (payload !== undefined && set?.has(wrapped)) wrapped(payload); }, 15);
  return () => { set?.delete(wrapped); };
}
function emitDevEvents() { for (const [eventName, set] of listeners.entries()) { const payload = buildDevEventPayload(eventName, activeConfig); if (payload !== undefined) set.forEach((fn) => fn(payload)); } }
const NOW_ISO = new Date().toISOString(), AGO_2H = new Date(Date.now() - 2 * 3600_000).toISOString(), AGO_12D = new Date(Date.now() - 12 * 86400_000).toISOString(), AGO_3Y = new Date(Date.now() - 3 * 365 * 86400_000).toISOString(), FUTURE_3D = new Date(Date.now() + 3 * 86400_000).toISOString(), EPOCH_ISO = "1970-01-01T00:00:00.000Z", TZ_EDGE_ISO = "2025-12-31T23:30:00-08:00", BAD_ISO = "not-a-valid-timestamp";
const LONG_EMAIL = "bartholomew.fitzgerald@northwind-industries-holdings.example.com", LONG_URL = "https://example.com/workspaces/acme/projects/q3-launch/docs/9f8e7d6c5b4a?tab=comments&filter=unresolved", LONG_FILE_PDF = "Q3 Board Deck — FINAL (revised) v12 [approved by legal].pdf", LONG_FILE_IMG = "IMG_20250914_183022_HDR_portrait_edited_edited.HEIC", LONG_MODEL_ID = "org-enterprise-inference/deepseek-r1-distill-qwen-32b-instruct-q4_k_m-fp8-experimental-20261209", LONG_PROJECT_NAME = "Paramètres de confidentialité et de sécurité — Benachrichtigungseinstellungen Q4", LONG_TAG = "customer-feedback-from-enterprise-onboarding", XSS_LITERAL = `<script>alert(1)</script> &amp; **bold** — Seán O'Brien-Ó Súilleabháin`, LONG_DESC = "Quarterly privacy infrastructure review for Aleksandra Wiśniewska-Kowalczyk and Christopher Alexander Montgomery III covering zero-retention routing, enclave attestation, and local SQLCipher vaults. ".repeat(14);
const osPath = (os: PreviewOs, rel: string) => (os === "windows" ? `C:\\Users\\aleksandra.wisniewska\\Documents\\Northwind-Holdings\\${rel.replace(/\//g, "\\")}` : `/home/aleksandra/Documents/Northwind-Holdings/${rel}`);

function buildDevEventPayload(eventName: string, cfg: PreviewConfig): unknown {
  if (eventName === "cloak://network-telemetry") return buildNetworkTelemetry(cfg);
  if (eventName === "cloak://model-download-progress") return cfg.dataset === "worst" ? { modelId: "qwen3-32b-enterprise-q4km", fileName: "qwen3-32b-instruct-q4_k_m-2026-12-09-shard-00001-of-00008.gguf", downloadedBytes: 12_840_000_000, totalBytes: 24_900_000_000, percent: 142, phase: "downloading", message: "Downloading shard 1 of 8…" } satisfies T.ModelDownloadProgressEvent : cfg.dataset === "one" ? { modelId: "inkling-mini", fileName: "inkling-mini.gguf", downloadedBytes: 512_000_000, totalBytes: 1_024_000_000, percent: 50, phase: "downloading", message: "Downloading…" } satisfies T.ModelDownloadProgressEvent : cfg.dataset === "demo" ? { modelId: "inkling-mini", fileName: "inkling-mini.gguf", downloadedBytes: 820_000_000, totalBytes: 1_500_000_000, percent: 55, phase: "downloading", message: "Downloading…" } satisfies T.ModelDownloadProgressEvent : undefined;
  if (eventName === "cloak://tripwire-prompt") return cfg.dataset === "worst" ? { id: "tripwire-worst-1", appName: "Aleksandra Wiśniewska-Kowalczyk · Northwind Enterprise Coding Agent (WSL2)", destination: `https://api.northwind-industries-holdings.example.com/v1/chat/completions?org=${LONG_EMAIL}`, secretKinds: ["Stripe Production Restricted Key (rk_live_*)", "AWS IAM Session Token & Secret Key", "Anthropic Enterprise Workspace Key", "PostgreSQL Connection URI", "SSH Ed25519 Private Key", "Benachrichtigungseinstellungen Secret"], canRerouteLocal: true, timeoutSeconds: 420 } satisfies T.TripwirePromptEvent : cfg.dataset === "one" ? { id: "tripwire-one-1", appName: "Jo", destination: "a@b.test", secretKinds: ["API Key"], canRerouteLocal: true, timeoutSeconds: 1 } satisfies T.TripwirePromptEvent : cfg.dataset === "demo" ? { id: "tripwire-demo-1", appName: "Claude Code", destination: "Direct Venice", secretKinds: ["OpenAI API Key", "Env Secret"], canRerouteLocal: true, timeoutSeconds: 12 } satisfies T.TripwirePromptEvent : undefined;
  if (eventName === "cloak://permission-prompt") return cfg.dataset === "worst" ? { promptId: "perm-worst-1", appId: "app-worst-1", appName: "Christopher Alexander Montgomery III — Benachrichtigungseinstellungen MCP Agent", scope: "read_ai_profile", scopeTitle: "Paramètres de confidentialité et de sécurité — Read Portable AI Profile & Local Notes", detail: `Requesting full access to ${LONG_URL} and ${osPath(cfg.os, LONG_FILE_PDF)} on behalf of ${LONG_EMAIL}. ${LONG_DESC.slice(0, 620)}`, timeoutSeconds: 1284 } satisfies T.ContextPermissionPrompt : cfg.dataset === "one" ? { promptId: "perm-one-1", appId: "app-one-1", appName: "J", scope: "read_library_files", scopeTitle: "Read 1 folder", detail: "Read 1 file", timeoutSeconds: 5 } satisfies T.ContextPermissionPrompt : cfg.dataset === "demo" ? { promptId: "perm-demo-1", appId: "app-demo-1", appName: "Claude Code", scope: "read_ai_profile", scopeTitle: "Read Portable AI Profile", detail: "Requesting approved Portable AI Profile categories via local MCP door.", timeoutSeconds: 25 } satisfies T.ContextPermissionPrompt : undefined;
  return undefined;
}

function buildNetworkTelemetry(cfg: PreviewConfig): T.NetworkTelemetrySnapshotDto {
  const bk = cfg.os === "windows" ? "Windows IP Helper" : "Linux /proc/net";
  if (cfg.dataset === "empty") return { ...IDLE_NETWORK_TELEMETRY, watcherActive: true, backend: bk, policyProfile: "localOnly" };
  if (cfg.dataset === "worst") return { uploadBps: 12_845_678_901, downloadBps: 98_765_432_100, torUploadBps: 8_400_000_000, torDownloadBps: 45_200_000_000, directUploadBps: 4_445_678_901, directDownloadBps: 53_565_432_100, totalUploadBytes: 12_845_000_000_000, totalDownloadBytes: 98_765_000_000_000, torTotalUploadBytes: 8_000_000_000_000, torTotalDownloadBytes: 40_000_000_000_000, directTotalUploadBytes: 4_845_000_000_000, directTotalDownloadBytes: 58_765_000_000_000, txHistory: [12, 48, 95, 1284, 512, 999, 1024, 2048, 4096, 12840, 8192, 65536], rxHistory: [90, 210, 440, 12840, 6400, 9900, 14000, 22000, 18000, 45000, 32000, 98765], torState: "on", cloudTorRunning: true, walletTorRunning: true, policyProfile: "anonCloud", verdict: "torOnlyDirectLeak", anomalyMessage: `Direct clearnet socket detected from bartholomew-enterprise-agent-daemon.exe to ${LONG_URL} while Tor-only policy is active.`, watcherActive: true, backend: cfg.os === "windows" ? "Windows GetExtendedTcpTable (ETW)" : "Linux /proc/net/tcp + Landlock", processes: Array.from({ length: 12 }, (_, i) => ({ pid: 4000 + i, name: i === 0 ? "regents-cloak-tor-enterprise-daemon-worker-v0.9.4" : i === 1 ? "Đặng-Thị-Ngọc-Hân-llama-server" : `worker-${i}-benachrichtigungseinstellungen`, isTor: i % 2 === 0, uploadBps: 1_284_000 * (i + 1), downloadBps: 9_876_543 * (i + 1), totalUpload: 128_400_000 * (i + 1), totalDownload: 987_654_321 * (i + 1) })), externalSockets: Array.from({ length: 12 }, (_, i) => ({ pid: 4000 + i, processName: i === 0 ? "bartholomew-agent-service-northwind" : `proc-${i}`, remoteAddress: i === 0 ? "2001:0db8:85a3:0000:0000:8a2e:0370:7334" : `198.51.100.${i + 10}`, remotePort: 443 + i, isTor: i % 3 === 0 })) };
  if (cfg.dataset === "one") return { ...IDLE_NETWORK_TELEMETRY, uploadBps: 1, downloadBps: 1, torUploadBps: 1, torDownloadBps: 1, totalUploadBytes: 1, totalDownloadBytes: 1, torTotalUploadBytes: 1, torTotalDownloadBytes: 1, txHistory: [1], rxHistory: [1], torState: "on", cloudTorRunning: true, policyProfile: "privateCloud", verdict: "torActive", watcherActive: true, backend: bk, processes: [{ pid: 101, name: "tor", isTor: true, uploadBps: 1, downloadBps: 1, totalUpload: 1, totalDownload: 1 }], externalSockets: [{ pid: 101, processName: "tor", remoteAddress: "198.51.100.1", remotePort: 9001, isTor: true }] };
  return { ...IDLE_NETWORK_TELEMETRY, uploadBps: 18_400, downloadBps: 142_800, torUploadBps: 18_400, torDownloadBps: 142_800, totalUploadBytes: 4_200_000, totalDownloadBytes: 38_500_000, torTotalUploadBytes: 4_200_000, torTotalDownloadBytes: 38_500_000, txHistory: [4, 12, 9, 18, 22, 14, 18], rxHistory: [40, 88, 120, 95, 160, 142, 138], torState: "on", cloudTorRunning: true, policyProfile: "privateCloud", verdict: "torActive", watcherActive: true, backend: bk, processes: [{ pid: 4120, name: "tor", isTor: true, uploadBps: 18_400, downloadBps: 142_800, totalUpload: 4_200_000, totalDownload: 38_500_000 }, { pid: 4218, name: "llama-server", isTor: false, uploadBps: 0, downloadBps: 0, totalUpload: 0, totalDownload: 0 }], externalSockets: [{ pid: 4120, processName: "tor", remoteAddress: "198.51.100.42", remotePort: 443, isTor: true }] };
}

function buildSpendReceipts(cfg: PreviewConfig): T.SpendReceiptDto[] {
  if (cfg.dataset === "empty") return [];
  if (cfg.dataset === "one") return [{ id: "rcpt-1", timestamp: NOW_ISO, service: "Venice", provider: "venice", network: "base", asset: "USDC", fundingKind: "walletPayment", costSource: "reported", leavesThisPc: "1 message", authorizedMaxMicroUsd: 1_000_000, actualChargeMicroUsd: 100_000, railLabel: "Venice", usageDetailSummary: "1 token", status: "settled" }];
  if (cfg.dataset === "demo") return [
    { id: "rcpt-d1", timestamp: AGO_2H, service: "NEAR TEE · DeepSeek-V3.1", provider: "near", network: "near", asset: "USD", fundingKind: "accountCredit", costSource: "reported", leavesThisPc: "Scrubbed prompt over TLS", authorizedMaxMicroUsd: 250_000, actualChargeMicroUsd: 42_500, railLabel: "NEAR AI Cloud", usageDetailSummary: "1,420 in / 680 out", status: "settled" },
    { id: "rcpt-d2", timestamp: NOW_ISO, service: "Direct Venice · Qwen3-235B", provider: "venice", network: "base", asset: "DIEM", fundingKind: "accountCredit", costSource: "reported", leavesThisPc: "Reworded prompt via Tor", authorizedMaxMicroUsd: 150_000, actualChargeMicroUsd: 18_000, diemCreditsMicroUsd: 18_000, railLabel: "Venice DIEM", usageDetailSummary: "910 in / 420 out", status: "settled" },
  ];
  const base: T.SpendReceiptDto[] = [
    { id: "rcpt-w1", timestamp: FUTURE_3D, service: `Direct Venice · ${LONG_MODEL_ID}`, provider: "venice", network: "base", asset: "USDC", fundingKind: "walletPayment", costSource: "reported", leavesThisPc: `Unbreakable destination ${LONG_URL} sent for ${LONG_EMAIL}`, authorizedMaxMicroUsd: 12_345_678_900_000, actualChargeMicroUsd: 12_345_678_900_000, diemCreditsMicroUsd: 1_284_500_000, railLabel: "Paramètres de confidentialité et de sécurité · Benachrichtigungseinstellungen", usageDetailSummary: "1,284,000 in / 999,999 out · cached", status: "settled" },
    { id: "rcpt-w2", timestamp: EPOCH_ISO, service: "Đặng Thị Ngọc Hân · Surplus Marketplace (Zero Data Retention)", provider: "surplus", network: "base", asset: "USDC", fundingKind: "walletPayment", costSource: "estimated", leavesThisPc: XSS_LITERAL, authorizedMaxMicroUsd: 500_000, actualChargeMicroUsd: -42_500_000, railLabel: "Surplus x402 Permit2", usageDetailSummary: "0.30000000000000004 USD", status: "uncertain" },
    { id: "rcpt-w3", timestamp: BAD_ISO, service: "نور الهدى عبد الرحمن · Boundless Tempo", provider: "tempo", network: "tempo", asset: "USDC.e", fundingKind: "walletPayment", costSource: "unknown", leavesThisPc: "a@b.test", authorizedMaxMicroUsd: 0, actualChargeMicroUsd: null, railLabel: "Tempo MPP", usageDetailSummary: null, status: "unresolved" },
    ...Array.from({ length: cfg.dataset === "huge" ? 120 : 10 }, (_, i) => ({ id: `rcpt-w-${i + 4}`, timestamp: AGO_12D, service: `OpenRouter ZDR · model-variant-${i + 4}`, provider: "openrouter", network: "usd", asset: "USD", fundingKind: "accountCredit" as const, costSource: "reported" as const, leavesThisPc: "Scrubbed", authorizedMaxMicroUsd: 250_000, actualChargeMicroUsd: 12_500 * (i + 1), railLabel: "OpenRouter", usageDetailSummary: `${1284 + i} tokens`, status: i % 3 === 0 ? "settled" : i % 3 === 1 ? "estimated" : "failed" })),
  ];
  return base;
}

function buildAppState(cfg: PreviewConfig): T.AppStateSnapshot {
  const receipts = buildSpendReceipts(cfg);
  const emptySpend: T.SpendSnapshot = { spentTodayMicroUsd: 0, reservedMicroUsd: 0, spentThisMonthMicroUsd: 0, reservedThisMonthMicroUsd: 0, corruptLedgerReason: null, quarantinedFile: null, recentReceipts: [] };
  const spendSnapshot: T.SpendSnapshot = cfg.dataset === "empty" ? emptySpend : cfg.dataset === "one" ? { spentTodayMicroUsd: 100_000, reservedMicroUsd: 10_000, spentThisMonthMicroUsd: 100_000, reservedThisMonthMicroUsd: 10_000, corruptLedgerReason: null, quarantinedFile: null, recentReceipts: receipts } : cfg.dataset === "demo" ? { spentTodayMicroUsd: 60_500, reservedMicroUsd: 0, spentThisMonthMicroUsd: 4_820_000, reservedThisMonthMicroUsd: 120_000, corruptLedgerReason: null, quarantinedFile: null, recentReceipts: receipts } : { spentTodayMicroUsd: 12_345_678_900_000, reservedMicroUsd: 987_654_321, spentThisMonthMicroUsd: 12_345_678_900_000, reservedThisMonthMicroUsd: 1_284_000_000, corruptLedgerReason: `Corrupt spend journal checksum mismatch at ${osPath(cfg.os, "ledger/spend-journal-2026-12-09-corrupted-backup-0001.jsonl")}`, quarantinedFile: osPath(cfg.os, "ledger/quarantine/spend-2026-12-09.jsonl.bak"), recentReceipts: receipts };

  const projectProfiles: T.ProjectProfileDto[] = cfg.dataset === "empty" ? [] : cfg.dataset === "one" ? [{ id: "proj-1", name: "Jo", approvedFolders: ["rag-1"], privateTerms: "Orion", route: "local", doorModelOverride: "", localNotes: "One short note.", createdAt: NOW_ISO, updatedAt: NOW_ISO }] : cfg.dataset === "demo" ? [
    { id: "proj-d1", name: "Q4 Architecture Review", approvedFolders: ["rag-d1"], privateTerms: "ProjectOrion, AcmeInternal", route: "local", doorModelOverride: "", localNotes: "Keep design docs strictly local.", createdAt: AGO_2H, updatedAt: NOW_ISO },
    { id: "proj-d2", name: "Client Contract Audit", approvedFolders: ["rag-d1", "rag-d2"], privateTerms: "Northwind", route: "near", doorModelOverride: "deepseek-ai/DeepSeek-V3.1", localNotes: "Mask all client names before cloud review.", createdAt: AGO_12D, updatedAt: AGO_2H },
  ] : [
    { id: "proj-w1", name: LONG_PROJECT_NAME, approvedFolders: ["rag-w1", "rag-w2"], privateTerms: `${LONG_EMAIL}, ${XSS_LITERAL}, Benachrichtigungseinstellungen`, route: "venice", doorModelOverride: LONG_MODEL_ID, localNotes: LONG_DESC.slice(0, 1500), createdAt: EPOCH_ISO, updatedAt: FUTURE_3D },
    { id: "proj-w2", name: "Đặng Thị Ngọc Hân · نور الهدى عبد الرحمن · 👩🏽‍💻 Priya", approvedFolders: ["rag-w1"], privateTerms: "🦊 Fox, María José de la Cruz y Fernández", route: "local", doorModelOverride: "", localNotes: "Line one\nLine two\n" + LONG_URL, createdAt: TZ_EDGE_ISO, updatedAt: BAD_ISO },
    { id: "proj-w3", name: "J", approvedFolders: [], privateTerms: "", route: "keepCurrent", doorModelOverride: "", localNotes: "", createdAt: AGO_3Y, updatedAt: AGO_12D },
  ];

  return {
    securityProfile: cfg.dataset === "empty" ? "localOnly" : "privateCloud",
    firewallLevel: cfg.dataset === "worst" ? "custom" : "standard",
    firewallCustomHighlights: cfg.dataset === "worst" ? ["Neural PII fail-closed enabled", `Custom terms: ${LONG_EMAIL}`, "Benachrichtigungseinstellungen — Paramètres de confidentialité et de sécurité", XSS_LITERAL] : [],
    doorPort: 8742, door: { state: "open", port: 8742 }, doorPaused: false,
    firewallSnapshot: { securityProfile: cfg.dataset === "empty" ? "localOnly" : "privateCloud", blockSecrets: true, tripwireHud: true, maskEntities: true, neuralPiiFailurePolicyIsBlock: true, rewriteMode: "review", tokenTor: true, nearTor: cfg.dataset === "worst", nearRequireSignature: true, cover: true, clipboardSecretGuard: cfg.dataset === "worst", boundlessAttribution: false },
    defaultRoute: cfg.dataset === "worst" ? "venice" : "local",
    defaultModel: cfg.dataset === "worst" ? LONG_MODEL_ID : "inkling-mini",
    localServerUrl: cfg.dataset === "worst" ? "http://127.0.0.1:11434/v1/workspaces/northwind-enterprise-local-gateway" : cfg.dataset === "demo" ? "http://127.0.0.1:11434/v1" : null,
    doorModel: cfg.dataset === "worst" ? LONG_MODEL_ID : "cloak-local",
    smartAutoFailover: cfg.dataset === "worst",
    chatModels: cfg.dataset === "worst" ? { venice: LONG_MODEL_ID, near: "deepseek-ai/DeepSeek-V3.1-Terminus-Enterprise-Confidential-Compute-TEE-2026" } : {},
    privateWords: cfg.dataset === "worst" ? `Aleksandra Wiśniewska-Kowalczyk\n${LONG_EMAIL}\nĐặng Thị Ngọc Hân\n${XSS_LITERAL}` : cfg.dataset === "demo" ? "ProjectOrion\nNorthwind" : "",
    localVoiceAutoSpeak: false, localUseDownloadedVoice: false, neuralPii: cfg.dataset === "worst", responseEffort: "medium", welcomed: true, completedCodingAgentQuickstart: cfg.dataset !== "empty",
    veniceAllTiers: cfg.dataset === "worst", venicePays: cfg.dataset === "worst" ? "wallet" : "key", proofFreshness: "tenMinutes", freeMemory: "twoMinutes",
    quickBarShortcut: cfg.dataset === "worst" ? "Ctrl+Alt+Shift+Super+Space" : "Alt+Space",
    quickBarRefusal: cfg.dataset === "worst" ? `Global shortcut Alt+Space is already claimed by Benachrichtigungseinstellungen-Daemon (${osPath(cfg.os, "bin/hotkey-manager")}).` : null,
    checkUpdatesAutomatically: true, updateAvailable: cfg.dataset === "worst" ? "0.9.5-rc.12+20261209.enterprise.signed" : null, unfilteredLocal: false,
    projectProfiles, activeProjectId: projectProfiles[0]?.id ?? null, nearShareTraces: cfg.dataset === "worst",
    localUseMemory: true, localSyncHermesMemory: false, localShareMachineInfo: false,
    walletTermsAccepted: cfg.dataset !== "empty", walletTermsAcceptedAt: cfg.dataset !== "empty" ? AGO_12D : null,
    anonFundsTermsAccepted: true, anonFundsTermsAcceptedAt: AGO_12D,
    spendSnapshot, platform: cfg.os, autoWithdrawBeforeExpiry: cfg.dataset === "worst",
    spendPolicy: { enabled: true, dailyLimitMicroUsd: cfg.dataset === "worst" ? 12_345_678_900_000 : 10_000_000, monthlyLimitMicroUsd: cfg.dataset === "worst" ? 99_999_999_900_000 : 100_000_000, perCallLimitMicroUsd: 500_000, allowedNetworks: ["base", "tempo", "ethereum", "arc"] },
    surplusPrivacyLevel: "zero_retention", surplusRequireZdr: true, surplusTrustedOnly: true, surplusRouteObjective: "price", surplusMinDiscountPct: cfg.dataset === "worst" ? 15 : null,
    surplusProviderPin: cfg.dataset === "worst" ? "northwind-enterprise-confidential-inference-provider-eu-central-1.example.com" : null,
    surplusMaxTurnMicroUSD: 250_000, surplusPreferPermit2Upto: cfg.dataset === "worst",
    surplusUncertainPayment: cfg.dataset === "worst" ? { address: "0x71C7656EC7ab88b098defB751B7401B5f6d8976F", beforeUsdcMicroUsd: 12_345_678_900_000, amountMicroUsd: 425_000, expiresAtUnix: Math.floor(Date.now() / 1000) + 1800, scheme: "upto", nonce: "9f8e7d6c-5b4a-4c3d-8e2f-1a0b9c8d7e6f" } : null,
    veniceUncertainTopUp: cfg.dataset === "worst" ? { amountMicroUsd: 25_000_000, beforeUsdcMicroUsd: 120_000_000, beforeCreditMicroUsd: 1_500_000 } : null,
    localUseAiProfile: true, orbioTor: false,
    trayCreditGlance: cfg.dataset === "empty" ? null : cfg.dataset === "one" ? { kind: "veniceDiem", tone: "green", headline: "1.00 DIEM", detail: "1 day left", actionLabel: "Open" } : cfg.dataset === "worst" ? { kind: "zkapiExpiry", tone: "red", headline: "zkAPI deposit expires in 1,284 hours — Paramètres de confidentialité et de sécurité", detail: `Auto-withdraw queued for ${LONG_EMAIL} (${osPath(cfg.os, "zkapi/note-0001.bin")})`, actionLabel: "Benachrichtigungseinstellungen" } : { kind: "veniceDiem", tone: "green", headline: "$14.20 Venice DIEM ready", detail: "Next epoch resets in 6h", actionLabel: "Top up" },
  };
}

function buildChats(cfg: PreviewConfig): SavedChats {
  if (cfg.dataset === "empty") return { saving: true, chats: [] };
  const makeMsg = (id: string, role: "user" | "assistant", text: string, extra: Partial<ChatMessage> = {}): ChatMessage => ({
    id, role, text, route: cfg.dataset === "worst" ? "venice" : "local", model: cfg.dataset === "worst" ? LONG_MODEL_ID : "inkling-mini", ...extra,
  });
  if (cfg.dataset === "one") {
    return { saving: true, chats: [{ id: "chat-one-1", created: Date.now() - 60_000, continuedFrom: null, unreadable: false, messages: [makeMsg("m1", "user", "Summarize 1 file."), makeMsg("m2", "assistant", "Reviewed 1 file with 1 finding.", { restoredCount: 1, entitiesMasked: 1, costMicroUsd: 100_000, tokens: { input: 1, output: 1 }, guarantees: ["Local only"] })] }] };
  }
  if (cfg.dataset === "demo") {
    return {
      saving: true, chats: [
        { id: "chat-d1", created: Date.now() - 1800_000, continuedFrom: null, unreadable: false, messages: [
          makeMsg("dm1", "user", "Summarize the Q4 security architecture review for our team.", { attachments: [{ id: "att-d1", name: "architecture-q4.md", truncated: false, kind: "text", detail: "4.2 KB" }] }),
          makeMsg("dm2", "assistant", "Here are the three main recommendations:\n\n1. Route all paid cloud inference through Tor.\n2. Keep client contracts inside the local RAG index.\n3. Require hardware attestation before sending code diffs.", { tokens: { input: 340, output: 120 }, guarantees: ["Ran locally on this PC", "0 bytes sent externally"] }),
        ] },
        { id: "chat-d2", created: Date.now() - 86_400_000, continuedFrom: null, unreadable: false, messages: [makeMsg("dm3", "user", "Check Venice DIEM rates for Qwen3-235B."), makeMsg("dm4", "assistant", "Qwen3-235B is available via Direct Venice with zero data retention.", { route: "venice", model: "qwen3-235b", costMicroUsd: 18_000 })] },
      ],
    };
  }
  const worstChat = {
    id: "chat-w1", created: Date.now() - 300_000, continuedFrom: { id: "chat-w0", title: `Continued from ${LONG_PROJECT_NAME} · ${LONG_URL}` }, unreadable: false,
    messages: [
      makeMsg("wm1", "user", `Please email ${LONG_EMAIL} about ${LONG_URL} and attach ${LONG_FILE_PDF}.\n\nLiteral escaping check: ${XSS_LITERAL}\nVietnamese: Đặng Thị Ngọc Hân · Arabic RTL: نور الهدى عبد الرحمن · Emoji: 👩🏽‍💻 Priya & 🦊 Fox`, {
        reworded: `Please email [EMAIL_1] about [URL_1] and attach [FILE_1].`,
        attachments: [
          { id: "att-w1", name: LONG_FILE_PDF, truncated: true, kind: "pdf", detail: "1,284 pages · Benachrichtigungseinstellungen" },
          { id: "att-w2", name: LONG_FILE_IMG, truncated: false, kind: "image", detail: "4000×200 panorama" },
        ],
      }),
      makeMsg("wm2", "assistant", `Reviewed for **Aleksandra Wiśniewska-Kowalczyk** and **Christopher Alexander Montgomery III**.\n\n- Unbreakable link: ${LONG_URL}\n- Contact: \`${LONG_EMAIL}\`\n- Literal HTML/Markdown test: \`<script>alert(1)</script> &amp; **bold**\`\n- Total budget: $12,345,678.90 (0.30000000000000004 rounding test)\n\n| Member | Email | Status | Amount |\n| --- | --- | --- | --- |\n| Đặng Thị Ngọc Hân | ${LONG_EMAIL} | Invitation expired 12 days ago | $12,345,678.90 |\n| نور الهدى عبد الرحمن | a@b.test | Active | -$42.50 |`, {
        route: "venice", model: LONG_MODEL_ID, costMicroUsd: 12_345_678_900_000, restoredCount: 1284, entitiesMasked: 1284, tokens: { input: 128_400, output: 64_200 },
        attestationSummary: "NVIDIA H100 Confidential Computing TEE + ML-KEM-768 hybrid TLS verified (9f8e7d6c-5b4a-4c3d-8e2f-1a0b9c8d7e6f)",
        degradedPrivacyReason: "Neural PII detector unavailable; fell back to deterministic regex scrub for 1,284 entities.",
        citations: [
          { relativePath: `Northwind-Holdings/Legal/2026/Q3/${LONG_FILE_PDF}`, citation: "page-1284-section-4.2.1-confidential", snippet: `${LONG_URL} — Đặng Thị Ngọc Hân signed the Benachrichtigungseinstellungen addendum.` },
          { relativePath: "a/b.md", citation: "L1", snippet: "Jo" },
        ],
        guarantees: ["Encrypted end to end", "Routed via Tor", "Zero Data Retention", "Masked 1,284 entities", "Hardware TEE verified", "Prompt reworded locally", "No local notes leaked", "Pinned TLS root", "ML-KEM-768 PQC", "Signed receipt", LONG_TAG, "Paramètres de confidentialité et de sécurité"],
        sentRequest: { turnId: "turn-w1", sentAt: BAD_ISO, route: "venice", model: LONG_MODEL_ID, destination: LONG_URL, viaTor: true, message: `Scrubbed payload for ${LONG_EMAIL} with ${LONG_URL}`, rewrittenLocally: true, maskedCount: 1284, secretsScrubbed: 42, secretKinds: ["Stripe Production Restricted Key", "AWS IAM Session Token"], earlierMessages: 1284, noteFiles: [LONG_FILE_PDF, LONG_FILE_IMG], spendingMethod: "Direct Venice Wallet", spendingDetail: "$12,345,678.90 max hold via Permit2" },
        nearSignature: { state: "modelVerified", completion: "9f8e7d6c5b4a4c3d8e2f1a0b9c8d7e6f9f8e7d6c5b4a4c3d8e2f1a0b9c8d7e6f", algorithm: "ECDSA-secp256k1-TEE", signerKey: "0x04a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f90", requestHash: "sha256:9f8e7d6c5b4a4c3d8e2f1a0b9c8d7e6f0123456789abcdef", responseHash: "sha256:fedcba9876543210f6e7d8c9b0a1f2e8d3c4a5b6c7d8e9f0" },
        surplusReceipt: { requestedModel: LONG_MODEL_ID, actualModel: "deepseek-ai/DeepSeek-V3.1-Fallback-Seller-Enterprise", provider: "northwind-enterprise-confidential-inference-provider.example.com", providerFamily: "confidential-gpu-cluster", requestId: "req_9f8e7d6c-5b4a-4c3d-8e2f-1a0b9c8d7e6f-northwind", routingDecisionMs: 12840, costUsd: "12345678.900000001", discountPct: 42.5, paymentScheme: "upto", modelMismatch: true },
      }),
    ],
  };
  const extraChats = [
    { id: "chat-w2", created: Date.now() - 600_000, continuedFrom: null, unreadable: false, messages: [makeMsg("wm3", "user", "   ")] }, // whitespace-only -> empty chatTitle!
    { id: "chat-w3", created: Date.now() - 900_000, continuedFrom: null, unreadable: false, messages: [makeMsg("wm4", "user", `Đặng Thị Ngọc Hân — ${LONG_EMAIL} — Benachrichtigungseinstellungen`)] },
    { id: "chat-w4", created: Date.now() - 1200_000, continuedFrom: null, unreadable: false, messages: [makeMsg("wm5", "user", "نور الهدى عبد الرحمن · مراجعة إعدادات الخصوصية")] },
    { id: "chat-w5", created: Date.now() - 1500_000, continuedFrom: null, unreadable: false, messages: [makeMsg("wm6", "user", "🦊 Fox & 👩🏽‍💻 Priya — J")] },
    { id: "chat-w6", created: Date.now() - 1800_000, continuedFrom: null, unreadable: true, messages: [] },
  ];
  if (cfg.dataset === "huge") {
    const bulk = Array.from({ length: 1284 }, (_, i) => ({
      id: `chat-huge-${i}`, created: Date.now() - (i + 10) * 60_000, continuedFrom: null, unreadable: false,
      messages: [makeMsg(`hm-${i}`, "user", i % 5 === 0 ? `Aleksandra Wiśniewska-Kowalczyk · Thread #${i + 1} (${LONG_EMAIL})` : `Workspace thread #${i + 1} — Q3 review notes`)],
    }));
    return { saving: true, chats: [worstChat, ...extraChats, ...bulk] };
  }
  return { saving: true, chats: [worstChat, ...extraChats] };
}

function buildModels(cfg: PreviewConfig): T.GgufCatalogSnapshotDto {
  const dir = osPath(cfg.os, "Cloak/Models/Enterprise-Quantized-GGUF-Archive");
  if (cfg.dataset === "empty") return { gpuBackend: "cpu", modelsDir: dir, llamaServerAvailable: false, memoryGb: 16, freeDiskBytes: 0, models: [], activeDownloads: [] };
  if (cfg.dataset === "one") return {
    gpuBackend: "vulkan", modelsDir: dir, llamaServerAvailable: true, memoryGb: 16, freeDiskBytes: 1_073_741_824, activeDownloads: ["inkling-mini"],
    models: [{ id: "inkling-mini", name: "Inkling Mini", role: "Everyday", quant: "Q4_K_M", repo: "regents-ai/inkling-mini", filename: "inkling-mini.gguf", downloadGb: 1.0, workingMemoryGb: 2.0, needsMemoryGb: 4, testedContext: "8K", capabilities: ["Chat"], hasVisionMmproj: false, recommended: true, installed: true, downloadedBytes: 1_073_741_824, totalBytes: 1_073_741_824, sha256Prefix: "e3b0c44298fc", unfiltered: null, pinned: true, hardwareRecommended: true }],
  };
  if (cfg.dataset === "demo") return {
    gpuBackend: cfg.os === "windows" ? "vulkan" : "cuda", modelsDir: dir, llamaServerAvailable: true, memoryGb: 32, freeDiskBytes: 184_000_000_000, activeDownloads: [],
    models: [
      { id: "inkling-mini", name: "Inkling Mini 4B", role: "everyday", quant: "Q4_K_M", repo: "regents-ai/inkling-mini", filename: "inkling-mini-q4_k_m.gguf", downloadGb: 2.6, workingMemoryGb: 3.4, needsMemoryGb: 6, testedContext: "32K", capabilities: ["Chat", "Tools", "Vision"], hasVisionMmproj: true, recommended: true, installed: true, downloadedBytes: 2_791_728_742, totalBytes: 2_791_728_742, sha256Prefix: "a1b2c3d4e5f6", unfiltered: null, pinned: true, hardwareRecommended: true },
      { id: "qwen4-35b-a3b-ud-q3", name: "Qwen4 35B-A3B (Vision · MoE)", role: "everyday", quant: "35B sparse MoE / 3B active + vision projector (32 GB+ RAM).", repo: "unsloth/Qwen4-35B-A3B-GGUF", filename: "Qwen4-35B-A3B-UD-Q3_K_XL.gguf", downloadGb: 18.8, workingMemoryGb: 21.5, needsMemoryGb: 28, testedContext: "32k", capabilities: ["Photos", "Text chat", "Coding tools", "MoE", "Thinking depth"], hasVisionMmproj: true, recommended: false, installed: false, downloadedBytes: 0, totalBytes: 20_186_346_291, sha256Prefix: null, unfiltered: null, hardwareRecommended: true },
      { id: "qwen3-14b", name: "Qwen3 14B Instruct", role: "codingTools", quant: "Q4_K_M", repo: "Qwen/Qwen3-14B-GGUF", filename: "qwen3-14b-q4_k_m.gguf", downloadGb: 9.1, workingMemoryGb: 11.2, needsMemoryGb: 16, testedContext: "32K", capabilities: ["Coding", "Reasoning", "Tools"], hasVisionMmproj: false, recommended: true, installed: false, downloadedBytes: 0, totalBytes: 9_771_050_598, sha256Prefix: null, unfiltered: null, hardwareRecommended: true },
    ],
  };
  const worstModels: T.GgufModelStatusDto[] = [
    { id: "qwen3-32b-enterprise-q4km", name: `Đặng Thị Ngọc Hân · ${LONG_MODEL_ID}`, role: "Senior Product Design Engineer, Platform Infrastructure — Benachrichtigungseinstellungen", quant: "IQ4_XS-imatrix-experimental-2026", repo: "northwind-industries-holdings/deepseek-r1-distill-qwen-32b-gguf", filename: "deepseek-r1-distill-qwen-32b-instruct-q4_k_m-2026-12-09-final-v12.gguf", downloadGb: 1284.5, workingMemoryGb: 142.33333333, needsMemoryGb: 128.5, testedContext: "1,048,576 tokens", capabilities: ["Chat", "Coding", "Reasoning", "Vision", "Tools", "Audio", "Long Context", "Structured JSON", "Function Calling", LONG_TAG, "Paramètres de confidentialité et de sécurité", "Benachrichtigungseinstellungen"], hasVisionMmproj: true, recommended: true, installed: true, downloadedBytes: 12_840_000_000, totalBytes: 24_900_000_000, sha256Prefix: "9f8e7d6c5b4a4c3d8e2f1a0b9c8d7e6f9f8e7d6c5b4a4c3d", unfiltered: { id: "unfiltered-1", repo: "northwind/unfiltered-adapter", totalBytes: 1_284_000_000, downloadedBytes: 642_000_000, installed: false }, pinned: true, hardwareRecommended: true, isUserOverride: true },
    { id: "specialist-1", name: "نور الهدى عبد الرحمن · Specialist Arabic/CJK Model (王秀英)", role: "Specialist", quant: "Q8_0", repo: "example/specialist-gguf", filename: LONG_FILE_PDF.replace(".pdf", ".gguf"), downloadGb: Number.NaN, workingMemoryGb: 0.30000000000000004, needsMemoryGb: 1, testedContext: "4K", capabilities: ["Multilingual", XSS_LITERAL], hasVisionMmproj: false, recommended: false, installed: false, downloadedBytes: 0, totalBytes: 0, sha256Prefix: null, unfiltered: null },
  ];
  return { gpuBackend: cfg.os === "windows" ? "vulkan-nvidia-rtx-5090-enterprise" : "rocm-amd-radeon-rx-9070-xt", modelsDir: dir, llamaServerAvailable: true, memoryGb: 128.5, freeDiskBytes: 12_845_678_901_234, models: worstModels, activeDownloads: ["qwen3-32b-enterprise-q4km"] };
}

function buildApps(cfg: PreviewConfig): T.ConnectedAppDto[] {
  if (cfg.dataset === "empty") return [];
  if (cfg.dataset === "one") return [{ id: "app-1", name: "Jo", keyPrefix: "clk_1", route: "local", effectiveRoute: "local", localOnly: true, modelOverride: null, allowedAlternatives: [], paused: false, pinned: true, spentTodayMicroUsd: 0, reservedTodayMicroUsd: 0, spentThisMonthMicroUsd: 0, reservedThisMonthMicroUsd: 0, dailyLimitMicroUsd: 1_000_000, monthlyLimitMicroUsd: null, perRequestLimitMicroUsd: null, projectId: "proj-1", createdAt: NOW_ISO, requests: 1, lastUsed: NOW_ISO }];
  if (cfg.dataset === "demo") return [
    { id: "app-d1", name: "Claude Code", keyPrefix: "clk_cc42", route: "near", effectiveRoute: "near", localOnly: false, modelOverride: null, allowedAlternatives: ["venice"], paused: false, pinned: true, spentTodayMicroUsd: 42_500, reservedTodayMicroUsd: 0, spentThisMonthMicroUsd: 1_850_000, reservedThisMonthMicroUsd: 0, dailyLimitMicroUsd: 5_000_000, monthlyLimitMicroUsd: 50_000_000, perRequestLimitMicroUsd: 250_000, projectId: "proj-d1", createdAt: AGO_2H, requests: 14, lastUsed: AGO_2H },
    { id: "app-d2", name: "Custom Script", keyPrefix: "clk_cur9", route: "local", effectiveRoute: "local", localOnly: true, modelOverride: "inkling-mini", allowedAlternatives: [], paused: false, pinned: true, spentTodayMicroUsd: 0, reservedTodayMicroUsd: 0, spentThisMonthMicroUsd: 0, reservedThisMonthMicroUsd: 0, dailyLimitMicroUsd: null, monthlyLimitMicroUsd: null, perRequestLimitMicroUsd: null, projectId: null, createdAt: AGO_12D, requests: 0, lastUsed: null },
  ];
  const base: T.ConnectedAppDto[] = [
    { id: "app-w1", name: `Aleksandra Wiśniewska-Kowalczyk — ${LONG_EMAIL}`, keyPrefix: "clk_9f8e7d6c5b4a", route: "venice", effectiveRoute: "venice", localOnly: false, modelOverride: LONG_MODEL_ID, allowedAlternatives: ["near", "surplus", "openrouter"], paused: false, pinned: true, spentTodayMicroUsd: 12_345_678_900_000, reservedTodayMicroUsd: 420_000, spentThisMonthMicroUsd: 12_345_678_900_000, reservedThisMonthMicroUsd: 1_000_000, dailyLimitMicroUsd: 12_345_678_900_000, monthlyLimitMicroUsd: 99_999_999_900_000, perRequestLimitMicroUsd: 500_000, projectId: "proj-w1", createdAt: FUTURE_3D },
    { id: "app-w2", name: `Đặng Thị Ngọc Hân · Benachrichtigungseinstellungen · ${XSS_LITERAL}`, keyPrefix: "clk_vn01", route: "local", effectiveRoute: "local", localOnly: true, modelOverride: null, allowedAlternatives: [], paused: true, pinned: true, spentTodayMicroUsd: 0, reservedTodayMicroUsd: 0, spentThisMonthMicroUsd: 0, reservedThisMonthMicroUsd: 0, dailyLimitMicroUsd: null, monthlyLimitMicroUsd: null, perRequestLimitMicroUsd: null, projectId: "proj-w2", createdAt: EPOCH_ISO },
    { id: "app-w3", name: "J", keyPrefix: "clk_j", route: null, effectiveRoute: "local", localOnly: false, modelOverride: null, allowedAlternatives: [], paused: false, pinned: false, spentTodayMicroUsd: 0, reservedTodayMicroUsd: 0, spentThisMonthMicroUsd: 0, reservedThisMonthMicroUsd: 0, dailyLimitMicroUsd: null, monthlyLimitMicroUsd: null, perRequestLimitMicroUsd: null, projectId: null, createdAt: BAD_ISO },
  ];
  if (cfg.dataset === "huge") {
    return [...base, ...Array.from({ length: 1050 }, (_, i) => ({ id: `app-h-${i}`, name: `Connected Agent #${i + 1} (${i % 2 ? "WSL2" : "Local"})`, keyPrefix: `clk_${String(i).padStart(4, "0")}`, route: "local" as const, effectiveRoute: "local" as const, localOnly: i % 2 === 0, modelOverride: null, allowedAlternatives: [], paused: i % 7 === 0, pinned: i < 25, spentTodayMicroUsd: i * 1_000, reservedTodayMicroUsd: 0, spentThisMonthMicroUsd: i * 10_000, reservedThisMonthMicroUsd: 0, dailyLimitMicroUsd: 5_000_000, monthlyLimitMicroUsd: null, perRequestLimitMicroUsd: null, projectId: null, createdAt: AGO_2H }))];
  }
  return base;
}

function buildActivity(cfg: PreviewConfig): T.ActivityEntryDto[] {
  if (cfg.dataset === "empty") return [];
  if (cfg.dataset === "one") return [{ id: "act-1", timestamp: NOW_ISO, appName: "Jo", route: "local", model: "inkling-mini", status: "blocked", secretsBlocked: 1, entitiesMasked: 1, secretKinds: ["API Key"], costMicroUsd: 0, summary: "Blocked 1 secret", destinationHost: "127.0.0.1", privacyMode: "Local", signatureStatus: null, redactedWirePreview: '{"prompt":"[REDACTED]"}' }];
  if (cfg.dataset === "demo") return [
    { id: "act-d1", timestamp: NOW_ISO, appName: "Claude Code", route: "near", model: "deepseek-ai/DeepSeek-V3.1", status: "scrubbed", secretsBlocked: 0, entitiesMasked: 2, secretKinds: [], costMicroUsd: 42_500, summary: "Masked 2 names before NEAR TEE call", destinationHost: "cloud-api.near.ai", privacyMode: "TEE + Tor", signatureStatus: "verified", redactedWirePreview: '{"messages":[{"role":"user","content":"Review [ORG_1] config"}]}' },
    { id: "act-d2", timestamp: AGO_2H, appName: "Cursor IDE", route: "venice", model: "qwen3-235b", status: "blocked", secretsBlocked: 1, entitiesMasked: 0, secretKinds: ["Stripe API Key"], costMicroUsd: 0, summary: "Blocked live Stripe key before upload", destinationHost: "api.venice.ai", privacyMode: "Tor", signatureStatus: null, redactedWirePreview: '{"messages":[{"role":"user","content":"STRIPE_KEY=[BLOCKED]"}]}' },
  ];
  const base: T.ActivityEntryDto[] = [
    { id: "act-w1", timestamp: FUTURE_3D, appName: `Aleksandra Wiśniewska-Kowalczyk · ${LONG_EMAIL}`, route: "venice", model: LONG_MODEL_ID, status: "blocked", secretsBlocked: 1284, entitiesMasked: 1284, secretKinds: ["Stripe Production Restricted Key (rk_live_*)", "AWS IAM Session Token", "Benachrichtigungseinstellungen"], costMicroUsd: 12_345_678_900_000, summary: `Blocked outbound secret to ${LONG_URL} — ${XSS_LITERAL}`, destinationHost: "api.northwind-industries-holdings-confidential-gateway.example.com", privacyMode: "Paramètres de confidentialité et de sécurité", signatureStatus: "invalidBlocked", redactedWirePreview: `{"unbreakable_token":"${"A1B2C3D4E5F6".repeat(24)}","url":"${LONG_URL}","body":"${LONG_DESC}"}` },
    { id: "act-w2", timestamp: EPOCH_ISO, appName: "Đặng Thị Ngọc Hân", route: "near", model: "deepseek-ai/DeepSeek-V3.1", status: "scrubbed", secretsBlocked: 0, entitiesMasked: 42, secretKinds: [], costMicroUsd: 18_500, summary: "Masked Vietnamese diacritics & Arabic نور الهدى عبد الرحمن", destinationHost: "cloud-api.near.ai", privacyMode: "TEE", signatureStatus: "modelVerified", redactedWirePreview: '{"ok":true}' },
    { id: "act-w3", timestamp: BAD_ISO, appName: "J", route: "local", model: "inkling-mini", status: "allowed", secretsBlocked: 0, entitiesMasked: 0, secretKinds: [], costMicroUsd: 0, summary: "Allowed", destinationHost: "127.0.0.1", privacyMode: "Local", signatureStatus: null, redactedWirePreview: "{}" },
  ];
  if (cfg.dataset === "huge") {
    return [...base, ...Array.from({ length: 1050 }, (_, i) => ({ id: `act-h-${i}`, timestamp: AGO_2H, appName: `Agent #${i + 1}`, route: "local" as const, model: "inkling-mini", status: i % 3 === 0 ? "allowed" : i % 3 === 1 ? "scrubbed" : "blocked", secretsBlocked: i % 3 === 2 ? 1 : 0, entitiesMasked: i % 3 === 1 ? 3 : 0, secretKinds: i % 3 === 2 ? ["API Key"] : [], costMicroUsd: i * 100, summary: `Request #${i + 1} processed locally`, destinationHost: "127.0.0.1", privacyMode: "Local", signatureStatus: null, redactedWirePreview: "{}" }))];
  }
  return base;
}

function buildRagFolders(cfg: PreviewConfig): T.RagFolderDto[] {
  if (cfg.dataset === "empty") return [];
  if (cfg.dataset === "one") return [{ id: "rag-1", path: osPath(cfg.os, "Notes"), name: "Notes", fileCount: 1, chunkCount: 1, tagCount: 1, wikilinkCount: 1, lastIndexedAt: NOW_ISO, watching: true }];
  if (cfg.dataset === "demo") return [
    { id: "rag-d1", path: osPath(cfg.os, "Architecture-Vault"), name: "Architecture Vault", fileCount: 48, chunkCount: 612, tagCount: 14, wikilinkCount: 83, lastIndexedAt: AGO_2H, watching: true },
    { id: "rag-d2", path: osPath(cfg.os, "Contracts-2026"), name: "Contracts 2026", fileCount: 19, chunkCount: 245, tagCount: 6, wikilinkCount: 12, lastIndexedAt: AGO_12D, watching: false },
  ];
  const base: T.RagFolderDto[] = [
    { id: "rag-w1", path: osPath(cfg.os, `Northwind-Industries-Holdings/Legal/Paramètres-de-confidentialité/${LONG_FILE_PDF}`), name: `Aleksandra Wiśniewska-Kowalczyk — Benachrichtigungseinstellungen`, fileCount: 1284, chunkCount: 1_000_000, tagCount: 1284, wikilinkCount: 98765, lastIndexedAt: FUTURE_3D, watching: true },
    { id: "rag-w2", path: osPath(cfg.os, "Đặng-Thị-Ngọc-Hân/نور-الهدى"), name: "Đặng Thị Ngọc Hân · 👩🏽‍💻 Priya", fileCount: 1, chunkCount: 1, tagCount: 1, wikilinkCount: 1, lastIndexedAt: BAD_ISO, watching: false },
  ];
  return cfg.dataset === "huge" ? [...base, ...Array.from({ length: 120 }, (_, i) => ({ id: `rag-h-${i}`, path: osPath(cfg.os, `Folder-${i}`), name: `Knowledge Folder #${i + 1}`, fileCount: 10 + i, chunkCount: 100 + i, tagCount: 4, wikilinkCount: 8, lastIndexedAt: AGO_2H, watching: true }))] : base;
}

function buildInbox(cfg: PreviewConfig): T.PrivateInboxItem[] {
  if (cfg.dataset === "empty") return [];
  if (cfg.dataset === "one") return [{ id: "inb-1", title: "1 note", content: "Short single inbox item.", source: "note", sourceLabel: "Quick capture", status: "inbox", promotedTo: [], createdAt: NOW_ISO, updatedAt: NOW_ISO }];
  if (cfg.dataset === "demo") return [{ id: "inb-d1", title: "Meeting recap — Q4 privacy rollout", content: "Action items: confirm Tor defaults on Linux .deb build and test local voice notes.", source: "note", sourceLabel: "Manual note", status: "inbox", promotedTo: [], createdAt: AGO_2H, updatedAt: AGO_2H }];
  const base: T.PrivateInboxItem[] = [
    { id: "inb-w1", title: `${LONG_FILE_PDF} — ${LONG_EMAIL}`, content: `${XSS_LITERAL}\n\n${LONG_URL}\n\n${LONG_DESC}`, source: "pdf", sourceLabel: osPath(cfg.os, LONG_FILE_PDF), status: "inbox", promotedTo: ["ai_profile", "memory", "library"], createdAt: FUTURE_3D, updatedAt: FUTURE_3D },
    { id: "inb-w2", title: "Đặng Thị Ngọc Hân · نور الهدى عبد الرحمن · 🦊 Fox", content: "Short note with stacked diacritics and RTL text.", source: "clipboard", sourceLabel: null, status: "triaged", promotedTo: [], createdAt: EPOCH_ISO, updatedAt: EPOCH_ISO },
  ];
  return cfg.dataset === "huge" ? [...base, ...Array.from({ length: 1050 }, (_, i) => ({ id: `inb-h-${i}`, title: `Captured clip #${i + 1}`, content: `Captured local note #${i + 1} with context for Aleksandra Wiśniewska-Kowalczyk.`, source: "note" as const, sourceLabel: null, status: "inbox" as const, promotedTo: [], createdAt: AGO_2H, updatedAt: AGO_2H }))] : base;
}

function buildAiProfile(cfg: PreviewConfig): T.AiProfileData {
  if (cfg.dataset === "empty") return { enabledCategories: ["about_me", "how_i_work"], entries: [] };
  if (cfg.dataset === "one") return { enabledCategories: ["about_me"], entries: [{ id: "ap-1", category: "about_me", text: "Jo works in product.", status: "approved", source: "manual", createdAt: NOW_ISO, updatedAt: NOW_ISO }] };
  if (cfg.dataset === "demo") return { enabledCategories: ["about_me", "how_i_work", "my_projects"], entries: [{ id: "ap-d1", category: "how_i_work", text: "Prefer concise bullet lists with concrete file paths.", status: "approved", source: "manual", createdAt: AGO_2H, updatedAt: AGO_2H }, { id: "ap-d2", category: "my_projects", text: "Building Regents Cloak desktop builds for Windows and Linux.", status: "pending", source: "chat_extract", createdAt: NOW_ISO, updatedAt: NOW_ISO }] };
  const base: T.AiProfileEntry[] = [
    { id: "ap-w1", category: "about_me", text: `👩🏽‍💻 Priya & Aleksandra Wiśniewska-Kowalczyk — ${LONG_EMAIL} — ${LONG_DESC.slice(0, 1150)}`, status: "pending", source: `imported:${osPath(cfg.os, LONG_FILE_PDF)}`, createdAt: FUTURE_3D, updatedAt: FUTURE_3D },
    { id: "ap-w2", category: "my_instructions", text: `🦊 Fox — ${XSS_LITERAL} — Đặng Thị Ngọc Hân — نور الهدى عبد الرحمن`, status: "approved", source: LONG_URL, createdAt: EPOCH_ISO, updatedAt: EPOCH_ISO },
  ];
  return { enabledCategories: ["about_me", "how_i_work", "my_projects", "what_ive_learned", "my_instructions"], entries: cfg.dataset === "huge" ? [...base, ...Array.from({ length: 1050 }, (_, i) => ({ id: `ap-h-${i}`, category: "what_ive_learned" as const, text: `Learned fact #${i + 1} for local workspace.`, status: i % 4 === 0 ? "pending" as const : "approved" as const, source: "manual", createdAt: AGO_2H, updatedAt: AGO_2H }))] : base };
}

function buildOfflineData(cfg: PreviewConfig): T.OfflineDatasetDto[] {
  if (cfg.dataset === "empty") return [];
  if (cfg.dataset === "one") return [{ id: "wiki-1", name: "Wikipedia", subtitle: "1 tier", websiteUrl: "https://example.org", sourceLabel: "Wikimedia", searchable: true, folder: osPath(cfg.os, "Offline/wiki"), tiers: [{ level: 1, label: "Essential", summary: "Top articles", totalBytes: 1_073_741_824, missingBytes: 0 }], selectedLevel: 1, downloadedLevel: 1, hasFiles: true, progress: null, error: null }];
  if (cfg.dataset === "demo") return [{ id: "wiki-d", name: "Wikipedia (English)", subtitle: "Offline reference encyclopedia", websiteUrl: "https://example.org/wiki", sourceLabel: "Kiwix / Wikimedia", searchable: true, folder: osPath(cfg.os, "Offline/wikipedia"), tiers: [{ level: 1, label: "Essential (50K)", summary: "Core science, history, and engineering articles", totalBytes: 2_400_000_000, missingBytes: 2_400_000_000 }, { level: 2, label: "Full Text", summary: "All English Wikipedia text without images", totalBytes: 24_000_000_000, missingBytes: 24_000_000_000 }], selectedLevel: 1, downloadedLevel: 0, hasFiles: false, progress: null, error: null }];
  return [
    { id: "wiki-w1", name: "Benachrichtigungseinstellungen — Paramètres de confidentialité et de sécurité Offline Corpus", subtitle: `Mirrored from ${LONG_URL} for Đặng Thị Ngọc Hân & نور الهدى عبد الرحمن`, websiteUrl: LONG_URL, sourceLabel: LONG_EMAIL, searchable: true, folder: osPath(cfg.os, "Offline/Northwind-Corpus"), tiers: [{ level: 1, label: "Essential Enterprise Pack (1,284 shards)", summary: "Full compliance, medical, legal, and multilingual references — Benachrichtigungseinstellungen", totalBytes: 12_845_000_000_000, missingBytes: 6_422_500_000_000 }], selectedLevel: 1, downloadedLevel: 0, hasFiles: true, progress: { fileName: LONG_FILE_PDF.replace(".pdf", ".zim"), completedBytes: 14_200_000_000, totalBytes: 10_000_000_000, completedFiles: 1284, totalFiles: 1000 }, error: `Checksum mismatch while verifying ${LONG_URL}` },
  ];
}

function buildShieldedStatus(cfg: PreviewConfig): SW.ShieldedWalletStatusDto {
  if (cfg.dataset === "empty") return { hasWallet: false, network: "ethereum", transportMode: "offline", isOpen: false, opened: null, snapshot: null, savedAt: null, sidecarVerified: true, sidecarMessage: null };
  const snapshot: SW.ShieldedSnapshotDto = cfg.dataset === "one"
    ? { block: 1, private: [{ token: "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48", symbol: "USDC", decimals: 6, available: "1000000", pending: "0" }], public: [{ token: null, symbol: "ETH", decimals: 18, amount: "1000000000000000000" }] }
    : cfg.dataset === "demo"
      ? { block: 21_480_120, private: [{ token: "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48", symbol: "USDC", decimals: 6, available: "2450500000", pending: "150000000" }, { token: "0xC02aaA39b223FE8D0A0e5C4F27eAD9083C756Cc2", symbol: "WETH", decimals: 18, available: "1250000000000000000", pending: "0" }], public: [{ token: null, symbol: "ETH", decimals: 18, amount: "450000000000000000" }] }
      : { block: 21_480_999, private: [{ token: "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48", symbol: "USDC.e-Bridged-Enterprise", decimals: 6, available: "12345678901234", pending: "987654321000" }, { token: "0xC02aaA39b223FE8D0A0e5C4F27eAD9083C756Cc2", symbol: "WETH", decimals: 18, available: "123456789012345678901234", pending: "0" }], public: [{ token: null, symbol: "ETH", decimals: 18, amount: "9999999999999999999999" }] };
  return {
    hasWallet: true, network: "ethereum", transportMode: cfg.dataset === "worst" ? "torRequiredUnavailable" : "tor", isOpen: true,
    opened: { privateAddress: "0zk1qyqszqgpqyqszqgpqyqszqgpqyqszqgpqyqszqgpqyqszqgpqyqszqgpqyqszqgpqyqszqgpqyqszqgpqyqszqgpqyq", publicAddress: "0x71C7656EC7ab88b098defB751B7401B5f6d8976F", canSend: true, snapshot, syncedCheckpointBlock: snapshot.block, poiPosture: cfg.dataset === "worst" ? "POI Standby — 1,284 notes awaiting cryptographic proof of innocence screening" : "Verified POI", artifacts: { ready: true, cachedCircuits: ["01x01", "02x02"], missingCircuits: [] } },
    snapshot, savedAt: cfg.dataset === "worst" ? BAD_ISO : AGO_2H, sidecarVerified: true, sidecarMessage: null,
  };
}

function buildZcashStatus(cfg: PreviewConfig) {
  const secretBacking = cfg.os === "linux"
    ? { backing: "passphrase", label: cfg.dataset === "worst" ? "Linux Explicit Passphrase (Secret Service unavailable)" : "Linux Secret Service", description: "Freedesktop Secret Service / SQLCipher AES-256-GCM custody.", isOsManaged: cfg.dataset !== "worst", requiresPassphrase: cfg.dataset === "worst" }
    : { backing: "dpapi", label: "Windows DPAPI", description: "Protected by Windows DPAPI user credentials + SQLCipher.", isOsManaged: true, requiresPassphrase: false };
  if (cfg.dataset === "empty") return { network: "testnet", mainnetEnabled: false, hasWallet: false, isOpen: false, state: "uninitialized", transportMode: "offline", zcashAllowDirectWithoutTor: false, endpoint: "https://testnet.zec.rocks:443", secretBacking, sidecarPresent: true, sidecarVerified: true, sidecarMessage: null, opened: null, balances: null, receiveAddress: null, history: [], pendingTxids: [] };
  const history = cfg.dataset === "one"
    ? [{ id: "z1", txid: "9f8e7d6c5b4a4c3d8e2f1a0b9c8d7e6f9f8e7d6c5b4a4c3d8e2f1a0b9c8d7e6f", direction: "received", status: "confirmed", amountZatoshis: 100_000_000, memoUntrusted: "1 memo" }]
    : cfg.dataset === "demo"
      ? [{ id: "zd1", txid: "4a2f8c9b0d1e2f3a4b5c6d7e8f9a0b1c2d3e4f5a6b7c8d9e0f1a2b3c4d5e6f7a", direction: "received", status: "confirmed", amountZatoshis: 250_000_000, memoUntrusted: "Testnet faucet funding" }]
      : [
          { id: "zw1", txid: "9f8e7d6c5b4a4c3d8e2f1a0b9c8d7e6f9f8e7d6c5b4a4c3d8e2f1a0b9c8d7e6f", direction: "received", status: "pending", amountZatoshis: 1_234_567_890_123_456, memoUntrusted: `${XSS_LITERAL}\n${LONG_EMAIL}\n${LONG_URL}\nĐặng Thị Ngọc Hân · نور الهدى عبد الرحمن · ${"MEMO".repeat(80)}` },
          { id: "zw2", txid: "0000000000000000000000000000000000000000000000000000000000000001", direction: "sent", status: "confirmed", amountZatoshis: -42_500_000, memoUntrusted: "Negative amount test" },
          ...(cfg.dataset === "huge" ? Array.from({ length: 1020 }, (_, i) => ({ id: `zh-${i}`, txid: `${String(i).padStart(64, "a")}`, direction: i % 2 ? "sent" : "received", status: "confirmed", amountZatoshis: 12_345_678 + i, memoUntrusted: i % 5 === 0 ? `Shielded memo #${i + 1}` : undefined })) : []),
        ];
  return {
    network: "testnet", mainnetEnabled: false, hasWallet: true, isOpen: true, state: "open",
    transportMode: cfg.dataset === "worst" ? "torRequiredUnavailable" : "tor", zcashAllowDirectWithoutTor: false,
    endpoint: cfg.dataset === "worst" ? "https://lightwalletd-zaino-enterprise-testnet.northwind-industries-holdings.example.com:9067/grpc/v2" : "https://testnet.zec.rocks:443",
    secretBacking, sidecarPresent: true, sidecarVerified: true, sidecarMessage: null,
    opened: { unifiedAddress: "utest1qyqszqgpqyqszqgpqyqszqgpqyqszqgpqyqszqgpqyqszqgpqyqszqgpqyqszqgpqyqszqgpqyqszqgpqyqszqgpqyqszqgpqyqszqgp" },
    balances: { totalZatoshis: cfg.dataset === "worst" ? 1_234_567_890_123_456 : 250_000_000, availableZatoshis: cfg.dataset === "worst" ? 1_234_567_800_000_000 : 250_000_000, pendingZatoshis: cfg.dataset === "worst" ? 90_123_456 : 0, lockedZatoshis: 0, syncedHeight: 3_142_890, chainTipHeight: 3_142_900 },
    receiveAddress: { unifiedAddress: "utest1qyqszqgpqyqszqgpqyqszqgpqyqszqgpqyqszqgpqyqszqgpqyqszqgpqyqszqgpqyqszqgpqyqszqgpqyqszqgpqyqszqgpqyqszqgp", shieldedOnly: true },
    history, pendingTxids: cfg.dataset === "worst" ? ["tx-pending-1"] : [],
  };
}

function buildTaskmarketSnapshot(cfg: PreviewConfig): T.TaskmarketSnapshotDto {
  const emptySpend: T.SpendSnapshot = { spentTodayMicroUsd: 0, reservedMicroUsd: 0, spentThisMonthMicroUsd: 0, reservedThisMonthMicroUsd: 0, corruptLedgerReason: null, quarantinedFile: null, recentReceipts: [] };
  const base: T.TaskmarketSnapshotDto = {
    config: { enabled: cfg.dataset !== "empty", paused: false, adapter: "directApi", baseUrl: "https://api.taskmarket.dev/api", chainId: 84532, securityProfile: cfg.dataset === "empty" ? "localOnly" : "privateCloud", requireTor: false, torSocksPort: null, requireBiometricOnFinancialOps: true, computePolicy: "localOnly", wallet: { walletAddress: cfg.dataset === "empty" ? null : "0x71C7656EC7ab88b098defB751B7401B5f6d8976F", singleAuthoritativeComputer: true, dedicatedTaskmarketWallet: true }, grant: { rollingFeeAllowanceMicroUsd: cfg.dataset === "worst" ? 12_345_678_900_000 : 500_000, expiresAt: cfg.dataset === "worst" ? FUTURE_3D : null, maxActiveCommitments: cfg.dataset === "worst" ? 1284 : 1 }, withdrawalPins: cfg.dataset === "empty" ? {} : { "84532": { chainId: 84532, pinnedAddress: "0x71C7656EC7ab88b098defB751B7401B5f6d8976F" } }, bundledCliPath: null, bundledCliWalletDir: null },
    networkGate: { allowed: cfg.dataset !== "empty", securityProfile: cfg.dataset === "empty" ? "localOnly" : "privateCloud", requireTor: false, torSocksPort: null, computePolicy: "localOnly", reason: cfg.dataset === "empty" ? "Local PC only blocks marketplace network access" : null },
    capabilities: { browse: "allowed", prepare: "allowed", claim: "ask", submit: "ask", fund: "ask", accept: "ask", reject: "ask", release: "ask", stake: "unsupported", paidBid: "unsupported", withdraw: "ownerOnly", xmtpEnabled: false },
    walletStatus: { configured: cfg.dataset !== "empty", walletAddress: cfg.dataset === "empty" ? null : "0x71C7656EC7ab88b098defB751B7401B5f6d8976F", keyStoredInVault: cfg.dataset !== "empty", secretBacking: cfg.os === "windows" ? "Windows DPAPI" : "Linux Secret Service" },
    operations: [], artifacts: [], events: [], queuedNotificationIds: [], spendSnapshot: emptySpend, lastSpendPersistenceError: null, modelLeaderboard: [], playbookCount: 0,
    platformIsolation: { platform: cfg.os, available: ["browse", "post", "review", "pureFileChecks"], note: "Pure CSV/JSON/text file checks run locally with zero host shell execution." },
  };
  if (cfg.dataset === "empty") return base;
  if (cfg.dataset === "one") {
    base.playbookCount = 1;
    base.events = [{ id: "ev-1", kind: "task_created", taskId: "task-1", address: "0x71C7656EC7ab88b098defB751B7401B5f6d8976F", chainId: 84532, createdAt: NOW_ISO, payload: {} }];
    base.artifacts = [{ artifactId: "art-1", taskId: "task-1", fileName: "report.csv", mimeType: "text/csv", role: "deliverable", sizeBytes: 1024, frozenSha256: "e3b0c44298fc1c149afbf4c8996fb924", checkReport: { passed: true, hasUnsupported: false, results: [{ check: "csv", status: "passed", detail: "1 row" }], checkedAt: NOW_ISO }, leakScan: { passed: false, secretCount: 1, piiCount: 0, findings: ["API key"] }, verificationLevel: "localBytesChecked", createdAt: NOW_ISO }];
    return base;
  }
  if (cfg.dataset === "worst" || cfg.dataset === "huge") {
    base.playbookCount = 1284;
    base.modelLeaderboard = [
      { modelId: LONG_MODEL_ID, adapterId: "lora-benachrichtigungseinstellungen-v12", category: "Paramètres de confidentialité", attempts: 1284, accepted: 1200, acceptRatePct: 93.4579439, totalNetProfitMicroUsd: 12_345_678_900_000, netUsdPerHour: 12345.6789 },
      { modelId: "inkling-mini", adapterId: null, category: "docs", attempts: 1, accepted: 0, acceptRatePct: 0, totalNetProfitMicroUsd: -42_500_000, netUsdPerHour: Number.NaN },
    ];
    base.artifacts = Array.from({ length: 15 }, (_, i) => ({
      artifactId: `art-w-${i}`, taskId: "task-w1", fileName: i === 0 ? LONG_FILE_PDF : `deliverable-shard-${i}.csv`, mimeType: "application/pdf", role: "deliverable", sizeBytes: 10_485_760 * (i + 1), frozenSha256: "9f8e7d6c5b4a4c3d8e2f1a0b9c8d7e6f9f8e7d6c5b4a4c3d8e2f1a0b9c8d7e6f",
      checkReport: { passed: i !== 0, hasUnsupported: i === 0, results: [{ check: "schema", status: i === 0 ? "failed" : "passed", detail: LONG_URL }], checkedAt: NOW_ISO },
      leakScan: { passed: i !== 0, secretCount: 3, piiCount: 12, findings: ["Stripe key", "AWS token", LONG_EMAIL] }, verificationLevel: "localBytesChecked", createdAt: NOW_ISO,
    }));
    base.operations = Array.from({ length: cfg.dataset === "huge" ? 200 : 4 }, (_, i) => ({
      opId: `op-w-${i}`, kind: i === 0 ? "acceptSubmission" : "createTask", phase: i === 0 ? "reconciling" : i === 1 ? "failed" : "completed", chainId: 84532, taskId: `task-9f8e7d6c-5b4a-4c3d-8e2f-1a0b9c8d7e6f-${i}`, workerAddress: "0x90F8bf6A479f320ead074411a4B0e7944Ea8c9C1", submissionId: "sub-1", artifactId: "art-w-0", approvedArtifactSha256: "9f8e7d6c5b4a4c3d8e2f1a0b9c8d7e6f", idempotencyKey: `idem-${i}`, approvalSummary: `Accept submission from Aleksandra Wiśniewska-Kowalczyk (${LONG_EMAIL})`, exactEffect: `Release $12,345,678.90 escrow to ${LONG_URL}`, approvedByHuman: true, biometricVerified: true, approvedMaxMicroUsd: 12_345_678_900_000, escrowMicroUsd: 12_000_000_000_000, feeCeilingMicroUsd: 345_678_900_000, remoteIntentId: "intent_9f8e7d6c-5b4a-4c3d-8e2f-1a0b9c8d7e6f_northwind", paymentOutcome: i === 0 ? "uncertain" : "confirmed", taskActionOutcome: i === 1 ? "failed" : "confirmed", indexingOutcome: "pending", refundOutcome: "notApplicable", userMessage: "Reconciling payment receipt…", lastError: i === 1 ? `RPC timeout contacting ${LONG_URL}` : null, createdAt: FUTURE_3D, updatedAt: BAD_ISO,
    }));
    base.events = Array.from({ length: 24 }, (_, i) => ({ id: `ev-w-${i}`, kind: i === 0 ? "submission_verified_benachrichtigungseinstellungen" : "task_updated", taskId: `9f8e7d6c-5b4a-4c3d-8e2f-1a0b9c8d7e6f`, address: "0x71C7656EC7ab88b098defB751B7401B5f6d8976F", chainId: 84532, createdAt: i === 0 ? FUTURE_3D : AGO_12D, payload: {} }));
  }
  return base;
}

function buildTasks(cfg: PreviewConfig): T.TaskmarketRichTaskSummaryDto[] {
  if (cfg.dataset === "empty") return [];
  if (cfg.dataset === "one") return [{ id: "task-1", referenceCode: "TM-1", title: "Audit 1 CSV file", descriptionPreview: "Check 1 column.", chainId: 84532, category: "data", tags: ["csv"], rewardMicroUsd: 5_000_000, netRewardMicroUsd: 4_500_000, estimatedWorkerUsdBonus: 0, hasSponsoredRewards: false, mode: "auction", status: "open", phase: "open", submissionCount: 1, pitchCount: 1, auctionBidCount: 1, expiryRemainingSecs: 3600, eligibility: { eligible: true, reasons: [] }, briefSafety: { flagged: false, riskLevel: "low", reasons: [] }, settlement: { requester: "0x1", requesterDisplayName: "Jo", reviewWindowSecs: 3600, maxRevisions: 1, releaseAllowed: true, escrowTxHash: null, webUrl: "https://example.com/tasks/1" } }];
  if (cfg.dataset === "demo") return [{ id: "task-d1", referenceCode: "TM-402", title: "Verify structured CSV schema for public climate dataset", descriptionPreview: "Validate 120 rows against the JSON schema and return clean CSV.", chainId: 84532, category: "data-qa", tags: ["csv", "validation"], rewardMicroUsd: 25_000_000, netRewardMicroUsd: 22_500_000, estimatedWorkerUsdBonus: 2.5, hasSponsoredRewards: true, mode: "direct", status: "open", phase: "open", submissionCount: 2, pitchCount: 0, auctionBidCount: 0, expiryRemainingSecs: 86_400, eligibility: { eligible: true, reasons: [] }, briefSafety: { flagged: false, riskLevel: "low", reasons: [] }, settlement: { requester: "0x90F8bf6A479f320ead074411a4B0e7944Ea8c9C1", requesterDisplayName: "Northwind Open Data", reviewWindowSecs: 86_400, maxRevisions: 2, releaseAllowed: true, escrowTxHash: "0xabc", webUrl: "https://example.com/tasks/402" } }];
  const worstTask: T.TaskmarketRichTaskSummaryDto = { id: "task-w1", referenceCode: "TM-9f8e7d6c-5b4a-4c3d-8e2f-1a0b9c8d7e6f", title: `Aleksandra Wiśniewska-Kowalczyk · ${LONG_PROJECT_NAME} · ${XSS_LITERAL}`, descriptionPreview: `${LONG_URL} — ${LONG_DESC.slice(0, 400)}`, chainId: 84532, category: "Benachrichtigungseinstellungen", tags: ["design", "frontend", "q3", "urgent", "needs-review", "compliance", "zk", "tor", "linux", "windows", "privacy", LONG_TAG], rewardMicroUsd: 12_345_678_900_000, netRewardMicroUsd: 12_345_678_900_000, estimatedWorkerUsdBonus: 1284.5, hasSponsoredRewards: true, mode: "auction", status: "open", phase: "review", submissionCount: 1284, pitchCount: 42, auctionBidCount: 1, expiryRemainingSecs: 4_622_400, eligibility: { eligible: false, reasons: [`Requester requires attestation from ${LONG_EMAIL}`, "Paramètres de confidentialité et de sécurité mismatch"] }, briefSafety: { flagged: true, riskLevel: "high", reasons: [`Untrusted URL ${LONG_URL}`] }, settlement: { requester: "0x90F8bf6A479f320ead074411a4B0e7944Ea8c9C1", requesterDisplayName: "Christopher Alexander Montgomery III — Đặng Thị Ngọc Hân", reviewWindowSecs: 4_622_400, maxRevisions: 12, releaseAllowed: false, escrowTxHash: "0x9f8e7d6c5b4a4c3d8e2f1a0b9c8d7e6f", webUrl: LONG_URL } };
  if (cfg.dataset === "huge") return [worstTask, ...Array.from({ length: 300 }, (_, i) => ({ ...worstTask, id: `task-h-${i}`, referenceCode: `TM-${i + 2}`, title: `Task #${i + 2} — Verify local dataset integrity`, auctionBidCount: i % 5, submissionCount: i }))];
  return [worstTask];
}

// Mutable preview stores reset whenever the user flips the dev toggle
let state: T.AppStateSnapshot = buildAppState(activeConfig);
let aiProfile: T.AiProfileData = buildAiProfile(activeConfig);
let tmSnap: T.TaskmarketSnapshotDto = buildTaskmarketSnapshot(activeConfig);
let previewApps: T.ConnectedAppDto[] = buildApps(activeConfig);
let previewTorRunning = activeConfig.dataset !== "empty";
let previewMcpWired: Record<string, boolean> = { "claude-code": true };
let previewGrants: T.PermissionGrant[] | null = null;

function buildGrants(cfg: PreviewConfig): T.PermissionGrant[] {
  if (cfg.dataset === "empty") return [];
  if (cfg.dataset === "one") return [{ id: "g1", appId: "app-1", appName: "Jo", scope: "read_library_files", duration: "once", grantedAt: NOW_ISO, expiresAt: null, allowedProfileCategories: [] }];
  if (cfg.dataset === "demo") return [{ id: "gd1", appId: "app-d1", appName: "Claude Code", scope: "read_ai_profile", duration: "one_hour", grantedAt: NOW_ISO, expiresAt: FUTURE_3D, allowedProfileCategories: ["about_me", "how_i_work"] }];
  return [{ id: "gw1", appId: "app-w1", appName: `Aleksandra Wiśniewska-Kowalczyk — ${LONG_EMAIL}`, scope: "read_ai_profile", duration: "one_hour", grantedAt: EPOCH_ISO, expiresAt: cfg.dataset === "worst" ? BAD_ISO : FUTURE_3D, allowedProfileCategories: ["about_me", "how_i_work", "my_projects"], allowedOutputFolder: osPath(cfg.os, "Exports/Northwind-Holdings"), inferenceBudgetMicroUsd: 12_345_678_900_000, inferenceSpentMicroUsd: 987_654_321 }];
}

function resetMutableState() {
  state = buildAppState(activeConfig);
  aiProfile = buildAiProfile(activeConfig);
  tmSnap = buildTaskmarketSnapshot(activeConfig);
  previewApps = buildApps(activeConfig);
  previewTorRunning = activeConfig.dataset !== "empty";
  previewMcpWired = { "claude-code": true };
  previewGrants = null;
}

const defined = (o: Record<string, unknown>, skip?: Set<string>) => Object.fromEntries(Object.entries(o).filter(([k, v]) => v !== undefined && !skip?.has(k)));

function handleShieldedCall(op: string, cfg: PreviewConfig): unknown {
  const status = buildShieldedStatus(cfg);
  if (op === "status" || op === "open" || op === "unlock" || op === "sync" || op === "setNetwork") return status;
  if (op === "stealthAddress") return { chainId: 1, stealthMetaAddressUri: cfg.dataset === "empty" ? null : "st:eth:0x02a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f9003a1b2c3d4e5f60718293a4b5c6d7e8f90", status: "available", reason: null };
  if (op === "bn254Advisory") return { status: "available", title: "BN254 Post-Quantum Advisory", summary: "Groth16 BN254 notes remain shielded against classical adversaries.", guidance: "Keep long-term holdings rotated as PQ rails ship.", migrationStatus: "monitoring" };
  if (op === "supportedChains") return { status: "available", reason: null, isFallbackCatalog: false, chains: [
    { chainId: 1, name: "Ethereum", nativeSymbol: "ETH", isTestnet: false, hasNativeRailgunPool: true, availableRails: ["cow", "across", "direct"], supportedTokens: ["ETH", "USDC", "WETH"], enabled: true },
    { chainId: 8453, name: "Base", nativeSymbol: "ETH", isTestnet: false, hasNativeRailgunPool: false, availableRails: ["across", "cctp"], supportedTokens: ["ETH", "USDC"], enabled: true },
    { chainId: 42161, name: "Arbitrum", nativeSymbol: "ETH", isTestnet: false, hasNativeRailgunPool: true, availableRails: ["cow", "across"], supportedTokens: ["ETH", "USDC"], enabled: true },
  ] };
  if (op === "notesAndUtxos") {
    if (cfg.dataset === "empty") return { status: "empty", reason: null, asOfBlock: null, notes: [] };
    if (cfg.dataset === "one") return { status: "available", reason: null, asOfBlock: 1, notes: [{ id: "n1", token: "0xA0b8", symbol: "USDC", decimals: 6, amountUnits: "1000000", lockState: "spendable", lockReason: "Ready", unlocksAt: null, blockNumber: 1, commitmentShort: "0xabc123", txHash: "0x1234" }] };
    return { status: "available", reason: null, asOfBlock: 21_480_999, notes: [
      { id: "nw1", token: "0xA0b8", symbol: "USDC.e-Enterprise", decimals: 6, amountUnits: "12345678901234", lockState: "poiStandby", lockReason: `POI screening standby — ${LONG_URL}`, unlocksAt: FUTURE_3D, blockNumber: 21_480_999, commitmentShort: "0x9f8e7d6c5b4a4c3d8e2f1a0b9c8d7e6f", txHash: "0x9f8e7d6c5b4a4c3d8e2f1a0b9c8d7e6f9f8e7d6c5b4a4c3d8e2f1a0b9c8d7e6f" },
      { id: "nw2", token: "0xC02a", symbol: "WETH", decimals: 18, amountUnits: "1000000000000000000", lockState: "spendable", lockReason: "Spendable", unlocksAt: null, blockNumber: 21_480_100, commitmentShort: "0x11223344", txHash: "0x55667788" },
    ] };
  }
  if (op === "activityHistory") {
    if (cfg.dataset === "empty") return { status: "empty", reason: null, entries: [] };
    if (cfg.dataset === "one") return { status: "available", reason: null, entries: [{ id: "sa1", timestamp: NOW_ISO, kind: "deposit", token: null, symbol: "USDC", decimals: 6, amountUnits: "1000000", feeUnits: "1000", counterparty: "0x71C7", txHash: "0xabc", blockNumber: 1, status: "confirmed", memo: null }] };
    const base: SW.ShieldedActivityEntryDto[] = [
      { id: "saw1", timestamp: BAD_ISO, kind: "shielded_transfer", token: "0xA0b8", symbol: "USDC", decimals: 6, amountUnits: "12345678901234", feeUnits: "42000", counterparty: "0zk1qyqszqgpqyqszqgpqyqszqgpqyqszqgpqyqszqgp", txHash: "0x9f8e7d6c5b4a4c3d8e2f1a0b9c8d7e6f", blockNumber: 21_480_999, status: "confirmed", memo: `${XSS_LITERAL} · ${LONG_EMAIL}` },
      { id: "saw2", timestamp: EPOCH_ISO, kind: "withdraw", token: null, symbol: "ETH", decimals: 18, amountUnits: "123456789000000000000", feeUnits: null, counterparty: "0x90F8bf6A479f320ead074411a4B0e7944Ea8c9C1", txHash: "0xdeadbeef", blockNumber: 1, status: "pending", memo: "Đặng Thị Ngọc Hân" },
    ];
    return { status: "available", reason: null, entries: cfg.dataset === "huge" ? [...base, ...Array.from({ length: 1050 }, (_, i) => ({ id: `sah-${i}`, timestamp: AGO_2H, kind: "deposit", token: null, symbol: "USDC", decimals: 6, amountUnits: String((i + 1) * 1_000_000), feeUnits: "1000", counterparty: "0x71C7656EC7ab88b098defB751B7401B5f6d8976F", txHash: `0x${String(i).padStart(64, "b")}`, blockNumber: 21_480_000 + i, status: "confirmed", memo: null }))] : base };
  }
  if (op === "poolStats") {
    if (cfg.dataset === "empty") return { status: "empty", reason: null, network: "ethereum", asOfBlock: null, updatedAt: null, isStale: false, staleReason: null, buckets: [], totalShieldedEvents: 0, disclaimer: "No pool events yet.", tokenStats: [] };
    if (cfg.dataset === "one") return { status: "available", reason: null, network: "ethereum", asOfBlock: 1, updatedAt: NOW_ISO, isStale: false, staleReason: null, buckets: [], totalShieldedEvents: 1, aspApprovedLeafCount: 1, disclaimer: "1 event", tokenStats: [{ tokenSymbol: "USDC", poolBalanceDecimal: "1.00", deposits24h: 1, deposits30d: 1, exits24h: 1, exits30d: 1, totalDeposits: 1, totalExits: 1, trees: [{ treeNumber: 0, depositCount: 1, fillPercent: 1, isCurrent: true }], sizeRanges: [{ minDecimal: "0", maxDecimal: "10", depositCount: 1, exitCount: 1 }], exactAmounts: [{ amountDecimal: "1", depositCount: 1, depositCount30d: 1, exitCount: 1, exitCount30d: 1 }] }] };
    return { status: "available", reason: null, network: "ethereum", asOfBlock: 21_480_999, updatedAt: FUTURE_3D, isStale: cfg.dataset === "worst", staleReason: cfg.dataset === "worst" ? `Indexer lag > 1,284 blocks on ${LONG_URL}` : null, buckets: [], totalShieldedEvents: 1_284_567, aspApprovedLeafCount: 1284, disclaimer: "Pool crowd estimates are informational.", tokenStats: [{ tokenSymbol: "USDC", poolBalanceDecimal: "12345678.901234", deposits24h: 1284, deposits30d: 45_678, exits24h: 912, exits30d: 32_100, totalDeposits: 1_000_000, totalExits: 850_000, trees: [{ treeNumber: 0, depositCount: 65_536, fillPercent: cfg.dataset === "worst" ? 142.333333 : 84, isCurrent: true }, ...(cfg.dataset === "worst" ? [{ treeNumber: 1, depositCount: 1, fillPercent: -3, isCurrent: false }] : [])], sizeRanges: [{ minDecimal: "10,000,000", maxDecimal: "99,999,999.99", depositCount: 1284, exitCount: 912 }], exactAmounts: [{ amountDecimal: "12345678.90", depositCount: 1284, depositCount30d: 1284, exitCount: 42, exitCount30d: 12 }] }] };
  }
  if (op === "ephemeralVaults") {
    if (cfg.dataset === "empty") return { status: "empty", reason: null, vaults: [] };
    if (cfg.dataset === "one") return { status: "available", reason: null, vaults: [{ addressIndex: 0, ephemeralAddress: "0x1111111111111111111111111111111111111111", target: "veniceBaseUsdc", destinationChainId: 8453, tokenSymbol: "USDC", fundedAmountDecimal: "1.00", liveUsdcDecimal: "1.00", liveEthDecimal: "0", destinationDepositAddress: null, activationTxHash: null, status: "funded", sweepTxHash: null }] };
    return { status: "available", reason: null, vaults: [{ addressIndex: 0, ephemeralAddress: "0x71C7656EC7ab88b098defB751B7401B5f6d8976F", target: "veniceBaseUsdc", destinationChainId: 8453, tokenSymbol: "USDC", fundedAmountDecimal: "12345678.90", liveUsdcDecimal: "12345678.90", liveEthDecimal: "0.000001", destinationDepositAddress: "0x90F8bf6A479f320ead074411a4B0e7944Ea8c9C1", activationTxHash: "0x9f8e7d6c5b4a4c3d8e2f1a0b9c8d7e6f", status: "funded", sweepTxHash: null }] };
  }
  if (op === "privacyAudit") {
    if (cfg.dataset === "empty") return { status: "empty", reason: null, report: null };
    return { status: "available", reason: null, report: { chainId: 1, auditedAtUnix: cfg.dataset === "worst" ? 0 : Math.floor(Date.now() / 1000), stateFileEncryptedV2: true, statePermissionsOctal: "0600", opaqueStateFilename: true, artifactsVerifiedCount: 12, artifactsTotalPinned: 12, tamperedArtifactPaths: [], rpcQuorumCount: cfg.dataset === "one" ? 1 : 3, rpcQuorumAgreed: true, chainlinkLive: true, ethUsdPrice: "3456.78", usdcUsdPrice: "1.0001", oracleAgeSeconds: cfg.dataset === "worst" ? 128_400 : 18, poiPosture: "verified", tlsResumptionDisabled: true, ephemeralVaultCount: cfg.dataset === "one" ? 1 : 12, ephemeralReuseCount: 0, mainEoaCollisionCount: 0, consumedQuoteCount: cfg.dataset === "one" ? 1 : 42, networkPrivacyInventory: { tlsResumptionDisabled: true, isolatedTorRequestClasses: cfg.dataset === "one" ? ["rpc"] : ["rpc", "relayer", "oracle", "swap"] } } };
  }
  if (op === "privacyPoolsState") {
    if (cfg.dataset === "empty") return { supportedOnChain: true, chainId: 1, chainName: "Ethereum", workerAvailable: true, artifactsReady: true, notes: [], inFlightOps: [], spendableByAsset: {}, pendingByAsset: {}, aspLeafCount: 0 };
    const nowSec = Math.floor(Date.now() / 1000), nCount = cfg.dataset === "huge" ? 1000 : 1;
    const notes = Array.from({ length: nCount }, (_, i) => ({ commitmentPrefix: `0x9f8e7d6c5b4a4c3d8e2f1a0b9c8d7e6f9f8e7d${String(i).padStart(2, "0")}`, commitment: `0x9f8e7d6c5b4a4c3d${i}`, label: cfg.dataset === "worst" ? LONG_PROJECT_NAME : `Deposit #${i + 1}`, assetSymbol: "USDC", amountDecimal: cfg.dataset === "worst" ? "12345678.90" : cfg.dataset === "one" ? "1" : "250.00", status: "asp_approved_spendable", spendable: true, ragequitEligible: true, createdAtUnix: cfg.dataset === "worst" ? nowSec - 300 : nowSec - 172_800 }));
    return { supportedOnChain: true, chainId: 1, chainName: "Ethereum", workerAvailable: true, artifactsReady: true, syncedBlock: 21_480_999, verifierCodehashVerified: true, relayerProcessorVerified: true, perTxTorIsolated: true, aspLeafCount: cfg.dataset === "one" ? 1 : 1284, spendableByAsset: { USDC: cfg.dataset === "worst" ? "12345678.901234" : cfg.dataset === "one" ? "1" : "250.00" }, pendingByAsset: cfg.dataset === "one" ? {} : { USDC: "12.50" }, notes, inFlightOps: cfg.dataset === "worst" ? [{ opId: "op_9f8e7d6c-5b4a-4c3d-8e2f-1a0b9c8d7e6f_northwind_relayed_withdraw", kind: "relayed_withdraw", status: "broadcasting" }] : [] };
  }
  if (op === "allocateEphemeralRecipient") return { addressIndex: cfg.dataset === "worst" ? 1284 : 1, address: "0x3f5CE5FBFe3E9af3971dD833D26bA9b5C936f0bE", purpose: "withdraw" };
  if (op === "privacyPoolsPhase2Plan") return { opId: "p2-preview", chainId: 8453, target: "venice_base_usdc", scheme: "exact_eip3009", freshEphemeralAddress: "0x3f5CE5FBFe3E9af3971dD833D26bA9b5C936f0bE", ephemeralIndex: 1, requiresEphemeralEth: false, planSha256: "0x9f8e7d6c5b4a4c3d8e2f1a0b9c8d7e6f", honestScopeNote: "Preview Phase 2 plan." };
  if (op === "hardwareDevices") return { status: "available", reason: null, engineSupported: true, usbOnly: true, bluetoothBlocked: true, custodyModel: "USB Hardware Signer", challengeMessage: "Sign Cloak derivation", derivationPath: "m/44'/60'/0'/0/0", minimumVersions: { ledgerEthereumApp: "1.11.0", ledgerNanoSPlus: "1.1.0", ledgerNanoX: "2.2.3", ledgerStax: "1.4.0", ledgerFlex: "1.1.0", trezorOne: "1.12.1", trezorModelT: "2.6.4", trezorSafe3: "2.6.4", trezorSafe5: "2.8.0" }, devices: cfg.dataset === "worst" ? [{ deviceId: "hw-1", vendor: "Ledger", model: "Nano X — Aleksandra Wiśniewska-Kowalczyk", transport: "usb", firmwareVersion: "2.1.0", appVersion: "1.9.0", versionAllowed: false, blockReason: `Firmware 2.1.0 below minimum 2.2.3 — see ${LONG_URL}` }] : [], disclosureSummary: "Keys stay on USB device.", activeCustody: null };
  return status;
}

export function previewRpc<TRes>(cmd: string, args?: Record<string, unknown>): TRes {
  const cfg = activeConfig;
  if (cmd === "shielded_wallet_call") return handleShieldedCall(String(args?.op ?? "status"), cfg) as TRes;
  if (cmd === "zcash_wallet_call") return buildZcashStatus(cfg) as TRes;
  if (cmd === "get_app_state") return structuredClone(state) as TRes;
  if (cmd === "read_chats") return buildChats(cfg) as TRes;
  if (cmd === "get_network_telemetry") return buildNetworkTelemetry(cfg) as TRes;
  if (cmd === "list_gguf_catalog") return buildModels(cfg) as TRes;
  if (cmd === "get_local_models_enhanced") {
    const catalog = buildModels(cfg);
    return {
      catalog, recommendedModelIds: catalog.models.filter((m) => m.recommended).map((m) => m.id), pinnedModelIds: catalog.models.filter((m) => m.pinned).map((m) => m.id),
      userOverrides: cfg.dataset === "worst" ? { path: osPath(cfg.os, "Cloak/config/models-override-enterprise-northwind-industries-holdings.toml"), overrides: [{ id: "qwen3-32b-enterprise-q4km", displayName: LONG_MODEL_ID, pinned: true }], diagnostics: [{ line: 12, key: "quantization_override_benachrichtigungseinstellungen", severity: "warning", message: `Unknown key on ${LONG_URL}` }, { line: 48, key: "context_window", severity: "error", message: "Exceeds 1,048,576 token hard cap" }] } : { path: null, overrides: [], diagnostics: [] },
      kvCache: { directory: osPath(cfg.os, "Cloak/kv-cache"), mode: "sealed", entryCount: cfg.dataset === "worst" ? 1284 : cfg.dataset === "one" ? 1 : 0, usedBytes: cfg.dataset === "worst" ? 1_900_000_000 : 0, maxBytes: 2_147_483_648 },
    } satisfies T.LocalModelsEnhancedDto as TRes;
  }
  if (cmd === "get_managed_llama_status") return (cfg.dataset === "empty" ? { running: false, modelId: null, modelName: null, baseUrl: null, gpuBackend: "cpu", hasVisionMmproj: false, summary: "Stopped", stop: null } : cfg.dataset === "worst" ? { running: true, modelId: "qwen3-32b-enterprise-q4km", modelName: `Đặng Thị Ngọc Hân · ${LONG_MODEL_ID}`, baseUrl: "http://127.0.0.1:18080/v1", gpuBackend: "vulkan", hasVisionMmproj: true, summary: `Running on 128.5 GB unified memory — ${LONG_URL}`, stop: { modelId: "qwen3-32b-enterprise-q4km", title: "Local model checksum verification mismatch — Benachrichtigungseinstellungen", remedy: `Re-download ${LONG_FILE_PDF.replace(".pdf", ".gguf")} from ${LONG_URL}`, fix: "repair" } } : { running: true, modelId: "inkling-mini", modelName: "Inkling Mini 4B", baseUrl: "http://127.0.0.1:18080/v1", gpuBackend: "vulkan", hasVisionMmproj: true, summary: "Running locally on loopback", stop: null }) satisfies T.ManagedLlamaStatusDto as TRes;
  if (cmd === "discover_local_servers") return (cfg.dataset === "empty" ? [] : cfg.dataset === "one" ? [{ kind: "Ollama", baseUrl: "http://127.0.0.1:11434/v1", models: ["llama3.2:3b"], effortModels: [], active: true, executionLocality: "verifiedOnDevice" }] : cfg.dataset === "worst" ? [{ kind: "Northwind Local Inference Gateway (vLLM)", baseUrl: "http://127.0.0.1:11434/v1/workspaces/northwind-industries-holdings-enterprise", models: [LONG_MODEL_ID, "benachrichtigungseinstellungen-qwen3-235b-a22b-fp8-experimental-20261209", "a"], effortModels: [LONG_MODEL_ID], active: true, executionLocality: "externalLoopbackUnverified", localityNote: `Forwarded over SSH tunnel from ${LONG_EMAIL}` }] : [{ kind: "Ollama", baseUrl: "http://127.0.0.1:11434/v1", models: ["qwen3:8b", "llama3.3:70b"], effortModels: [], active: true, executionLocality: "verifiedOnDevice" }]) as TRes;
  if (cmd === "list_rag_folders") return buildRagFolders(cfg) as TRes;
  if (cmd === "get_rag_index_size") return (cfg.dataset === "empty" ? { fileCount: 0, chunkCount: 0, bytes: 0 } : cfg.dataset === "one" ? { fileCount: 1, chunkCount: 1, bytes: 1024 } : cfg.dataset === "worst" ? { fileCount: 1284, chunkCount: 1_000_000, bytes: 12_845_678_901 } : { fileCount: 67, chunkCount: 857, bytes: 18_400_000 }) as TRes;
  if (cmd === "list_connected_apps") return structuredClone(previewApps) as TRes;
  if (cmd === "set_app_paused") { previewApps = previewApps.map((a) => (a.id === args?.appId ? { ...a, paused: Boolean(args?.paused) } : a)); return undefined as TRes; }
  if (cmd === "set_app_pinned") { previewApps = previewApps.map((a) => (a.id === args?.appId ? { ...a, pinned: Boolean(args?.pinned) } : a)); return undefined as TRes; }
  if (cmd === "get_pinned_apps") {
    const apps = previewApps.filter((a) => a.pinned);
    return apps.map((a, i): T.PinnedAppDto => ({ id: a.id, name: a.name, cloud: i === 1 && cfg.dataset === "worst" ? { kind: "chooseProvider", providers: ["near", "venice", "tempo", "surplus"] } : { kind: "switch", enabled: !a.localOnly, canSwitch: true, detail: cfg.dataset === "worst" ? `Using ${LONG_MODEL_ID} via Paramètres de confidentialité` : a.localOnly ? "Local PC only" : "Direct Venice over Tor" } })) as TRes;
  }
  if (cmd === "detect_coding_tools") return (cfg.dataset === "empty" ? [] : cfg.dataset === "one" ? [{ id: "claude-code", name: "Claude Code", path: osPath(cfg.os, "bin/claude"), wired: true, wsl: false, linkedAppId: "app-1", contextMcpWired: Boolean(previewMcpWired["claude-code"]), supportsContextMcp: true }] : cfg.dataset === "worst" ? [
    { id: "claude-code", name: "Claude Code — Aleksandra Wiśniewska-Kowalczyk (WSL2 Ubuntu 24.04)", path: osPath(cfg.os, "AppData/Local/Programs/Northwind-Enterprise-Tools/claude-code-cli-v2.1/bin/claude.exe"), wired: true, wsl: cfg.os === "windows", linkedAppId: "app-w1", contextMcpWired: Boolean(previewMcpWired["claude-code"]), supportsContextMcp: cfg.os !== "windows" },
    { id: "codex", name: "Đặng Thị Ngọc Hân · Benachrichtigungseinstellungen Codex CLI", path: osPath(cfg.os, "bin/codex"), wired: false, wsl: false, linkedAppId: null, contextMcpWired: false, supportsContextMcp: true },
  ] : [{ id: "claude-code", name: "Claude Code", path: osPath(cfg.os, "bin/claude"), wired: true, wsl: false, linkedAppId: "app-d1", contextMcpWired: Boolean(previewMcpWired["claude-code"]), supportsContextMcp: true }, { id: "opencode", name: "OpenCode", path: osPath(cfg.os, "bin/opencode"), wired: false, wsl: false, linkedAppId: null, contextMcpWired: false, supportsContextMcp: true }]) as TRes;
  if (cmd === "wire_tool_context_mcp") { const id = String(args?.toolId ?? "claude-code"); previewMcpWired[id] = true; return { toolId: id, toolName: id, configPath: "~/.claude.json", summary: "Added cloak-context MCP (preview)." } satisfies T.ContextMcpWireOutcome as TRes; }
  if (cmd === "unwire_tool_context_mcp") { const id = String(args?.toolId ?? "claude-code"); previewMcpWired[id] = false; return true as TRes; }
  if (cmd === "list_recent_activity") return buildActivity(cfg) as TRes;
  if (cmd === "list_unified_activity") return buildActivity(cfg).map((e): T.UnifiedActivityEntryDto => ({ id: `u-${e.id}`, timestamp: e.timestamp, source: "door", actor: e.appName, status: e.status, title: e.summary, detail: `${e.destinationHost} · ${e.model}`, costText: e.costMicroUsd > 0 ? `$${(e.costMicroUsd / 1e6).toFixed(2)}` : null })) as TRes;
  if (cmd === "list_permission_grants") return structuredClone(previewGrants ?? buildGrants(cfg)) as TRes;
  if (cmd === "revoke_context_permission") { const cur = previewGrants ?? buildGrants(cfg); previewGrants = cur.filter((g) => g.id !== args?.grantId); return true as TRes; }
  if (cmd === "list_permission_audit") return (cfg.dataset === "empty" ? [] : cfg.dataset === "one" ? [{ id: "pa1", timestamp: NOW_ISO, appId: "app-1", appName: "Jo", scope: "read_memory", decision: "allowed", detail: "1 access" }] : [{ id: "paw1", timestamp: FUTURE_3D, appId: "app-w1", appName: `Christopher Alexander Montgomery III — ${LONG_EMAIL}`, scope: "external_publication", decision: "hard_blocked", detail: `Blocked publication to ${LONG_URL} (${XSS_LITERAL})` }]) as TRes;
  if (cmd === "list_private_inbox") return buildInbox(cfg) as TRes;
  if (cmd === "get_ai_profile") return structuredClone(aiProfile) as TRes;
  if (cmd === "list_knowledge_snapshots") return (cfg.dataset === "empty" ? [] : cfg.dataset === "one" ? [{ id: "ks1", kind: "combined", label: "Snapshot 1", sha256: "e3b0c442", byteLen: 1024, createdAt: NOW_ISO }] : [{ id: "ksw1", kind: "combined", label: `${LONG_PROJECT_NAME} — ${LONG_FILE_PDF}`, sha256: "9f8e7d6c5b4a4c3d8e2f1a0b9c8d7e6f", byteLen: 12_845_678, createdAt: FUTURE_3D }]) as TRes;
  if (cmd === "get_offline_data") return buildOfflineData(cfg) as TRes;
  if (cmd === "list_websites") {
    if (cfg.dataset === "empty") return [] as TRes;
    if (cfg.dataset === "one") return [{ id: "web-1", title: "1 saved site", url: "https://a.test", pageCount: 1, savedAt: NOW_ISO }] as TRes;
    const base = [
      { id: "web-w1", title: cfg.dataset === "demo" ? "Regents Cloak Security Architecture" : `${LONG_PROJECT_NAME} — Đặng Thị Ngọc Hân`, url: cfg.dataset === "demo" ? "https://docs.example.org/security" : LONG_URL, pageCount: cfg.dataset === "demo" ? 6 : 1284, savedAt: cfg.dataset === "worst" ? BAD_ISO : AGO_2H },
      ...(cfg.dataset === "worst" || cfg.dataset === "huge" ? [{ id: "web-w2", title: "", url: LONG_URL, pageCount: 1, savedAt: EPOCH_ISO }] : []),
    ];
    return (cfg.dataset === "huge" ? [...base, ...Array.from({ length: 300 }, (_, i) => ({ id: `web-h-${i}`, title: `Saved Reference Site #${i + 1}`, url: `https://example.org/docs/${i + 1}`, pageCount: 3, savedAt: AGO_12D }))] : base) as TRes;
  }
  if (cmd === "list_voice_notes") {
    if (cfg.dataset === "empty") return [] as TRes;
    if (cfg.dataset === "one") return [{ id: "vn-1", title: "1 voice note", durationSeconds: 1, source: "liveMic", transcript: "One short sentence.", created: NOW_ISO, localSummary: "1 summary.", actionItems: ["Follow up"], modelUsed: "inkling-mini" }] as TRes;
    return [{ id: "vn-w1", title: cfg.dataset === "demo" ? "Q4 architecture standup" : `Đặng Thị Ngọc Hân — ${LONG_FILE_PDF.replace(".pdf", ".m4a")}`, durationSeconds: cfg.dataset === "worst" ? 4_622_400 : 185, source: "importedAudio", transcript: cfg.dataset === "demo" ? "Confirm Windows and Linux release parity before Friday." : `${XSS_LITERAL}\n\n${LONG_DESC}`, created: cfg.dataset === "worst" ? BAD_ISO : AGO_2H, localSummary: cfg.dataset === "worst" ? `Summary for ${LONG_EMAIL} covering ${LONG_URL}` : "Reviewed Windows & Linux parity checklist.", actionItems: cfg.dataset === "worst" ? [`Email ${LONG_EMAIL}`, `Review ${LONG_FILE_PDF}`, "Benachrichtigungseinstellungen"] : ["Run Linux .deb smoke test"], modelUsed: cfg.dataset === "worst" ? LONG_MODEL_ID : "inkling-mini" }] as TRes;
  }
  if (cmd === "recipe_list") return (cfg.dataset === "empty" ? [] : [{ id: "rec-1", title: cfg.dataset === "worst" ? LONG_PROJECT_NAME : "Renewal & Auto-Renew Check", brief: "Flag auto-renewal clauses and notice periods.", phrases: ["auto-renew", "30 days notice"] }]) as TRes;
  if (cmd === "get_cloud_spend_summary") {
    if (cfg.dataset === "empty") return { timeframe: "30d", reportedCount: 0, estimatedCount: 0, unresolvedCount: 0, diemCreditsMicroUsd: 0, accountCreditsUsdMicroUsd: 0, walletStablecoinMicroUsd: 0, totalComputeMicroUsd: 0, providerBreakdowns: [] } satisfies T.CloudSpendSummaryDto as TRes;
    if (cfg.dataset === "one") return { timeframe: "30d", reportedCount: 1, estimatedCount: 0, unresolvedCount: 0, diemCreditsMicroUsd: 1_000_000, accountCreditsUsdMicroUsd: 1_000_000, walletStablecoinMicroUsd: 1_000_000, totalComputeMicroUsd: 1_000_000, providerBreakdowns: [{ providerId: "venice", providerName: "Venice", requestCount: 1, reportedCount: 1, estimatedCount: 0, unresolvedCount: 0, diemMicroUsd: 1_000_000, walletStablecoinMicroUsd: 0, totalComputeMicroUsd: 1_000_000, shareOfCompute: 1 }] } satisfies T.CloudSpendSummaryDto as TRes;
    return {
      timeframe: "30d", reportedCount: cfg.dataset === "worst" ? 1284 : 18, estimatedCount: cfg.dataset === "worst" ? 42 : 2, unresolvedCount: cfg.dataset === "worst" ? 12 : 0,
      diemCreditsMicroUsd: cfg.dataset === "worst" ? 12_345_678_900_000 : 1_850_000, accountCreditsUsdMicroUsd: cfg.dataset === "worst" ? 9_876_543_200_000 : 2_400_000, walletStablecoinMicroUsd: cfg.dataset === "worst" ? 12_345_678_900_000 : 570_000, totalComputeMicroUsd: cfg.dataset === "worst" ? 34_567_901_000_000 : 4_820_000,
      providerBreakdowns: [
        { providerId: "venice", providerName: cfg.dataset === "worst" ? `Direct Venice — Paramètres de confidentialité (${LONG_EMAIL})` : "Direct Venice", requestCount: cfg.dataset === "worst" ? 1284 : 12, reportedCount: 1284, estimatedCount: 0, unresolvedCount: 0, diemMicroUsd: cfg.dataset === "worst" ? 12_345_678_900_000 : 1_850_000, walletStablecoinMicroUsd: 500_000, totalComputeMicroUsd: cfg.dataset === "worst" ? 12_345_678_900_000 : 2_350_000, shareOfCompute: cfg.dataset === "worst" ? 1.42 : 0.49 },
        { providerId: "near", providerName: "NEAR AI Cloud TEE", requestCount: cfg.dataset === "worst" ? 1 : 8, reportedCount: 1, estimatedCount: 0, unresolvedCount: 0, diemMicroUsd: 0, walletStablecoinMicroUsd: 0, totalComputeMicroUsd: cfg.dataset === "worst" ? 0 : 2_470_000, shareOfCompute: cfg.dataset === "worst" ? 0 : 0.51 },
      ],
    } satisfies T.CloudSpendSummaryDto as TRes;
  }
  if (cmd === "list_provider_definitions") return [
    { id: "prime_inference", displayName: cfg.dataset === "worst" ? "Prime Intellect Confidential Compute (Benachrichtigungseinstellungen)" : "Prime Intellect", doorRoute: "prime_inference", baseUrl: cfg.dataset === "worst" ? LONG_URL : "https://api.pinference.ai/api/v1", torSupport: "Optional Tor", cancellationSemantics: "Best-effort cancel", supportedPlatforms: { macos: true, linux: true, windows: true }, privacyMatrix: { executionLocation: "Partner GPU cluster", accountLinkage: "API key", plaintextAccess: "Transient in memory", verificationStatus: "Policy documented", retentionPolicy: { kind: { transientWithErrorLogException: { days: 30 } }, policySource: cfg.dataset === "worst" ? LONG_URL : "https://docs.primeintellect.ai/privacy", checkedAt: "2026-12-08" } } },
    { id: "openrouter", displayName: "OpenRouter (ZDR)", doorRoute: "openrouter", baseUrl: "https://openrouter.ai/api/v1", torSupport: "Optional Tor", cancellationSemantics: "HTTP abort", supportedPlatforms: { macos: true, linux: true, windows: true }, privacyMatrix: { executionLocation: "Selected ZDR hosts", accountLinkage: "PKCE key", plaintextAccess: "Host-dependent", verificationStatus: "ZDR filter", retentionPolicy: { kind: "zeroDataRetention", policySource: "https://openrouter.ai/privacy", checkedAt: "2026-12-08" } } },
  ] satisfies T.ProviderDefinitionDto[] as TRes;
  if (cmd === "list_vault_wallets") return (cfg.dataset === "empty" ? [] : cfg.dataset === "one" ? [{ id: "w1", kind: "venice", address: "0x71C7656EC7ab88b098defB751B7401B5f6d8976F", label: "Jo", createdAt: NOW_ISO }] : [
    { id: "ww1", kind: "venice", address: "0x71C7656EC7ab88b098defB751B7401B5f6d8976F", label: cfg.dataset === "demo" ? "Venice Base Wallet" : `Aleksandra Wiśniewska-Kowalczyk — ${LONG_EMAIL}`, createdAt: AGO_2H },
    { id: "ww2", kind: "tempo", address: "0x90F8bf6A479f320ead074411a4B0e7944Ea8c9C1", label: cfg.dataset === "demo" ? "Boundless Tempo" : "Đặng Thị Ngọc Hân · Benachrichtigungseinstellungen", createdAt: AGO_12D },
  ]) as TRes;
  if (cmd === "get_wallet_balances") return (cfg.dataset === "empty" ? { totalFormattedUsd: "$0.00", totalEthText: null, isEthOnly: false, isLowBalance: false, exceedsBetaGuidance: false, chains: [] } : {
    totalFormattedUsd: cfg.dataset === "worst" ? "$12,345,678.90" : cfg.dataset === "one" ? "$1.00" : "$48.20", totalEthText: cfg.dataset === "worst" ? "1,284.500000 ETH" : "0.025 ETH", isEthOnly: false, isLowBalance: false, exceedsBetaGuidance: cfg.dataset === "worst",
    chains: [{ id: "base", name: cfg.dataset === "worst" ? "Base Mainnet — Paramètres de confidentialité et de sécurité" : "Base", assetLabel: "USDC", amountText: cfg.dataset === "worst" ? "$12,345,678.90" : "$32.00", detailText: cfg.dataset === "worst" ? `Exceeds beta cap for ${LONG_EMAIL} (${LONG_URL})` : "Venice & Surplus", hasBalance: true, address: "0x71C7656EC7ab88b098defB751B7401B5f6d8976F" }],
  }) satisfies T.ChainBalanceSummaryDto as TRes;
  if (cmd === "get_venice_credit_balance") return { apiKeyUsd: cfg.dataset === "worst" ? 12_345_678.9 : 14.2, apiKeyDiem: cfg.dataset === "worst" ? 1_284_567.89 : 12.5, apiKeyCanSpend: true, walletCreditUsd: cfg.dataset === "worst" ? 999_999.99 : 8.4, walletCreditStop: null, walletBaseUsdcMicro: cfg.dataset === "worst" ? 12_345_678_900_000 : 32_000_000, topUpLeastMicroUsd: 5_000_000, viaTor: true, apiKeyRateLimits: cfg.dataset === "worst" ? [{ model: LONG_MODEL_ID, requestsPerMinute: 1284, requestsPerDay: 1_000_000, tokensPerMinute: 12_840_000 }] : [] } satisfies T.VeniceCreditBalanceDto as TRes;
  if (cmd === "get_phase3_runtime_status" || cmd === "start_tor_daemon" || cmd === "stop_tor_daemon") {
    if (cmd === "start_tor_daemon") previewTorRunning = true;
    if (cmd === "stop_tor_daemon") previewTorRunning = false;
    return {
    torState: !previewTorRunning ? "stopped" : cfg.dataset === "worst" ? "starting" : "running", torBootstrapPercent: cfg.dataset === "worst" ? 142 : !previewTorRunning ? 0 : 100,
    torSummary: cfg.dataset === "worst" ? `Tor bootstrapping stuck at 142% — Đặng Thị Ngọc Hân · ${LONG_URL} · Paramètres de confidentialité et de sécurité` : !previewTorRunning ? "Tor stopped" : "Connected to Tor (100%)",
    torBinaryPath: osPath(cfg.os, "Cloak/sidecars/tor-expert-bundle/tor"), coverTargetCount: cfg.dataset === "one" ? 1 : cfg.dataset === "worst" ? 1284 : 12,
    hypervPreflight: { ready: cfg.dataset !== "worst", remediationPowershell: null, summary: cfg.os === "windows" ? "Hyper-V ready" : "KVM /dev/kvm ready", checks: [{ id: "virt", label: cfg.os === "windows" ? "Hyper-V platform" : "KVM hardware virtualization", ok: cfg.dataset !== "worst", detail: cfg.dataset === "worst" ? `Missing nested virtualization capability on ${osPath(cfg.os, "system/kvm-check")}` : "Verified" }] },
    vmState: cfg.dataset === "empty" ? "stopped" : "running", vmSummary: cfg.dataset === "worst" ? `Sealed VM running on 2,048 MiB overcommit — Benachrichtigungseinstellungen — ${LONG_EMAIL}` : "Sealed VM running", zkapiReady: cfg.dataset !== "empty",
    torStop: cfg.dataset === "worst" ? { title: cfg.os === "windows" ? "Tor daemon failed to bind local SOCKS port — Benachrichtigungseinstellungen" : "Tor daemon failed to bind owner-only Unix socket — Benachrichtigungseinstellungen", remedy: `Check permissions on ${osPath(cfg.os, cfg.os === "windows" ? "runtime/torrc" : "runtime/tor-socks.sock")} and restart Tor.`, startAgain: true } : null,
    vmStop: null, vmLastCheck: cfg.dataset === "worst" ? { passed: false, at: BAD_ISO } : { passed: true, at: AGO_2H },
  } satisfies T.Phase3RuntimeStatusDto as TRes; }
  if (cmd === "get_regents_account_state") return (cfg.dataset === "empty" ? { connected: false, suspendedByProfile: false, profileNotice: null, deviceId: null, account: null } : {
    connected: true, suspendedByProfile: false, profileNotice: null, deviceId: "dev-9f8e7d6c-5b4a-4c3d-8e2f-1a0b9c8d7e6f",
    account: { privyUserId: cfg.dataset === "worst" ? "did:privy:9f8e7d6c5b4a4c3d8e2f1a0b9c8d7e6f-northwind-enterprise" : "did:privy:clx98a2b3c4", handle: cfg.dataset === "worst" ? "@thisisaverylongusernamethatisallowed" : cfg.dataset === "one" ? "@a" : "@aleksandra", displayName: cfg.dataset === "worst" ? "Aleksandra Wiśniewska-Kowalczyk (Đặng Thị Ngọc Hân)" : cfg.dataset === "one" ? "J" : "Aleksandra K.", linkedWallets: [{ chainType: "ethereum", address: "0x71C7656EC7ab88b098defB751B7401B5f6d8976F", readOnly: false }], linkedDevices: [{ deviceId: "dev-1", platform: cfg.os, label: cfg.dataset === "worst" ? "Christopher Alexander Montgomery III — Workstation Benachrichtigungseinstellungen (Linux/Windows)" : "Workstation" }] },
  }) satisfies T.RegentsAccountStatusDto as TRes;
  if (cmd === "get_phone_companion_status") return (cfg.dataset === "empty" ? { available: true, detectedLanOrigin: null, savedTailscaleOrigin: null, fingerprint: "0000000000000000", pairedDeviceName: null, pendingDeviceName: null, requestId: null, inviting: false, hasGuardianBundle: false, inbox: [], approvals: [], problem: null } : {
    available: true, detectedLanOrigin: cfg.dataset === "worst" ? "https://192.168.1.242:8744/companion/northwind-enterprise-pairing-endpoint" : "https://192.168.1.42:8744", savedTailscaleOrigin: cfg.dataset === "worst" ? "https://workstation-aleksandra-wisniewska-kowalczyk.tail9f8e7d.ts.net:8744" : null,
    fingerprint: "9f8e7d6c5b4a4c3d", pairedDeviceName: cfg.dataset === "worst" ? "Aleksandra Wiśniewska-Kowalczyk’s iPhone 17 Pro Max (Đặng Thị Ngọc Hân)" : cfg.dataset === "one" ? "Jo" : "Sean’s iPhone", pendingDeviceName: null, requestId: null, inviting: false, hasGuardianBundle: true,
    inbox: cfg.dataset === "one" ? [{ id: "pi1", title: "1 thread", messageCount: 1, preview: "Hi" }] : [{ id: "piw1", title: cfg.dataset === "demo" ? "Voice capture from phone" : `Synced thread — ${LONG_PROJECT_NAME}`, messageCount: cfg.dataset === "worst" ? 1284 : 4, preview: cfg.dataset === "worst" ? `${LONG_EMAIL} · ${LONG_URL}` : "Notes from commute" }],
    approvals: cfg.dataset === "worst" ? [{ id: "pa1", kind: "spend", title: "Approve $12,345,678.90 Venice top-up", summary: LONG_URL, amountMicroUsd: 12_345_678_900_000, formattedAmount: "$12,345,678.90", reason: "Exceeds daily limit", status: "pending", createdAt: FUTURE_3D, expiresAt: FUTURE_3D }] : [],
    problem: null,
  }) satisfies T.PhoneCompanionStatusDto as TRes;
  if (cmd === "list_mesh_peers") return (cfg.dataset === "empty" ? [] : [{ id: "peer-1", name: cfg.dataset === "worst" ? "Christopher Alexander Montgomery III — Mac Studio M4 Ultra (Benachrichtigungseinstellungen)" : cfg.dataset === "one" ? "Jo" : "Studio Mac", baseUrl: cfg.dataset === "worst" ? "https://studio-aleksandra.tail9f8e7d.ts.net:8745/v1/mesh/inference" : "https://studio.tail123.ts.net:8745", spkiSha256Pin: "9f8e7d6c5b4a4c3d8e2f1a0b9c8d7e6f9f8e7d6c5b4a4c3d8e2f1a0b9c8d7e6f", ed25519PubkeyHex: "a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f90", enabled: true }]) as TRes;
  if (cmd === "get_offline_voice_status") return { state: cfg.dataset === "worst" ? "downloading" : "notDownloaded", downloadedBytes: cfg.dataset === "worst" ? 210_000_000 : 0, totalBytes: 418_066_432, currentFile: cfg.dataset === "worst" ? "onnx/supertonic-3-acoustic-encoder-fp16-benachrichtigungseinstellungen.onnx" : null, error: null, modelId: "Supertone/supertonic-3", revision: "3cadd1ee", loaded: false } satisfies T.OfflineVoiceStatusDto as TRes;
  if (cmd === "read_memory") return { parts: [{ name: "Cloak", bytes: cfg.dataset === "worst" ? 1_284_000_000 : 62_000_000 }, { name: "Window and helpers", bytes: cfg.dataset === "worst" ? 2_450_000_000 : 94_000_000 }, { name: "Local model", bytes: cfg.dataset === "empty" ? 0 : 3_400_000_000 }], total: cfg.dataset === "worst" ? 7_134_000_000 : 3_556_000_000 } satisfies T.MemoryDto as TRes;
  if (cmd === "get_cover_log") return (cfg.dataset === "empty" ? [] : [{ id: "cov-1", timestamp: cfg.dataset === "worst" ? FUTURE_3D : NOW_ISO, url: cfg.dataset === "worst" ? LONG_URL : "https://example.org/news", status: 200, bytes: cfg.dataset === "worst" ? 1_284_567 : 42_000, durationMs: cfg.dataset === "worst" ? 12_840 : 180 }]) as TRes;
  if (cmd === "started_commands") return (cfg.dataset === "empty" ? [] : [[osPath(cfg.os, "Cloak/sidecars/llama-server"), "--host", "127.0.0.1", "--port", "18080", "--model", osPath(cfg.os, LONG_FILE_PDF.replace(".pdf", ".gguf"))]]) as TRes;
  if (cmd === "read_session_log") return (cfg.dataset === "empty" ? [] : [`[${NOW_ISO}] door: listening on 127.0.0.1:8742`, ...(cfg.dataset === "worst" ? [`[${FUTURE_3D}] firewall: blocked ${LONG_EMAIL} -> ${LONG_URL}`] : [])]) as TRes;
  if (cmd === "get_trust_proofs_snapshot") return { profile: state.securityProfile, hardware: { allowsNear: true, model: cfg.dataset === "worst" ? LONG_MODEL_ID : "deepseek-ai/DeepSeek-V3.1", nearTor: true, torRunning: true, helperInstalled: true, requireSignature: true, freshness: "tenMinutes", check: { checkedAt: cfg.dataset === "worst" ? BAD_ISO : NOW_ISO, modelServers: cfg.dataset === "worst" ? 1284 : 4, gpus: cfg.dataset === "worst" ? 1024 : 32, tlsProtocol: "TLSv1.3", tlsCipherSuite: "TLS_AES_256_GCM_SHA384", tlsKeyExchange: "X25519MLKEM768", postQuantum: true, viaTor: true }, checkStop: null, sessions: [] }, release: { version: "0.9.4", binarySha256: "9f8e7d6c5b4a4c3d8e2f1a0b9c8d7e6f9f8e7d6c5b4a4c3d8e2f1a0b9c8d7e6f", signature: { status: "signed", detail: "Verified", signer: "Regents AI", thumbprint: "9f8e7d6c5b4a" }, updateKeyId: "minisign-2026", commands: [{ label: "Verify SHA-256", command: `sha256sum ${osPath(cfg.os, "regents-cloak-0.9.4.deb")}` }] }, expiry: { state: "deposit", expiresAt: cfg.dataset === "worst" ? BAD_ISO : FUTURE_3D }, expiryCare: { status: "scheduled", detail: cfg.dataset === "worst" ? `Scheduled via systemd user timer for ${LONG_EMAIL} — ${LONG_URL}` : "Reminders scheduled", autoWithdrawBeforeExpiry: true, reminders: [{ tag: "7d", fireAt: FUTURE_3D, title: "7 days left" }] }, receipts: [] } satisfies T.TrustProofsSnapshotDto as TRes;
  if (cmd === "get_provider_credentials_status") return { hasNearKey: cfg.dataset !== "empty", hasVeniceKey: cfg.dataset !== "empty", hasSurplusKey: cfg.dataset !== "empty", configuredProviders: cfg.dataset === "empty" ? [] : ["near", "venice", "surplus", "prime_inference", "openrouter"], nearSidecarAvailable: true, nearSidecarPath: osPath(cfg.os, "Cloak/sidecars/cloak-near"), senderSidecarAvailable: true, torSocksAvailable: cfg.dataset !== "empty", activeLocalServerUrl: state.localServerUrl } satisfies T.ProviderCredentialsStatusDto as TRes;
  if (cmd === "taskmarket_action") return handleTaskmarket(String(args?.action ?? ""), (args?.params ?? {}) as Record<string, unknown>, cfg) as TRes;
  if (cmd === "orbio_action") return handleOrbio(String(args?.action ?? ""), (args?.params ?? {}) as Record<string, unknown>, cfg) as TRes;
  if (cmd === "opengradient_action") return handleOpenGradient(String(args?.action ?? ""), (args?.params ?? {}) as Record<string, unknown>, cfg) as TRes;
  if (cmd === "secrets_broker_action") return {
    isRunning: cfg.dataset !== "empty", policy: { host_label: "devbox", op_path: "", allowed_vaults: cfg.dataset === "empty" ? [] : ["Agents"], ssh_keys: cfg.dataset === "empty" ? [] : ["devbox-ssh", "git-sign"], key_settings: { "git-sign": { cache_seconds: 900, git_signing_only: true } }, approval_cache_seconds: 0, ssh_approval_max_minutes: 30, approval_timeout_seconds: 60, error: null },
    knownHosts: cfg.dataset === "empty" ? [] : [{ id: "web01:SHA256:abc", alias: "web01", allNames: ["web01"], keyType: "ssh-ed25519", fingerprint: "SHA256:9f8e7d6c5b4a4c3d8e2f1a0b9c8d7e6f", rawLine: "web01 ssh-ed25519 AAAA" }],
    activeApprovals: cfg.dataset === "demo" ? [{ id: "a1b2c3", hosts: ["alice@web01"], keys: ["devbox-ssh"], why: "deploy release", secondsLeft: 720 }] : [],
    recentAudit: cfg.dataset === "empty" ? [] : [{ id: "aud-1", ts: NOW_ISO, kind: "secret", decision: "approved", host: "devbox", summary: "op://Agents/Staging/token", detail: "approved" }],
    opCliPath: cfg.os === "windows" ? "C:\\Program Files\\1Password CLI\\op.exe" : "/usr/local/bin/op", onePasswordAgentAvailable: true,
    biometricsLabel: cfg.os === "windows" ? "Windows Hello" : "Linux Polkit", localCliInstalled: true, remoteHost: "devbox", tunnelState: { state: "stopped" },
    secretsSocketPath: osPath(cfg.os, ".local/share/op-broker/secrets.sock"), agentSocketPath: osPath(cfg.os, ".local/share/op-broker/agent.sock"),
    baseDir: osPath(cfg.os, ".local/share/op-broker"), upstreamAgentPath: cfg.os === "windows" ? "\\\\.\\pipe\\openssh-ssh-agent" : "~/.1password/agent.sock",
    agentInstructionsSnippet: "op-remote read --reason \"<reason>\" \"op://Agents/Item/field\"",
  } satisfies T.SecretsBrokerSnapshotDto as TRes;
  if (cmd === "set_security_profile") { if (args?.profile) { const p = args.profile as T.SecurityProfile; state = { ...state, securityProfile: p, firewallSnapshot: { ...state.firewallSnapshot, securityProfile: p } }; } return structuredClone(state) as TRes; }
  if (cmd === "apply_firewall_preset") { if (args?.preset) state = { ...state, firewallLevel: args.preset as T.FirewallPreset }; return structuredClone(state) as TRes; }
  if (cmd === "update_firewall_rule") { if (args?.patch) state = { ...state, firewallSnapshot: { ...state.firewallSnapshot, ...(args.patch as Partial<T.FirewallSettingsSnapshot>) } }; return structuredClone(state) as TRes; }
  if (cmd === "update_spend_policy") { if (args?.patch) state = { ...state, spendPolicy: { ...state.spendPolicy, ...(args.patch as Partial<T.SpendPolicyDto>) } }; return structuredClone(state) as TRes; }
  if (cmd === "update_settings") { if (args?.patch) state = { ...state, ...(defined(args.patch as Record<string, unknown>) as Partial<T.AppStateSnapshot>) }; return structuredClone(state) as TRes; }
  if (cmd === "set_default_route") { state = { ...state, defaultRoute: (args?.route as T.DoorRoute) ?? state.defaultRoute }; return structuredClone(state) as TRes; }
  if (cmd === "restore_defaults") { resetMutableState(); return structuredClone(state) as TRes; }
  if (cmd === "scrub_preview") { const raw = String(args?.text ?? ""), has = /sk-[A-Za-z0-9_-]{8,}/.test(raw); return { scrubbed: raw.replace(/sk-[A-Za-z0-9_-]{8,}/g, "[REDACTED_SECRET]"), secretCount: has ? 1 : 0, secretKinds: has ? ["OpenAI API Key"] : [], entityCount: cfg.dataset === "worst" ? 1284 : 0 } satisfies T.ScrubPreviewResult as TRes; }
  if (cmd === "run_secret_firewall_demo") return { secretBlocked: true, bytesSent: cfg.dataset === "one" ? 1 : 0, detectedSecretKinds: ["Stripe Production Restricted Key"], maskedPiiOutput: `Email [EMAIL_1] about [URL_1]`, restoredPiiOutput: `Email ${LONG_EMAIL} about ${LONG_URL}`, piiRoundtripExact: true, shieldedEntityCount: cfg.dataset === "one" ? 1 : 2, summary: "Secret blocked locally." } satisfies T.SecretFirewallDemoResult as TRes;
  if (cmd === "get_neural_pii_status") return { status: { state: "ready" }, totalBytes: 12_687_769, formattedSize: "12.1 MB", modelVersion: "1.7.2", isInstalledOnDisk: true, buildInfo: null } satisfies T.NeuralPiiStatusSnapshot as TRes;
  if (cmd === "get_rewording_model") return { id: "small-lead-gguf-grammar", name: "Rewriter", state: "installed", totalBytes: 1_500_000_000, downloadedBytes: 1_500_000_000, needsMemoryGb: 2, fits: true, blocked: null, canReword: true } satisfies T.RewordingModelDto as TRes;
  if (cmd === "read_local_memory") return { userMd: cfg.dataset === "worst" ? LONG_DESC.slice(0, 1375) : "Prefers concise answers.", memoryMd: cfg.dataset === "worst" ? LONG_DESC.slice(0, 2200) : "Working on Cloak.", userLimit: 1375, memoryLimit: 2200, hasHermesMemories: false } satisfies T.LocalMemorySnapshotDto as TRes;
  if (cmd === "list_surplus_providers") return { providers: [{ id: "p1", name: cfg.dataset === "worst" ? "northwind-enterprise-confidential-provider.example.com" : "Confidential GPU EU", trusted: true, zdr: true, privacyLevel: "zero_retention" }] } satisfies T.SurplusProviderCatalog as TRes;
  if (cmd === "surplus_permit2_status") return { address: "0x71C7656EC7ab88b098defB751B7401B5f6d8976F", usdcBalanceMicroUsd: cfg.dataset === "worst" ? 12_345_678_900_000 : 32_000_000, allowanceMicroUsd: 50_000_000, approved: true } satisfies T.SurplusPermit2Status as TRes;
  if (cmd === "list_arc_bridges") return { cctpBurns: [], gatewayTransfers: [] } satisfies T.ArcBridges as TRes;
  if (cmd === "list_near_traces") return { shareTraces: false, tracesDir: osPath(cfg.os, "Cloak/traces"), exported: [] } satisfies T.NearTracesSnapshotDto as TRes;
  if (cmd === "get_zkapi_wallet_status") return { wallet: { view: { wallet: { hasNote: cfg.dataset !== "empty", pendingRequest: false, note: cfg.dataset === "empty" ? null : { noteId: 1, expiryTs: Math.floor(Date.now() / 1000) + 14 * 86400 } }, chain: { block: 21_480_999, time: Math.floor(Date.now() / 1000), paused: false, balanceWei: "25000000000000000", note: null } }, funding: { address: "0x71C7656EC7ab88b098defB751B7401B5f6d8976F", chainId: 1, ethBalance: "0.025", amount: cfg.dataset === "empty" ? null : 25_000_000, phase: "idle", depositStage: null, transactionHash: null }, withdrawal: { ethBalance: "0.025", privateBalance: cfg.dataset === "empty" ? 0 : 25_000_000, destination: null, noteId: null, phase: "idle", transactionHash: null }, returning: { ethBalance: "0.025", phase: "idle", destination: null, transactionHash: null } }, state: { kind: cfg.dataset === "empty" ? "none" : "ready" }, stop: null } satisfies T.ZkApiWalletStatusDto as TRes;
  if (cmd === "test_door_connection") return { ok: !state.doorPaused, statusCode: state.doorPaused ? 503 : 200, latencyMs: 4, modelCount: 2, summary: state.doorPaused ? "503 Paused · Connected Apps are paused." : "200 OK · 4ms · 127.0.0.1:8742 · Privacy Shield ON" } satisfies T.DoorConnectionCheck as TRes;
  if (cmd === "probe_connected_app") {
    const app = previewApps.find((a) => a.id === args?.appId);
    if (state.doorPaused || app?.paused) return { ok: false, statusCode: 503, latencyMs: 0, modelCount: 0, summary: "Paused · requests blocked" } satisfies T.DoorConnectionCheck as TRes;
    return { ok: true, statusCode: 200, latencyMs: 4, modelCount: args?.toolId ? 3 : 0, summary: "Working · 4ms · Firewall on" } satisfies T.DoorConnectionCheck as TRes;
  }
  if (cmd === "resolve_model_matrix" || cmd === "refresh_model_matrix") {
    const qwen4Entry: T.EvaluatedMatrixModelDto = { model: { id: "qwen4-35b-a3b-ud-q3", builtInModelName: "qwen4-35b-a3b-ud-q3", displayName: "Qwen4 35B-A3B (Vision · MoE)", family: "qwen4", role: "everyday", status: "recommended", platforms: ["windows", "linux"], backends: ["vulkan", "cuda", "cpu"], runtime: "llama.cpp", format: "gguf", repo: "unsloth/Qwen4-35B-A3B-GGUF", revision: "main", primaryFile: "Qwen4-35B-A3B-UD-Q3_K_XL.gguf", license: "apache-2.0", downloadGB: 18.8, workingMemoryGB: 21.5, minRamGiB: 32, minVramGiB: 0, minFreeDiskGiB: 25, minChipTier: 0, contextTokens: 32768, capabilities: { images: true, tools: true, streaming: true, reasoningEffort: true }, summary: "35B sparse MoE / 3B active + vision projector" }, recommended: true, recommendedRoles: ["everyday"], fitsRam: true, fitsVram: true, fitsDisk: true, fitNote: "18.8 GB · ~21.5 GB RAM" };
    const resolution: T.MachineMatrixResolutionDto = { matrixRevision: "2026-12-10.01", matchedTierId: `${cfg.os}-32gb`, matchedTierLabel: "32 GB Workstation", platform: cfg.os, guidance: "Recommended for your machine", defaultModelId: "inkling-2-mini-2.6", recommendedByRole: { everyday: "qwen4-35b-a3b-ud-q3" }, recommendedModels: [qwen4Entry], allowedModels: [qwen4Entry], diskConstrainedIds: [] };
    if (cmd === "resolve_model_matrix") return resolution as TRes;
    const known = new Set((args?.knownModelIds as string[] | undefined) ?? []);
    const added = known.has("qwen4-35b-a3b-ud-q3") ? [] : ["qwen4-35b-a3b-ud-q3"];
    return { status: state.securityProfile !== "privateCloud" || state.offlineSessionEnforced ? "offline" : added.length ? "updated" : "upToDate", matrixRevision: "2026-12-10.01", addedModelIds: added, resolution } satisfies T.ModelMatrixRefreshResultDto as TRes;
  }
  if (cmd === "get_launch_at_login") return false as TRes;
  if (cmd === "list_pinned_model_artifacts") return { artifacts: [], profiles: [], evaluations: [], activeArtifactId: null } satisfies T.PinnedArtifactStoreDto as TRes;
  if (cmd === "get_platform_isolation_posture") return { platform: cfg.os, level: "stagingDirectoryOnly", mechanism: "Private staging workspace (Job Objects are process/resource limits only)", note: "Preview mode" } satisfies T.PlatformIsolationPostureDto as TRes;
  if (cmd === "check_local_offline_readiness") return { workflowName: "Offline Local Chat", readyOffline: false, items: [], summary: "Preview mode" } satisfies T.OfflineReadinessReportDto as TRes;
  if (cmd === "get_hermes_status") return { detected: cfg.dataset !== "empty", hasDesktopApp: cfg.dataset !== "empty", desktopAppPath: osPath(cfg.os, "Hermes"), desktopVariant: "full", hasCli: cfg.dataset !== "empty", cliPath: osPath(cfg.os, "bin/hermes"), activeProfile: "default", profiles: cfg.dataset === "empty" ? [] : [{ name: "default", homeDir: "~/.hermes", configPath: "~/.hermes/config.yaml", isActive: true, providerWired: false, activeModelRouted: false, localAuxEnabled: false, contextMcpWired: false, pluginInstalled: false, hasMemories: true }] } satisfies T.HermesInstallationStatusDto as TRes;
  if (cmd === "wire_hermes_privacy") { const o = (args?.options ?? {}) as T.HermesWireOptionsDto; return { profileName: o.profileName ?? "default", configPath: "~/.hermes/config.yaml", pluginPath: "~/.hermes/plugins/model-providers/cloak", wire: { toolId: "hermes", toolName: "Hermes", mode: "nativeConfig", configPath: "~/.hermes/config.yaml", summary: "Privacy ON for Hermes (preview).", launchHint: "Open Hermes Desktop or run `hermes`." }, activeModelSwitched: o.switchActiveModel ?? true, localAuxEnabled: Boolean(o.localAuxEnabled) } satisfies T.HermesWireOutcomeDto as TRes; }
  if (cmd === "unwire_hermes_privacy") return true as TRes;
  if (cmd === "audit_hermes_cloud_migration") return { profileName: (args?.profileName as string | null) ?? "default", scannedFiles: 2, secretFindingCount: 0, piiFindingCount: 0, clean: true, findings: [], summary: "Scanned 2 file(s) in Hermes profile `default`: no secrets or personal identifiers detected (.env excluded)." } satisfies T.HermesCloudAuditReportDto as TRes;
  if (cmd === "export_hermes_cloud_bundle") return { profileName: (args?.profileName as string | null) ?? "default", outputDir: "~/cloak-hermes-bundle", exportedAt: NOW_ISO, files: [], excludedFiles: [".env (never exported)"], totalSecretsRedacted: 0, totalPiiMasked: 0, bundleSha256: "preview0000", summary: "Exported scrubbed Hermes bundle (preview)." } satisfies T.HermesCloudBundleExportDto as TRes;
  if (cmd === "get_hermes_remote_mcp_status") return { allowedByProfile: true, blockedReason: null, activeLeases: [] } satisfies T.HermesRemoteMcpStatusDto as TRes;
  if (cmd === "create_hermes_remote_mcp_lease") return { lease: { id: "lease-1", label: String(args?.label ?? "Cloud Agent"), tokenPrefix: "cloak-rmcp-preview", createdAt: NOW_ISO, expiresAt: FUTURE_3D, remainingMinutes: Number(args?.ttlMinutes ?? 60), allowedTools: ["cloak_get_profile", "cloak_search_library", "cloak_get_projects"], callCount: 0, secretsRedactedCount: 0 }, oneTimeToken: "cloak-rmcp-preview", sshTunnelCommand: "ssh -N -R 127.0.0.1:8743:127.0.0.1:8742 <user>@<host>", tailscaleServeCommand: "tailscale serve --https=8743 http://127.0.0.1:8742/v1/context/mcp", remoteMcpJsonSnippet: JSON.stringify({ mcpServers: { "cloak-desktop-vault": { type: "http", url: "http://127.0.0.1:8743/v1/context/mcp", headers: { Authorization: "Bearer cloak-rmcp-preview" } } } }, null, 2), remoteHermesYamlSnippet: "mcp_servers:\n  cloak-desktop-vault:\n    url: http://127.0.0.1:8743/v1/context/mcp" } satisfies T.HermesRemoteMcpCreateOutcomeDto as TRes;
  if (cmd === "revoke_hermes_remote_mcp_lease") return 1 as TRes;
  if (cmd === "list_bridge_transfers" || cmd === "smart_private_suggestions" || cmd === "ran_agent_chats" || cmd === "check_local_model_updates" || cmd === "search_rag") return [] as unknown as TRes;
  if (cmd === "check_latest_crash" || cmd === "get_active_permission_prompt") return null as unknown as TRes;
  return undefined as unknown as TRes;
}

function handleTaskmarket(action: string, p: Record<string, unknown>, cfg: PreviewConfig): unknown {
  if (action === "browse_tasks") { const tasks = buildTasks(cfg); return { raw: { tasks }, tasks }; }
  if (action === "build_harness_launch_plan") { const ws = String(p.workspacePath ?? "/tmp/ws"), tid = String(p.toolId ?? "claude-code"), tn = String(p.toolName ?? tid); return { toolId: tid, toolName: tn, mode: "cliTerminal", command: tid, args: [ws], cwd: ws, env: { CLOAK_TASK_ID: String(p.taskId ?? "") }, clipboardPrompt: String(p.promptSeed ?? ""), shellCommand: `cd '${ws}' && CLOAK_TASK_ID='${String(p.taskId ?? "")}' ${tid}` } satisfies T.HarnessLaunchPlanDto; }
  if (action === "wallet_balance") return { chainId: tmSnap.config.chainId, walletAddress: tmSnap.config.wallet.walletAddress ?? "0x0", nativeSymbol: "ETH", nativeWei: cfg.dataset === "worst" ? "12345678901234567890123456" : "25000000000000000", stableSymbol: "USDC", stableMicroUsd: cfg.dataset === "worst" ? 12_345_678_900_000 : 48_200_000, rpcError: cfg.dataset === "worst" ? `RPC quorum disagreement across 3 endpoints at ${LONG_URL} (Benachrichtigungseinstellungen)` : null } satisfies T.TaskmarketWalletBalanceDto;
  if (action === "recommend_model") return { category: "docs", modelId: cfg.dataset === "worst" ? LONG_MODEL_ID : "inkling-mini", adapterId: cfg.dataset === "worst" ? "adapter-benachrichtigungseinstellungen-v12" : null, rationale: "Local synthesis", fitsHardware: true, installed: true, missingCapability: null } satisfies T.TaskmarketModelRecommendationDto;
  if (action === "legal_status") return { accepted: cfg.dataset !== "empty", hasLocalReceipt: cfg.dataset !== "empty", walletAddress: tmSnap.config.wallet.walletAddress, currentBundleVersion: "2026-10-draft-5", currentBundleDigest: "9f8e7d6c5b4a", localBundleDigest: "9f8e7d6c5b4a", acceptanceAvailable: cfg.dataset === "empty", enforcementEnabled: cfg.dataset === "empty", bundleStatus: cfg.dataset === "empty" ? "approved" : "draft", policies: [{ key: "Terms of Service — Paramètres de confidentialité", url: LONG_URL, version: "2026-10-draft-5", sha256: "9f8e7d6c" }] } satisfies T.TaskmarketLegalStatusDto;
  if (action === "legal_documents") return { bundleVersion: "2026-10-draft-5", bundleDigest: "9f8e7d6c5b4a", bundleStatus: "draft", effectiveAt: null, publishedAt: NOW_ISO, acceptanceAvailable: false, enforcementEnabled: false, acceptanceStatement: "I agree to the combined Taskmarket Terms.", sections: [{ key: "Terms of Service", title: "Terms of Service", version: "2026-10-draft-5", url: LONG_URL, sha256: "sha256:9f8e7d6c", sha256Verified: true, markdown: "# Taskmarket Terms of Service\n\nPreview draft terms." }, { key: "Privacy Policy", title: "Privacy Policy", version: "2026-10-draft-5", url: LONG_URL, sha256: "sha256:9f8e7d6c", sha256Verified: true, markdown: "# Privacy Policy\n\nMinimal data policy." }], combinedMarkdown: "# Taskmarket Legal Terms & Policies\n\nVersion: 2026-10-draft-5\n\n---\n\n# Taskmarket Terms of Service\n\nPreview draft terms.", fromCache: false, versionChangedSinceCache: false, enforcementActivatedSinceCache: false } satisfies T.TaskmarketCombinedLegalDocDto;
  if (action === "cloak_base_wallets") {
    if (cfg.dataset === "empty") return { wallets: [], torReady: true };
    if (cfg.dataset === "one") return { wallets: [{ kind: "taskmarket", group: "work", label: "J", address: "0x71C7656EC7ab88b098defB751B7401B5f6d8976F", stableMicroUsd: 1_000_000, nativeWei: "0", balanceChecked: true }], torReady: true };
    if (cfg.dataset === "worst") return { wallets: [{ kind: "taskmarket", group: "work", label: `Aleksandra Wiśniewska-Kowalczyk · Benachrichtigungseinstellungen · Đặng Thị Ngọc Hân (${XSS_LITERAL})`, address: "0x71C7656EC7ab88b098defB751B7401B5f6d8976F", stableMicroUsd: 12_345_678_900_000, nativeWei: "0", balanceChecked: true }, { kind: "venice", group: "cloud", label: "نور الهدى عبد الرحمن · 👩🏽‍💻 Priya — Venice Base", address: "0x90F8bf6A479f320ead074411a4B0e7944Ea8c9C1", stableMicroUsd: 37_814_200, nativeWei: "2500000000000000", balanceChecked: true }], torReady: true };
    return { wallets: [{ kind: "taskmarket", group: "work", label: "Taskmarket Base Wallet", address: "0x71C7656EC7ab88b098defB751B7401B5f6d8976F", stableMicroUsd: 14_370_000, nativeWei: "0", balanceChecked: true }, { kind: "venice", group: "cloud", label: "Venice Base Wallet", address: "0x90F8bf6A479f320ead074411a4B0e7944Ea8c9C1", stableMicroUsd: 12_500_000, nativeWei: "2500000000000000", balanceChecked: true }], torReady: true };
  }
  if (action === "wire_agent_mcp") return { toolId: String(p.toolId ?? "claude-code"), toolName: "Claude Code", configPath: "~/.claude.json", summary: "Wired cloak-context MCP", mcpUrl: "http://127.0.0.1:8742/v1/context/mcp" };
  if (action === "base_transfer_tor") { if (p.gasSponsorKind) throw new Error("Cross-wallet gas sponsorship is disabled."); return { txHash: "0xabc123def4567890abc123def4567890abc123def4567890abc123def4567890", chainId: 8453, from: "0x71C7656EC7ab88b098defB751B7401B5f6d8976F", to: String(p.to ?? ""), asset: "USDC", amountAtomic: String(p.amountAtomic ?? "10000000"), viaTor: true, gasSponsoredBy: null }; }
  if (action === "relay_base_permit_tor") return { requestId: "0x17960969676800bf1123ebdffe17aae2f58c99cb6e2ddd6eaaa38e4112761581", status: "submitted", from: "0x71C7656EC7ab88b098defB751B7401B5f6d8976F", to: String(p.to ?? ""), destinationChainId: 1, destinationAsset: "ETH", amountInMicroUsd: Number(p.amountMicroUsd ?? 10000000), amountOutFormatted: cfg.dataset === "worst" ? "0.037814219876" : "0.0067", viaTor: true };
  if (action === "action_queue") return { address: tmSnap.config.wallet.walletAddress ?? undefined, items: cfg.dataset === "worst" ? [{ taskId: "task-w1", action: "review_submission", priority: "high", reason: `Pending review for ${LONG_EMAIL}` }] : [] };
  if (action === "list_submissions") return { taskId: String(p.taskId ?? "task-w1"), count: 1, submissions: [{ submissionId: "sub-1", workerAddress: "0x90F8bf6A479f320ead074411a4B0e7944Ea8c9C1", status: "submitted", artifactCount: 1, artifacts: [] }] };
  if (action === "get_submission_manifest") return { taskId: String(p.taskId ?? "task-w1"), submissionId: "sub-1", artifacts: [{ key: "deliverables/result.pdf", fileName: LONG_FILE_PDF, mimeType: "application/pdf", sizeBytes: 10_485_760, role: "deliverable", sha256: "9f8e7d6c5b4a4c3d8e2f1a0b9c8d7e6f", hasSha256: true }], allArtifactsHaveSha256: true };
  return structuredClone(tmSnap);
}

function handleOrbio(action: string, p: Record<string, unknown>, cfg: PreviewConfig): unknown {
  const ds = cfg.dataset, cid = "orbio_app_5lT7ZcfV-CrUUIpb8hw2-w", exp = Math.floor(Date.now() / 1000) + 3600;
  const worstChecks = [`id-1 (9.1): pass — Intel TDX DCAP quote verified against ${LONG_URL}`, `id-2 (9.1): pass — keyset digest 9f8e7d6c5b4a4c3d8e2f1a0b9c8d7e6f9f8e7d6c5b4a4c3d8e2f1a0b9c8d7e6f`, `id-3 (9.1): pass — Benachrichtigungseinstellungen · Đặng Thị Ngọc Hân · ${XSS_LITERAL}`];
  const makeReceipt = (i: number, provider: "phala" | "near" | "orbio-private", outcome: string): T.OrbioVerificationReceiptDto => ({
    operationId: `9f8e7d6c-5b4a-4c3d-8e2f-1a0b9c8d7e${String(i).padStart(2, "0")}`, receiptId: `rcpt_${i}_9f8e7d6c5b4a4c3d8e2f1a0b9c8d7e6f`, servingProvider: provider,
    model: i === 0 && ds === "worst" ? LONG_MODEL_ID : i === 1 ? "phala/deepseek-v4.1-flash-1017-uncensored" : "orbio/deepseek-v4.1-flash-uncensored",
    protocol: provider === "phala" ? "Phala E2EE v2 (Gateway Attested)" : provider === "near" ? "NEAR E2EE v3 (TDX + NVIDIA GPU)" : "Orbio-Private E2EE v3 (Compose-Pinned)", outcome,
    scope: { provider, softwareTrust: provider === "orbio-private" ? "orbio" : provider, keySource: provider === "phala" ? "https://inference.phala.com" : provider === "near" ? "https://cloud-api.near.ai" : "orbio-gateway-relay", upstreamEvidence: provider === "phala" ? "attested-gateway-assertion" : "model-enclave-signature", composePinned: provider === "orbio-private", keyCustodyAppraised: false, honestyNote: ds === "worst" ? `${LONG_DESC.slice(0, 420)} (${XSS_LITERAL})` : "Verified locally; key custody is not appraised." },
    attestationChecks: ds === "worst" ? worstChecks : ["id-1: pass — hardware quote verified"], receiptChecks: ds === "worst" ? [`receipt-1: pass — ${LONG_EMAIL}`] : ["receipt-1: pass — signature verified"],
    promptTokens: ds === "worst" ? 1_048_576 : 420, completionTokens: ds === "worst" ? 262_144 : 185, costStatus: outcome === "evidenceVerified" ? "settled" : "costPending",
    chargeNotice: outcome === "evidenceVerified" ? null : "Answer unavailable. Charge status pending.", recordedAt: ds === "worst" ? (i === 0 ? FUTURE_3D : i === 1 ? EPOCH_ISO : BAD_ISO) : NOW_ISO,
  });
  if (action === "status") {
    if (ds === "empty") return { connection: { state: "disconnected", allowedInCurrentProfile: true, profileNotice: null, clientId: cid, grantedScopes: [], expiresAtUnix: null, keyInfo: null, uncertainReason: null }, incognitoWorkerReady: false, incognitoWorkerDetail: "Install Orbio Incognito runtime pack.", torQualified: false, recentReceipts: [], unresolvedOperations: 0 } satisfies T.OrbioSuiteStatusDto;
    if (ds === "one") return { connection: { state: "connected", allowedInCurrentProfile: true, profileNotice: null, clientId: cid, grantedScopes: ["balance"], expiresAtUnix: exp, keyInfo: { balanceUsd: 1, usageUsd: 0, limitUsd: 10, appFeeBps: 1, label: "J", scopes: ["balance"], checkedAt: NOW_ISO }, uncertainReason: null }, incognitoWorkerReady: true, incognitoWorkerDetail: "Pinned Node + worker", torQualified: true, recentReceipts: [makeReceipt(1, "phala", "evidenceVerified")], unresolvedOperations: 1 } satisfies T.OrbioSuiteStatusDto;
    if (ds === "worst") return { connection: { state: "refreshUncertain", allowedInCurrentProfile: true, profileNotice: null, clientId: cid, grantedScopes: ["balance", "inference", "tools", "social", "infra", "customer-feedback-from-enterprise-onboarding", "benachrichtigungseinstellungen", "org:read", "org:write", "audit:export", "billing:admin", "webhooks:manage"], expiresAtUnix: 0, keyInfo: { balanceUsd: 12_345_678.900000002, usageUsd: -42.5, limitUsd: Number.NaN, appFeeBps: 1284, label: `Aleksandra Wiśniewska-Kowalczyk · ${LONG_EMAIL}`, scopes: [], checkedAt: BAD_ISO }, uncertainReason: `Refresh failed against ${LONG_URL} for ${LONG_EMAIL} (${XSS_LITERAL}) — Paramètres de confidentialité et de sécurité.` }, incognitoWorkerReady: true, incognitoWorkerDetail: osPath(cfg.os, "runtime-packs/orbio_incognito/worker/src/worker.mjs"), torQualified: true, recentReceipts: [makeReceipt(0, "phala", "evidenceVerified"), makeReceipt(1, "near", "unverifiedOutcomeUnknown"), makeReceipt(2, "orbio-private", "evidenceVerified")], unresolvedOperations: 1284, lastOauthError: `OAuth callback failed: ${LONG_URL} (${XSS_LITERAL})` };
    if (ds === "huge") return { connection: { state: "connected", allowedInCurrentProfile: true, profileNotice: null, clientId: cid, grantedScopes: ["balance", "inference", "tools", "social", "infra"], expiresAtUnix: exp, keyInfo: { balanceUsd: 1_284.5, usageUsd: 42.1, limitUsd: 5000, appFeeBps: 50, label: "Northwind", scopes: ["balance", "inference", "tools", "social", "infra"], checkedAt: NOW_ISO }, uncertainReason: null }, incognitoWorkerReady: true, incognitoWorkerDetail: "Ready", torQualified: true, recentReceipts: Array.from({ length: 1000 }, (_, i) => makeReceipt(i, i % 3 === 0 ? "phala" : i % 3 === 1 ? "near" : "orbio-private", i % 10 === 0 ? "unverifiedOutcomeUnknown" : "evidenceVerified")), unresolvedOperations: 100 } satisfies T.OrbioSuiteStatusDto;
    return { connection: { state: "connected", allowedInCurrentProfile: true, profileNotice: null, clientId: cid, grantedScopes: ["balance", "inference"], expiresAtUnix: exp, keyInfo: { balanceUsd: 14.5, usageUsd: 1.25, limitUsd: 100, appFeeBps: 50, label: "Cloak", scopes: ["balance", "inference"], checkedAt: NOW_ISO }, uncertainReason: null }, incognitoWorkerReady: true, incognitoWorkerDetail: "Ready", torQualified: true, recentReceipts: [makeReceipt(1, "phala", "evidenceVerified")], unresolvedOperations: 0 } satisfies T.OrbioSuiteStatusDto;
  }
  if (action === "list_private_models") return ds === "empty" ? [] : ds === "one" ? [{ provider: "phala", id: "deepseek/deepseek-v3.2", name: "DeepSeek V3.2", contextLength: 163840, maxOutputTokens: 64000, inputUsdPerMtok: 1.0, outputUsdPerMtok: 1.0 }] : Array.from({ length: ds === "huge" ? 1000 : ds === "worst" ? 12 : 4 }, (_, i) => ({ provider: i % 3 === 0 ? "phala" : i % 3 === 1 ? "near" : "orbio-private", id: i === 0 && ds === "worst" ? LONG_MODEL_ID : i % 3 === 0 ? `phala/model-${i}` : i % 3 === 1 ? `deepseek-ai/DeepSeek-V4.1-${i}` : "orbio/deepseek-v4.1-flash-uncensored", name: i === 0 && ds === "worst" ? `Đặng Thị Ngọc Hân — Benachrichtigungseinstellungen (${XSS_LITERAL})` : `Private Model #${i + 1}`, contextLength: 1_048_576, maxOutputTokens: 262_144, inputUsdPerMtok: 0.3, outputUsdPerMtok: 1.2 }));
  if (action === "list_gateway_models") return ds === "empty" ? [] : Array.from({ length: ds === "huge" ? 1000 : ds === "one" ? 1 : ds === "worst" ? 25 : 6 }, (_, i) => ({ id: i === 0 && ds === "worst" ? LONG_MODEL_ID : i === 1 && ds === "worst" ? `نور-الهدى-عبد-الرحمن/${LONG_TAG}` : `provider-${i}/model-${i}`, name: `Gateway Model ${i + 1}`, contextLength: 131072, supportsTools: i % 2 === 0, supportsVision: i % 3 === 0, inputUsdPerMtok: 0.13, outputUsdPerMtok: 0.5 }));
  if (action === "list_tools") return ds === "empty" ? [] : Array.from({ length: ds === "huge" ? 1000 : ds === "one" ? 1 : 6 }, (_, i) => ({ name: i === 0 && ds === "worst" ? "social.post.enterprise.benachrichtigungseinstellungen.publish" : i === 0 ? "web.search" : `tool.item.${i}`, description: i === 0 && ds === "worst" ? LONG_DESC.slice(0, 320) : "Hosted Orbio tool outside enclave.", category: "general", requiresSocialScope: i === 0, requiresPublishConsent: i === 0, estimatedCostMicroUsd: i === 0 ? 18_700 : 5_500 }));
  if (action === "list_infra_tools") return ds === "empty" ? [] : Array.from({ length: ds === "huge" ? 1000 : ds === "one" ? 1 : 6 }, (_, i) => ({ name: i === 0 && ds === "worst" ? "workspace.enterprise.benachrichtigungseinstellungen.create" : i === 0 ? "infra.status" : `workspace.op.${i}`, description: i === 0 && ds === "worst" ? LONG_DESC.slice(0, 300) : "Managed infrastructure action.", mutatesRemoteState: i > 0, requiresExpiryConsent: i > 0 }));
  if (action === "run_private_text") { const prov = String(p.provider ?? "phala") as "phala" | "near" | "orbio-private"; return { operationId: "9f8e7d6c-5b4a-4c3d-8e2f-1a0b9c8d7e6f", provider: prov, model: String(p.model ?? LONG_MODEL_ID), text: ds === "worst" ? `${XSS_LITERAL}\n\n${LONG_URL}\n\n${LONG_DESC}` : "Attested private text response verified locally.", reasoning: null, receipt: makeReceipt(0, prov, "evidenceVerified") } satisfies T.OrbioPrivateTextResultDto; }
  if (action === "call_tool") return { result: ds === "worst" ? { url: LONG_URL, email: LONG_EMAIL, html: XSS_LITERAL, raw: LONG_DESC } : { ok: true, hits: 3 } };
  if (action === "call_infra") return { result: ds === "worst" ? { id: "9f8e7d6c-5b4a-4c3d-8e2f-1a0b9c8d7e6f", endpoint: LONG_URL } : { status: "ok" }, chargeNotice: ds === "worst" ? `Funded workspace active — ${LONG_URL}` : null };
  return { ok: true };
}

function handleOpenGradient(action: string, _p: Record<string, unknown>, cfg: PreviewConfig): unknown {
  const ds = cfg.dataset, pcr = "0x9f8e7d6c5b4a4c3d8e2f1a0b9c8d7e6f9f8e7d6c5b4a4c3d8e2f1a0b9c8d7e6f", wallet = "0x71C7656EC7ab88b098defB751B7401B5f6d8976F";
  const makeReceipt = (i: number, verified: boolean) => ({ operationId: `og-op-${i}-9f8e7d6c-5b4a-4c3d-8e2f-1a0b9c8d7e6f`, mode: i % 2 === 0 ? "opengradient_private" : "opengradient_verified", model: i === 0 && ds === "worst" ? LONG_MODEL_ID : i === 1 && ds === "worst" ? `نور-الهدى-عبد-الرحمن/${LONG_TAG}` : "anthropic/claude-haiku-4-5", upstreamProvider: i === 0 && ds === "worst" ? "Paramètres de confidentialité et de sécurité" : "Anthropic", recordedAt: ds === "worst" ? (i === 0 ? FUTURE_3D : i === 1 ? EPOCH_ISO : BAD_ISO) : NOW_ISO, verifiedLocally: verified, teeEndpoint: ds === "worst" ? `https://enclave-northwind-holdings-us-east-1-prod-9f8e7d6c.example.com:8443/v1/chat/completions?id=${LONG_TAG}` : "https://tee-1.opengradient.ai:8443", pcrHash: pcr, paymentTxHash: i % 2 === 1 ? "0x4b1f9f8e7d6c5b4a4c3d8e2f1a0b9c8d7e6f9f8e7d6c5b4a4c3d8e2f1a0b9c8d" : null, settlementMode: i % 2 === 1 ? (ds === "worst" ? "batchHashed" : "private") : null, costStatus: verified ? "settled" : "costPending", disclosure: ds === "worst" ? `${LONG_DESC.slice(0, 300)} (${XSS_LITERAL})` : "Upstream LLM sees plaintext." });
  const receipts = ds === "empty" ? [] : ds === "one" ? [makeReceipt(0, true)] : Array.from({ length: ds === "huge" ? 1000 : ds === "worst" ? 14 : 3 }, (_, i) => makeReceipt(i, !(ds === "worst" && i === 1)));
  if (action === "recent_receipts") return receipts;
  if (action === "status") {
    const base = { allowedInCurrentProfile: true, profileNotice: null as string | null, relayUrl: "https://chat-api.memchat.io/api/v1/developer/ohttp", registryRpcUrl: "https://mainnet.base.org", expectedPcrHash: null as string | null, settlementMode: "private", verifyBeforeRelease: true, walletAddress: wallet as string | null, paymentUncertainPending: false, unresolvedOperations: 0, recentReceipts: receipts };
    if (ds === "empty") return { ...base, authKind: "none", accountEmail: null, walletAddress: null, recentReceipts: [] };
    if (ds === "one") return { ...base, authKind: "chatSession", accountEmail: "a@b.test", expectedPcrHash: pcr, unresolvedOperations: 1 };
    if (ds === "worst") return { ...base, profileNotice: `Restricted by Paramètres de confidentialité et de sécurité (${LONG_EMAIL})`, authKind: "chatSession", accountEmail: LONG_EMAIL, relayUrl: LONG_URL, registryRpcUrl: LONG_URL, expectedPcrHash: pcr, settlementMode: "batchHashed", paymentUncertainPending: true, unresolvedOperations: 1284 };
    return { ...base, authKind: "developerApiKey", accountEmail: null };
  }
  if (action === "list_active_tees") return ds === "empty" ? [] : Array.from({ length: ds === "huge" ? 1000 : ds === "one" ? 1 : ds === "worst" ? 8 : 2 }, (_, i) => ({ teeId: `tee-${i}-9f8e7d6c5b4a4c3d8e2f1a0b9c8d7e6f`, endpoint: i === 0 && ds === "worst" ? `https://enclave-northwind-holdings-us-east-1-prod-benachrichtigungseinstellungen.example.com:8443/v1/ohttp/${LONG_TAG}` : `https://tee-${i + 1}.opengradient.ai:8443`, paymentAddress: wallet, pcrHash: pcr, hasOhttp: i % 2 === 0, hasTlsPin: true }));
  if (action === "opg_status") return { address: wallet, opgBalanceDisplay: ds === "worst" ? "12,345,678.901234567890123456" : ds === "empty" ? "0" : "42.50", ethBalanceWei: ds === "worst" ? "0" : "25000000000000000", permit2AllowanceDisplay: ds === "worst" ? "115792089237316195423570985008687907853269984665640564039457.584007913129639935" : "5.00", hasMinimumGas: ds !== "worst" };
  if (action === "doctor") return { activeTeeCount: ds === "empty" ? 0 : ds === "one" ? 1 : ds === "worst" ? 1284 : 3 };
  if (action === "start_cli_auth") return { authUrl: ds === "worst" ? LONG_URL : "https://hub.opengradient.ai/cli-auth?callback=http://127.0.0.1:17661", callbackPort: 17661 };
  if (action === "opg_approve_permit2") return { txHash: "0x4b1f9f8e7d6c5b4a4c3d8e2f1a0b9c8d7e6f9f8e7d6c5b4a4c3d8e2f1a0b9c8d" };
  return { ok: true };
}
