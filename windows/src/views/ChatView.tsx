import { lazy, memo, Suspense, useCallback, useDeferredValue, useEffect, useEffectEvent, useLayoutEffect, useMemo, useRef, useState, useSyncExternalStore, type ReactNode } from "react";
import { getCurrentWebview, type DragDropEvent } from "@tauri-apps/api/webview";
import {
  AudioWaveform, BookOpen, Brain, CheckCircle2, ChevronDown, CircleStop, Cloud, CodeXml, Cpu, Download,
  Eraser, Eye, Gauge, GitBranch, Hammer, Hash, Info, LoaderCircle, Lock, PanelLeft, Paperclip, PencilLine, Play,
  Send, Shield, ShieldAlert, ShieldCheck, Smartphone, Sparkles, Trash2, TriangleAlert, Undo2, Volume2, Waypoints, X, Zap,
} from "lucide-react";
import {
  DOOR_ROUTE_META, RESPONSE_EFFORT_META, SECURITY_PROFILE_META, enforcesPromptRewriting, firstStop, formatMicroUsd, isUnavailableBoundless,
  modelFixTitle, routeAllowedInProfile, routeRewords, type AgentStep, type AppSettingsPatch, type AppStateSnapshot,
  type ChatAttachment, type ChatHistoryMessage, type ChatTurnFailure, type ChatTurnRequest, type ChatTurnResponse,
  type ChatTurnReview, type DiscoveredLocalServerDto, type DoorRoute, type FirewallRulePatch, type GgufCatalogSnapshotDto,
  type GgufModelStatusDto, type ManagedLlamaStatusDto, type ModelStop, type NearTracesSnapshotDto, type Phase3RuntimeStatusDto,
  type ProviderCredentialsStatusDto, type RagFolderDto, type ResponseEffort, type RewordOutcomeDto,
  type RewordingModelDto, type SmartPrivatePreset, type SmartPrivateSuggestionDto,
  type Stop, type StopPart, type TokenCounts, type TurnWording, type VenicePays,
} from "../types/cloak";
import { cloakIpc, isRecording, isTauriRuntime, pickAttachmentFiles, plural } from "../lib/ipc";
import { errText, formatBytesProgress, formatGbValue, formatInt } from "../lib/format";
import { useDismissOnOutsideOrEscape, useLocalStorageState, useScrubPreview, useSeqGuard, useTauriEvent, useWindowKeydown } from "../lib/hooks";
import { isFeatured32GbModel, isGgufRunnable, startManagedLlamaChecked, useModelDownloads } from "../lib/localModels";
import { deviceNoun, sampleLocalPath, sealedVmIsolationDetail, sealedVmPaymentDiskLabel, secretBackingName, type CloakPlatform } from "../lib/platform";
import { readAloud, stopReading, toggleReading, useReading } from "../lib/readAloud";
import { useDictation } from "../lib/voiceCapture";
import { getQuickstartBadgeState } from "../lib/codingAgentQuickstart";
import {
  BOUNDLESS_DEFAULT_MODEL, NEAR_CATALOG, NEAR_DEFAULT_MODEL, PHALA_DEFAULT_MODEL, SURPLUS_CATALOG, SURPLUS_DEFAULT_MODEL,
  boundlessRows, localModelName, nearRows, parseBoundlessModels, parseNearModels, parseSurplusModels,
  parseVeniceModels, parseZkapiModels, surplusRows, veniceDefault, veniceRows, zkapiDefault, zkapiRows,
  type BoundlessModel, type CloudRoute, type ModelRow, type NearModel, type SurplusModel, type VeniceModel, type ZkapiModel,
} from "../lib/models";
import { EMPTY_DRAFT, chatTitle, extractNearTraceTurns, heldAttachment, holdAttachment, isEmptyChat, type ChatFailure, type ChatHistory, type ChatMessage, type ChatResend, type RewordStop, type UnsentTurn } from "../lib/chatHistory";
import { AttachmentChip, photoForLocalModel } from "../components/ChatAttachments";
import { AnswerText } from "../components/AnswerText";
import { CloakTileLogo } from "../components/BrandMark";
import { ChatList } from "../components/ChatList";
import { CloudProviderPicker } from "../components/CloudProviderPicker";
import type { CloudProviderTab } from "../lib/navigation";
import { ContinueDialog, Elapsed, ParanoidConsultationModal, PendingTurnRow, ReviewDialog, SentButton, SentDialog, SignatureLine, SurplusReceiptLine, signatureBorder, type ContinueOption, type ContinueSource, type LiveConsultationPreviewDto } from "../components/ChatTurnDetails";
import { ConfirmModal, Modal, StatusPill } from "../components/Controls";
import { AlertBanner, CollapsiblePills, DictationButton, ModelProgressStrip, ProgressBar, SubtlePanel } from "../components/primitives";
import { TaskCard, taskEndTitle } from "../components/TaskCard";
import { MessageText, Pane, WordingPanes } from "../components/WordingPanes";
import { AgentView } from "./AgentView";

const ProjectsModal = lazy(() => import("../components/ProjectsModal").then((m) => ({ default: m.ProjectsModal })));
const CodingAgentQuickstartModal = lazy(() => import("../components/CodingAgentQuickstartModal").then((m) => ({ default: m.CodingAgentQuickstartModal })));

interface ChatViewProps {
  history: ChatHistory; state: AppStateSnapshot; localServers: DiscoveredLocalServerDto[]; ragFolders: RagFolderDto[]; credentialsStatus: ProviderCredentialsStatusDto | null; phase3Status: Phase3RuntimeStatusDto | null;
  onRefreshState: () => Promise<void>; onStateUpdated: (next: AppStateSnapshot) => void; onRefreshLocalServers: () => Promise<DiscoveredLocalServerDto[]>;
  onUpdateRule: (patch: FirewallRulePatch) => Promise<void>; onUpdateSettings: (patch: AppSettingsPatch, msg?: string) => Promise<void>; onToggleParanoidMode?: (enabled: boolean) => Promise<void>;
  onOpenGeneral: () => void; onOpenConnectedApps: () => void; onOpenLiveTraffic: () => void; onOpenLocalModels: () => void; onOpenPrivateCloud: (tab?: CloudProviderTab) => void; onOpenPhonePairing?: () => void;
  drawerOpen?: boolean; drawerOverlay?: boolean; onToggleDrawer?: () => void; onStartAgain: (part: StopPart) => Promise<void>; onStartCloak: (stop: AbortSignal) => Promise<void>;
  onAnnounce: (msg: string) => void; openRequest: ChatOpenRequest | null; onOpenRequestHandled: () => void;
}
export type ChatOpenRequest = { kind: "new"; route: DoorRoute | null } | { kind: "compose"; text: string; route?: DoorRoute; source?: "taskmarket" };
type BoxBack = NonNullable<RewordStop["back"]>;
type ReadyReview = Extract<ChatTurnReview, { state: "ready" }>;
const COMPAT_ROUTES = [
  "pearl", "blackthorn", "prime_inference", "openrouter", "engy", "deepinfra", "akashml",
  "malibu", "gray", "antseed", "chutes", "orbio_incognito", "orbio_gateway",
  "opengradient_private", "opengradient_verified",
] as const;
type CompatRoute = (typeof COMPAT_ROUTES)[number];
interface ModelLists extends Record<CompatRoute, ModelRow[] | null> {
  near: NearModel[] | null;
  phala: ModelRow[] | null;
  venice: VeniceModel[] | null;
  surplus: SurplusModel[] | null;
  tempo: BoundlessModel[] | null;
  boundless_x402: null;
  boundlessX402: null;
  boundless_key: null;
  boundlessKey: null;
  zkapi: ZkapiModel[] | null;
}
interface ModelChoice { key: string; label: string; detail: string; model: string; serverBaseUrl?: string; builtInId?: string; effort?: boolean; }
interface ModelPicker { rows: ModelChoice[]; red: ModelChoice[]; status: string | null; note: string | null; }
interface DraftTurn { question: ChatMessage; resend: ChatResend; }
const WINDOW_STEP = 40, STARTS_FRESH = "The agent won't remember the earlier tasks here.", CLOUD_DROP_NOTICE = "Drop files in a Local AI chat, or paste a reviewed text excerpt here.";
const EFFORT_ICONS: Record<ResponseEffort, typeof Zap> = { low: Zap, medium: Gauge, high: Brain };
const VISION_HINTS = ["vision", "-vl", "vl:", "llava", "gemma-3", "gemma3", "qwen3.5", "qwen3.8", "qwen4", "inkling"];
const PRESETS: ReadonlyArray<{ preset: SmartPrivatePreset; label: string; Icon: typeof Zap }> = [{ preset: "coding", label: "Coding", Icon: CodeXml }, { preset: "reasoning", label: "Reasoning", Icon: Brain }, { preset: "fast", label: "Quick", Icon: Zap }];
const SUGGESTED_PROVIDER: Record<Exclude<CloudRoute, "venice">, string> = {
  boundless_x402: DOOR_ROUTE_META.boundless_x402.label, boundlessX402: DOOR_ROUTE_META.boundlessX402.label,
  boundless_key: DOOR_ROUTE_META.boundless_key.label, boundlessKey: DOOR_ROUTE_META.boundlessKey.label,
  near: "NEAR · Private secure hardware", phala: "Phala · Private secure hardware, no logs", pearl: "Pearl · Prepaid USD inference (Global or EU)", surplus: "Surplus · Discounted private cloud, paid in USDC", tempo: "Boundless · Rewritten locally, pay per message", zkapi: "Anonymous Cloud · Private over Tor, no account",
  prime_inference: "Prime Inference · Your API key with local spend cap", openrouter: "OpenRouter · Your API key, approved hosts only", engy: "Engy · Zero data retention with region control",
  deepinfra: "DeepInfra · Direct cloud with your API key",
  akashml: "AkashML · Direct cloud (30-day error log note)",
  malibu: "Malibu · Apple Silicon pool (1M free tokens/day, API key)",
  blackthorn: "Arcium Blackthorn · GPU-only CC + 3-party MPC (no CPU TEE)",
  gray: "MegaETH Gray.ai · Intel TDX gateway (gCREDIT on MegaETH; hosts see plaintext)",
  antseed: "Antseed P2P · Local buyer proxy (127.0.0.1:8377), Base USDC deposit",
  chutes: "Chutes · Cloud inference with your API key",
  orbio_incognito: "Orbio Incognito · Encrypted private chat", orbio_gateway: "Orbio Gateway · Standard cloud sign-in",
  opengradient_private: "OpenGradient Private · Encrypted chat, no wallet needed", opengradient_verified: "OpenGradient Verified · Secure hardware, paid per request",
};
const SUGGESTED_VENICE: Record<VenicePays, string> = { wallet: "Venice · No prompt logs, paid in USDC", key: "Venice · No prompt logs, your API key" };

const parseCompatModels = (raw: unknown): ModelRow[] => {
  const data = typeof raw === "object" && raw !== null && Array.isArray((raw as { data?: unknown }).data) ? (raw as { data: unknown[] }).data : [];
  return data.flatMap((v): ModelRow[] => {
    const e = typeof v === "object" && v !== null ? (v as Record<string, unknown>) : null;
    return !e || typeof e.id !== "string" ? [] : [{ id: e.id, name: typeof e.name === "string" ? e.name : e.id, detail: typeof e.hostBadge === "string" ? e.hostBadge : typeof e.owned_by === "string" ? e.owned_by : "Cloud" }];
  });
};
const cloudChoices = (route: CloudRoute, rows: ModelRow[]): ModelChoice[] => rows.map((r) => ({ key: `${route}::${r.id}`, label: r.name, detail: r.detail, model: r.id }));
const simplePicker = (route: CloudRoute, rows: ModelRow[], empty: string): ModelPicker => { const c = cloudChoices(route, rows); return { rows: c, red: [], status: c.length ? null : empty, note: null }; };
type PartialLists = Partial<ModelLists>;
type CloudRouteSpec = { parse: (raw: unknown) => ModelLists[CloudRoute]; picker: (l: PartialLists, ctx: { allTiers: boolean; filter: string; nearFailed: boolean }) => ModelPicker; defaultModel: (l: PartialLists, saved: string | undefined, allTiers: boolean) => string };
const compatSpec = (r: CompatRoute): CloudRouteSpec => ({
  parse: parseCompatModels,
  picker: (l) => simplePicker(
    r,
    l[r] ?? [],
    r === "antseed"
      ? "Start the local Antseed P2P buyer (127.0.0.1:8377) to load models."
      : r === "blackthorn"
        ? "Start `blackthorn serve` on 127.0.0.1:8000 (Cloud AI -> Blackthorn) to load sealed models."
        : `Save your ${DOOR_ROUTE_META[r].label} key in Cloud AI to load models.`,
  ),
  defaultModel: (l, s) => s ?? l[r]?.[0]?.id ?? "",
});
const unavailableBoundless = (route: "boundless_key" | "boundless_x402"): CloudRouteSpec => ({
  parse: () => null, defaultModel: () => "",
  picker: () => simplePicker(route, [], DOOR_ROUTE_META[route].label),
});
const CLOUD_ROUTES: Record<CloudRoute, CloudRouteSpec> = {
  boundless_x402: unavailableBoundless("boundless_x402"), boundlessX402: unavailableBoundless("boundless_x402"),
  boundless_key: unavailableBoundless("boundless_key"), boundlessKey: unavailableBoundless("boundless_key"),
  near: { parse: parseNearModels, picker: (l, { nearFailed }) => { const m = l.near ?? NEAR_CATALOG; return { rows: cloudChoices("near", nearRows(m.filter((x) => !x.red))), red: cloudChoices("near", nearRows(m.filter((x) => x.red))), status: null, note: nearFailed ? "Couldn't refresh live NEAR catalog; showing verified default models." : null }; }, defaultModel: (_l, s) => s ?? NEAR_DEFAULT_MODEL },
  phala: { parse: parseCompatModels, picker: (l) => simplePicker("phala", l.phala ?? [], "Phala models will appear when Cloak can reach Phala."), defaultModel: (_l, s) => s ?? PHALA_DEFAULT_MODEL },
  venice: { parse: parseVeniceModels, picker: (l, { allTiers }) => simplePicker("venice", veniceRows(l.venice ?? [], allTiers), "Venice models will appear when Cloak can reach Venice."), defaultModel: (l, s, all) => veniceDefault(l.venice ?? null, s, all) ?? "" },
  surplus: { parse: parseSurplusModels, picker: (l, { filter }) => { const all = l.surplus ?? SURPLUS_CATALOG, q = filter.trim().toLowerCase(); return simplePicker("surplus", surplusRows(q ? all.filter((m) => m.id.toLowerCase().includes(q) || m.name.toLowerCase().includes(q)) : all), "No Surplus models match that search."); }, defaultModel: (_l, s) => s ?? SURPLUS_DEFAULT_MODEL },
  tempo: { parse: parseBoundlessModels, picker: (l) => simplePicker("tempo", boundlessRows(l.tempo ?? []), "Set up Boundless in Cloud AI to load its model list."), defaultModel: (_l, s) => s ?? BOUNDLESS_DEFAULT_MODEL },
  zkapi: { parse: parseZkapiModels, picker: (l) => simplePicker("zkapi", zkapiRows(l.zkapi ?? []), "Start Cloak to load zkAPI models."), defaultModel: (l, s) => zkapiDefault(l.zkapi ?? null, s) ?? "" },
  ...(Object.fromEntries(COMPAT_ROUTES.map((r) => [r, compatSpec(r)])) as Record<CompatRoute, CloudRouteSpec>),
};

const routeModelLabel = (route: DoorRoute, model: string) => `${DOOR_ROUTE_META[route].label} · ${model}`;
const waitingWords = (part: StopPart, { title, remedy, startAgain }: Stop) => (startAgain && part === "vm" ? `${title} Start Cloak again to send.` : `${title} ${remedy}`);
const modelStopWords = ({ title, fix }: ModelStop) => `${title} ${fix === "repair" ? "Repair" : "Download"} it to ask.`;
const isTokenRoute = (r: DoorRoute) => r === "venice" || r === "surplus" || r === "tempo";
const hasAgent = (r: DoorRoute): r is "zkapi" | "tempo" | "venice" => r === "zkapi" || r === "tempo" || r === "venice";
const filesForModel = (files: ChatAttachment[], withImages: boolean): ChatAttachment[] => files.flatMap((f) => (withImages || f.kind !== "image" ? [f] : f.text ? [{ ...f, imageDataBase64: null, imageMimeType: null }] : []));
const heldFiles = (msg: ChatMessage, withImages: boolean): ChatAttachment[] => filesForModel((msg.attachments ?? []).flatMap((f) => { const k = heldAttachment(f.id); return k ? [k] : []; }), withImages);
const earlierMessages = (messages: ChatMessage[], model?: string, server?: string | null): ChatHistoryMessage[] => messages.flatMap((msg, i): ChatHistoryMessage[] => {
  const reply = messages[i + 1];
  if (msg.role !== "user" || reply?.role !== "assistant" || reply.blocked || reply.failure) return [];
  const photos = model !== undefined && msg.model === model && reply.model === model && reply.photoServer === server;
  return [{ role: "user", content: msg.text, reworded: msg.reworded ?? null, attachments: heldFiles(msg, photos) }, { role: "assistant", content: reply.text, reworded: null, attachments: [] }];
});
const retryLabel = (route: DoorRoute, f: ChatTurnFailure) => (route === "local" ? "Ask Again" : f === "mayHaveSent" ? "Send Again" : "Retry");
const sentLine = (route: DoorRoute, f: ChatTurnFailure) => (f === "notSent" ? "Nothing was sent." : route === "local" ? "The model may have received your message." : `Your message may have reached ${DOOR_ROUTE_META[route].label}. Sending again may be charged twice.`);
const starterPromptsFor = (p: CloakPlatform) => [
  { label: "Ask local notes", prompt: `Summarize how ${secretBackingName(p)} and .cloakvault backups protect keys in my local notes.` },
  { label: "Test Privacy Shield secret block", prompt: "Check why this deploy failed with key sk-proj-test99887766554433221100 and email dev@acme-labs.example" },
  { label: "Test path & wallet masking", prompt: `Review ${sampleLocalPath(p)} for 0x71C7656EC7ab88b098defB751B7401B5f6d8976F before shipping.` },
];
const localModelSupportsVision = (name: string, builtIns: GgufModelStatusDto[], managed: ManagedLlamaStatusDto | null) => {
  const b = builtIns.find((m) => m.name === name || m.id === name);
  return b ? b.hasVisionMmproj : managed?.running && managed.modelName === name ? managed.hasVisionMmproj : VISION_HINTS.some((h) => name.toLowerCase().includes(h));
};

const DismissX = ({ onClick }: { onClick: () => void }) => <button type="button" aria-label="Dismiss" title="Dismiss" onClick={onClick} className="inline-flex h-6 w-6 shrink-0 items-center justify-center rounded-[5px] text-muted cursor-pointer hover:bg-active"><X aria-hidden="true" className="h-3.5 w-3.5" /></button>;
const TokenMark = ({ tokens }: { tokens: TokenCounts }) => { const w = `${plural(tokens.input, "token", "tokens")} in, ${formatInt(tokens.output)} out`; return <span role="img" aria-label={`Tokens: ${w}`} title={w} className="inline-flex h-6 w-6 shrink-0 items-center justify-center text-muted"><Hash aria-hidden="true" className="h-3.5 w-3.5" /></span>; };
const ReadAloudButton = ({ reading, onClick }: { reading: boolean; onClick: () => void }) => { const l = reading ? "Stop reading" : "Read aloud", Icon = reading ? CircleStop : Volume2; return <button type="button" aria-label={l} title={l} onClick={onClick} className={`inline-flex h-6 w-6 shrink-0 items-center justify-center rounded-[6px] cursor-pointer transition-colors hover:bg-active ${reading ? "text-info" : "text-muted"}`}><Icon aria-hidden="true" className="h-3.5 w-3.5" /></button>; };
const AttachmentChips = ({ files, resolveHeld, onRemove }: { files: Array<{ id?: string; name: string; truncated: boolean; kind?: ChatAttachment["kind"]; detail?: string | null; file?: ChatAttachment }>; resolveHeld?: boolean; onRemove?: (name: string) => void }) =>
  files.length ? <div className="flex flex-wrap gap-1.5">{files.map((f) => <AttachmentChip key={f.id ?? f.name} name={f.name} truncated={f.truncated} kind={f.kind} detail={f.detail ?? undefined} file={resolveHeld && f.id ? heldAttachment(f.id) : f.file} onRemove={onRemove ? () => onRemove(f.name) : undefined} />)}</div> : null;
const PrivacyToggle = ({ label, on, busy = false, tip, icon, onToggle }: { label: string; on: boolean; busy?: boolean; tip: string; icon: ReactNode; onToggle?: () => void }) => <button type="button" aria-label={`${label}: ${on ? "on" : "off"}`} aria-disabled={onToggle ? undefined : true} title={tip} onClick={onToggle} className={`inline-flex h-[26px] w-[26px] shrink-0 items-center justify-center rounded-full border transition-colors ${onToggle ? "cursor-pointer" : "cursor-default"} ${on ? "bg-ok-bg border-ok-border text-ok" : "bg-subtle border-hairline text-sec"}`}>{busy ? <LoaderCircle aria-hidden="true" className="h-3.5 w-3.5 animate-spin" /> : icon}</button>;
const RewritingRow = ({ started, onCancel }: { started: number; onCancel: () => void }) => <div className="flex min-h-8 flex-wrap items-center gap-2 text-[12.5px] text-sec"><LoaderCircle aria-hidden="true" className="h-3.5 w-3.5 shrink-0 animate-spin" /><span role="status">Rewriting</span><Elapsed since={started} /><button type="button" onClick={onCancel} className="cloak-btn-secondary ml-auto">Cancel</button></div>;
const RewordNotice = ({ stop, onDismiss }: { stop: RewordStop; onDismiss: () => void }) => <AlertBanner tone="warn" role="status" title={stop.title} actions={<DismissX onClick={onDismiss} />}><p className="text-sec">{stop.detail}</p></AlertBanner>;
const EffortMenu = ({ effort, onChange }: { effort: ResponseEffort; onChange: (e: ResponseEffort) => void }) => {
  const Icon = EFFORT_ICONS[effort];
  return <span className="relative inline-flex items-center"><Icon aria-hidden="true" className="pointer-events-none absolute left-2.5 h-3.5 w-3.5 text-sec" /><select aria-label="Response effort" title={`Response effort: ${RESPONSE_EFFORT_META[effort].detail}`} value={effort} onChange={(e) => onChange(e.target.value as ResponseEffort)} className="appearance-none rounded-full border border-hairline bg-subtle py-1 pl-7 pr-2.5 text-[11.5px] font-medium text-sec cursor-pointer transition-colors hover:bg-hover">{(Object.keys(RESPONSE_EFFORT_META) as ResponseEffort[]).map((v) => <option key={v} value={v}>{RESPONSE_EFFORT_META[v].title}</option>)}</select></span>;
};

const FailedReply = memo(function FailedReply({ msg, failure, newest, retryHint, retryModel, busy, onRetry, onDismiss, onShowSent }: { msg: ChatMessage; failure: ChatFailure; newest: boolean; retryHint?: string; retryModel?: string; busy: boolean; onRetry: (f: ChatFailure) => void; onDismiss: () => void; onShowSent: () => void }) {
  const charged = msg.route !== "local" && failure.kind === "mayHaveSent", header = routeModelLabel(msg.route, msg.model);
  return (
    <article aria-label={failure.stopped ? "Stopped request" : "Failed request"} className="me-2 sm:me-6 rounded-[9px] bg-warn-bg p-3.5 space-y-2" style={{ border: msg.nearSignature ? signatureBorder(msg.nearSignature) : "1px solid var(--status-amber-border)" }}>
      <div className="flex flex-wrap items-center justify-between gap-2 text-[11.5px]"><span className="min-w-0 truncate font-semibold" title={header}>{header}</span><div className="flex items-center gap-1.5">{msg.sentRequest && <SentButton onClick={onShowSent} />}<StatusPill tone={msg.neuralPiiBlocked ? "red" : "amber"} icon={<TriangleAlert aria-hidden="true" className="h-3 w-3" />}>{msg.neuralPiiBlocked ? "Firewall · Unavailable" : failure.stopped ? "Stopped" : "Not answered"}</StatusPill></div></div>
      {msg.text && <AnswerText text={msg.text} />}{msg.nearSignature && <SignatureLine signature={msg.nearSignature} />}
      <p className="text-[12px] text-sec"><bdi>{sentLine(msg.route, failure.kind)}</bdi></p>
      {newest && (retryHint || retryModel) && <p className="text-[12px] [overflow-wrap:anywhere]" dir="auto">{retryHint ?? `Ask Again will use the built-in model ${retryModel}.`}</p>}
      <div className="flex flex-wrap gap-2">
        {newest && msg.neuralPiiBlocked && <button type="button" className="cloak-btn-primary" disabled={busy} title="Send this single turn with regex and Private words masking only." onClick={() => onRetry({ ...failure, resend: { ...failure.resend, allowDegradedNeural: true } })}>Send with Basic Check</button>}
        {newest && <button type="button" className={msg.neuralPiiBlocked ? "cloak-btn-secondary" : "cloak-btn-primary"} disabled={busy || !!retryHint} title={charged ? "The last request may already have reached the provider. Sending again can incur another charge." : undefined} onClick={() => onRetry(failure)}>{retryLabel(msg.route, failure.kind)}</button>}
        <button type="button" className="cloak-btn-secondary" onClick={onDismiss}>Dismiss</button>
      </div>
    </article>
  );
});

const ChatMessageCard = memo(function ChatMessageCard({ msg, index, canContinueCloud, reading, onTryCloud, onShowSent, onToggleRead, onAnnounce }: {
  msg: ChatMessage; index: number; canContinueCloud: boolean; reading: boolean; onTryCloud: (i: number) => void; onShowSent: (turnId: string | null) => void; onToggleRead: (id: string, text: string) => void; onAnnounce: (m: string) => void;
}) {
  const [openCits, setOpenCits] = useState<Record<number, boolean>>({}), isUser = msg.role === "user", header = isUser ? "You" : routeModelLabel(msg.route, msg.model);
  const labels = msg.route === "local" && msg.guarantees?.includes("Local server") ? msg.guarantees.map((l) => (l === "Stayed on this PC" ? "Location unverified" : l)) : msg.guarantees;
  return (
    <article aria-label={isUser ? "Your message" : "Assistant reply"} className={`rounded-[9px] p-3.5 space-y-2 border [content-visibility:auto] [contain-intrinsic-size:auto_120px] ${isUser ? "ms-4 sm:ms-10" : "me-2 sm:me-6"} ${msg.blocked ? "bg-err-bg border-err-border" : isUser ? "bg-subtle border-strong" : "bg-card border-hairline"}`} style={!msg.blocked && !isUser && msg.nearSignature ? { border: signatureBorder(msg.nearSignature) } : undefined}>
      <div className="flex flex-wrap items-center justify-between gap-2 text-[11.5px]">
        <span className="min-w-0 truncate font-semibold" title={header}>{header}</span>
        {!isUser && (
          <div className="flex flex-wrap items-center gap-1.5">
            {msg.route === "local" && !msg.blocked && canContinueCloud && <button type="button" title="Open a linked cloud chat and review the exact outgoing request before sending. Local files and notes aren't attached to the cloud chat." onClick={() => onTryCloud(index)} className="inline-flex items-center gap-1 rounded-full bg-hover px-2 py-0.5 text-[11px] font-medium text-sec cursor-pointer transition-colors hover:bg-active"><Cloud aria-hidden="true" className="h-3 w-3" />Try a cloud model…</button>}
            {msg.sentRequest && <SentButton onClick={() => onShowSent(msg.sentRequest?.turnId ?? null)} />}
            {msg.restoredCount !== undefined && msg.restoredCount > 0 && <span className="inline-flex items-center gap-1 font-medium text-muted" title={`Cloak restored ${plural(msg.restoredCount, "recognized placeholder", "recognized placeholders")} on this PC in this reply.`}><Undo2 aria-hidden="true" className="h-3 w-3" />Names restored</span>}
            {!msg.blocked && <ReadAloudButton reading={reading} onClick={() => onToggleRead(msg.id, msg.text)} />}
            {msg.blocked ? <StatusPill tone="red" icon={<ShieldAlert aria-hidden="true" className="h-3 w-3" />}>Blocked before send</StatusPill> : msg.degradedPrivacyReason ? <StatusPill tone="amber" title={`Basic regex & Private words check only: ${msg.degradedPrivacyReason}`} icon={<TriangleAlert aria-hidden="true" className="h-3 w-3" />}>Basic check only</StatusPill> : msg.route !== "local" && <span role="img" aria-label="Secrets checked & protected" title="Secrets checked & protected" className="inline-flex h-5 w-5 shrink-0 items-center justify-center text-ok"><ShieldCheck aria-hidden="true" className="h-3.5 w-3.5" /></span>}
            {msg.costMicroUsd !== undefined && msg.costMicroUsd > 0 && <span className="tabular-nums text-muted">{formatMicroUsd(msg.costMicroUsd)}</span>}
            {msg.tokens && <TokenMark tokens={msg.tokens} />}
          </div>
        )}
      </div>
      {!isUser ? <AnswerText text={msg.text} /> : msg.reworded !== undefined ? <WordingPanes original={msg.text} rewritten={<MessageText text={msg.reworded} />} /> : <MessageText text={msg.text} />}
      {msg.attachments && <AttachmentChips files={msg.attachments} resolveHeld />}
      {msg.nearSignature && <SignatureLine signature={msg.nearSignature} attestationSummary={msg.attestationSummary} answer={msg.text} />}
      {msg.surplusReceipt && <SurplusReceiptLine receipt={msg.surplusReceipt} onAnnounce={onAnnounce} />}
      {msg.attestationSummary && <div className="cloak-tone-ok flex items-center gap-1.5 rounded-[6px] px-2.5 py-1.5 text-[11.5px] text-ok"><ShieldCheck aria-hidden="true" className="h-3.5 w-3.5 shrink-0" /><span className="font-medium [overflow-wrap:anywhere]">{msg.attestationSummary}</span></div>}
      {msg.citations && msg.citations.length > 0 && (
        <div className="space-y-1.5 pt-1">
          <div className="flex flex-wrap items-center gap-1.5"><span className="inline-flex items-center gap-1 text-[11px] font-medium text-muted"><BookOpen aria-hidden="true" className="h-3 w-3" />Sources:</span>{msg.citations.map((cit, ci) => { const open = Boolean(openCits[ci]), citTitle = `${cit.relativePath}#${cit.citation}`; return <button key={ci} type="button" aria-expanded={open} title={citTitle} onClick={() => setOpenCits((p) => ({ ...p, [ci]: !p[ci] }))} className={`font-mono-cloak inline-flex max-w-full items-center gap-1 rounded-full border border-strong px-2.5 py-0.5 text-[11px] font-medium text-ink cursor-pointer transition-colors ${open ? "bg-active" : "bg-subtle"}`}><span className="min-w-0 truncate">{citTitle}</span><ChevronDown aria-hidden="true" className={`h-3 w-3 shrink-0 transition-transform duration-150 ease-[var(--ease-out)] cloak-reduce-no-transform ${open ? "rotate-180" : ""}`} /></button>; })}</div>
          {msg.citations.map((cit, ci) => openCits[ci] ? <SubtlePanel key={`s-${ci}`} className="py-2 text-[12px] space-y-1"><p className="font-mono-cloak text-[11px] font-semibold text-muted [overflow-wrap:anywhere]">{cit.relativePath} · {cit.citation}</p><p className="text-sec [overflow-wrap:anywhere]">{cit.snippet}</p></SubtlePanel> : null)}
        </div>
      )}
      {labels && labels.length > 0 && <CollapsiblePills items={labels} limit={4} className="flex flex-wrap gap-1.5 pt-1" pillClassName="max-w-[220px] truncate rounded-full bg-hover px-2 py-0.5 text-[11px] text-sec" />}
    </article>
  );
});

function SendOptions({ blocked, neverReword, onSendOriginal, onNeverReword }: { blocked: boolean; neverReword: boolean; onSendOriginal: () => void; onNeverReword: (on: boolean) => void }) {
  const [open, setOpen] = useState(false), menu = useRef<HTMLDivElement | null>(null);
  useDismissOnOutsideOrEscape(open, menu, () => setOpen(false));
  const item = "flex w-full items-center gap-2 rounded-[7px] px-2.5 py-1.5 text-left text-[12.5px] cursor-pointer transition-colors hover:bg-hover disabled:cursor-not-allowed disabled:opacity-45";
  return (
    <div ref={menu} className="relative">
      <button type="button" aria-label="Send Options" title="Send Options" aria-haspopup="menu" aria-expanded={open} onClick={() => setOpen((s) => !s)} className="cloak-btn-primary inline-flex h-full items-center !rounded-l-none !px-1.5" style={{ borderLeft: "1px solid color-mix(in srgb, var(--cta-text) 25%, transparent)" }}><ChevronDown aria-hidden="true" className="h-3.5 w-3.5" /></button>
      {open && <div role="menu" className="cloak-popover absolute right-0 bottom-full z-20 mb-1.5 w-48 rounded-[10px] border border-strong bg-card p-1 shadow-[var(--shadow-float)]"><button type="button" role="menuitem" disabled={blocked} onClick={() => { setOpen(false); onSendOriginal(); }} className={item}>Send Original Text</button><button type="button" role="menuitemcheckbox" aria-checked={neverReword} onClick={() => { setOpen(false); onNeverReword(!neverReword); }} className={item}><CheckCircle2 aria-hidden="true" className={`h-3.5 w-3.5 shrink-0 ${neverReword ? "text-ok" : "text-muted opacity-40"}`} />Never reword</button></div>}
    </div>
  );
}

export function ChatView({
  history, state, localServers, ragFolders, credentialsStatus, phase3Status, onRefreshState, onStateUpdated, onRefreshLocalServers, onUpdateRule, onUpdateSettings, onToggleParanoidMode,
  onOpenGeneral, onOpenConnectedApps, onOpenLiveTraffic, onOpenLocalModels, onOpenPrivateCloud, onOpenPhonePairing, drawerOpen = true, drawerOverlay = false, onToggleDrawer, onStartAgain, onStartCloak, onAnnounce, openRequest, onOpenRequestHandled,
}: ChatViewProps) {
  const zkapiReady = Boolean(phase3Status?.zkapiReady), cloakRunning = phase3Status?.torState === "running" && phase3Status?.vmState === "running";
  const cloudStop = phase3Status ? firstStop(phase3Status) : null, tempoAvailable = Boolean(credentialsStatus?.senderSidecarAvailable), isLocalProfile = state.securityProfile === "localOnly";
  const [workspaceTab, setWorkspaceTab] = useState<"chat" | "agent">("chat");
  const keepRoute = (r: DoorRoute) =>
    isUnavailableBoundless(r) || (routeAllowedInProfile(r, state.securityProfile) && (r !== "tempo" || tempoAvailable));
  const [startingAgain, setStartingAgain] = useState(false);
  const [pickedRoute, setPickedRoute] = useState<DoorRoute>(() => keepRoute(state.defaultRoute) ? state.defaultRoute : "local");
  const chat = history.openChat, { messages } = chat, [visibleLimit, setVisibleLimit] = useState(WINDOW_STEP);
  const [readingModels, setReadingModels] = useState(false), sending = chat.pending !== null || readingModels, [starting, setStarting] = useState<string | null>(null);
  const modelStart = useRef<Promise<{ status: ManagedLlamaStatusDto | null; error: unknown | null }> | null>(null), [cloakStarts, setCloakStarts] = useState<Record<string, { started: number; stop: AbortController }>>({});
  const cloakStart = cloakStarts[chat.id] ?? null, busy = sending || history.busy || cloakStart !== null, taskmarket = chat.source === "taskmarket";
  const stoppable = chat.pending !== null && (chat.pending.steps !== undefined || chat.pending.route !== "tempo") && starting === null && cloakStart === null;
  const [providerSwitch, setProviderSwitch] = useState<{ chat: string; route: DoorRoute } | null>(null), chatStarted = messages.length > 0 || chat.unsent !== null || chat.rewording !== null;
  const allDrafts = useSyncExternalStore(history.subscribeDrafts, history.readDrafts), curDraft = allDrafts[chat.id] ?? EMPTY_DRAFT, { route: draftRoute, text: prompt, files: draftFiles, notice: draftNotice } = curDraft;
  const route = (providerSwitch?.chat === chat.id ? providerSwitch.route : undefined)
    ?? messages.at(-1)?.route ?? chat.unsent?.resend.route ?? chat.rewording?.route
    ?? (draftRoute && keepRoute(draftRoute) ? draftRoute : pickedRoute);
  const chatModel = route === "local" ? undefined : (messages.filter((m) => m.route === route).at(-1)?.model ?? (chat.unsent?.resend.route === route ? chat.unsent.resend.model : undefined));
  const venicePays = messages.find((m) => m.route === "venice" && m.pays !== undefined)?.pays ?? state.venicePays, agentChat = chatStarted ? messages[0]?.agent === true : !taskmarket && state.platform !== "linux" && history.agentOn && hasAgent(route);
  const lastTask = messages.map((m) => m.role).lastIndexOf("user"), vmRunning = phase3Status?.vmState === "running";
  const unavailable = isUnavailableBoundless(route);
  const runBlock = unavailable
    ? DOOR_ROUTE_META[route].label
    : cloakRunning || (routeAllowedInProfile(route, state.securityProfile) && cloudStop === null && cloakStart === null)
      ? null
      : "Start Cloak to run.";
  const [ranChats, setRanChats] = useState<ReadonlySet<string>>(() => new Set()), [rewordingModel, setRewordingModel] = useState<RewordingModelDto | null>(null);
  const neverReword = state.firewallSnapshot.rewriteMode === "off", reviewsRewrites = state.firewallSnapshot.rewriteMode === "review", rewordLocked = enforcesPromptRewriting(state.securityProfile);
  const lockWords = `Prompt rewriting is locked ON with the '${SECURITY_PROFILE_META[state.securityProfile].title}' security profile.`, rewordsHere = !agentChat && routeRewords(route) && !neverReword, canReword = rewordingModel?.canReword === true;
  const rewordingChat = history.chats.find((c) => c.rewording !== null);
  const rewordsElsewhere = rewordsHere && rewordingChat !== undefined && rewordingChat.id !== chat.id;
  const boxHeld = unavailable || chat.unsent !== null || (rewordsHere && (rewordingChat !== undefined || !canReword));
  const [switching, setSwitching] = useState<{ to: DoorRoute; from: DoorRoute; turns: number; go: (chatId: string, fresh: boolean) => void } | null>(null);
  const [suggesting, setSuggesting] = useState(false), [suggestions, setSuggestions] = useState<SmartPrivateSuggestionDto[] | null>(null);
  const [lists, setLists] = useState<PartialLists>({}), [surplusFilter, setSurplusFilter] = useState(""), [nearFailed, setNearFailed] = useState(false);
  const loads = useRef(new Map<CloudRoute, Promise<ModelLists[CloudRoute]>>()), [managed, setManaged] = useState<ManagedLlamaStatusDto | null>(null), [catalog, setCatalog] = useState<GgufCatalogSnapshotDto | null>(null);
  const builtIns = catalog?.models ?? [], catalogMemGb = catalog?.memoryGb ?? null;
  const [looking, setLooking] = useState(false), lookSeq = useSeqGuard(), [deleting, setDeleting] = useState<string | null>(null), [focusAfterDelete, setFocusAfterDelete] = useState<{ chat: string | null } | null>(null);
  const [sentFor, setSentFor] = useState<string | null>(null), [review, setReview] = useState<{ chatId: string; of: "box" | "unsent"; ready: ReadyReview; stale: boolean } | null>(null), [reviewBusy, setReviewBusy] = useState(false);
  const activeProject = state.projectProfiles.find((p) => p.id === state.activeProjectId);
  const [continuing, setContinuing] = useState<ContinueSource | null>(null), reviewChat = useRef<string | null>(null), reviewSeq = useSeqGuard(), activeChatIdRef = useRef(chat.id), [modelFocus, setModelFocus] = useState(0), [error, setError] = useState<{ chat: string; text: string } | null>(null);
  activeChatIdRef.current = chat.id;
  const endRef = useRef<HTMLDivElement | null>(null), transcriptRef = useRef<HTMLDivElement | null>(null), nearBottomRef = useRef(true), prevChatIdRef = useRef(chat.id), modelSelectRef = useRef<HTMLSelectElement | null>(null), composerRef = useRef<HTMLTextAreaElement | null>(null), composerFormRef = useRef<HTMLFormElement | null>(null), wasAnswering = useRef(false), onScreen = useRef(false), readingId = useReading();
  const setPrompt = (text: string, target = route, id = activeChatIdRef.current) => history.updateDraft(id, (d) => ({ ...d, text, route: target }));
  const attachmentSession = useRef(0), [attaching, setAttaching] = useState(0), [attachingRecordings, setAttachingRecordings] = useState(0), [dropping, setDropping] = useState(false);
  useLayoutEffect(() => { setAttaching(0); setAttachingRecordings(0); return () => { attachmentSession.current++; }; }, [chat.id, route]);
  const [modal, setModal] = useState<null | "projects" | "quickstart">(null), [exportedTraceIds, setExportedTraceIds] = useState<Set<string>>(() => new Set()), [traceBusy, setTraceBusy] = useState(false), [phonePairedName, setPhonePairedName] = useState<string | null>(null);
  const [trioGuideDismissed, setTrioGuideDismissed] = useLocalStorageState("sh.regents.cloak.trioGuideDismissed", false, (r) => r === "true");
  const [paranoidStatus, setParanoidStatus] = useState<{
    pill?: string;
    pillLabel: string;
    selectedPosture: string;
    liveReadiness: string;
    missingPrerequisite?: string | null;
    externalCloudAgentCaveat: string;
  } | null>(null);
  const [paranoidDetailsOpen, setParanoidDetailsOpen] = useState(false);
  const showParanoidPill = Boolean(
    state.paranoidModeEnabled
      || state.offlineSessionEnforced
      || state.securityProfile === "localOnly"
      || (route === "local" && paranoidStatus?.pill !== "setupNeeded"),
  );
  const [consultOpen, setConsultOpen] = useState(false);
  const [consultDraft, setConsultDraft] = useState("");
  const [consultPreview, setConsultPreview] = useState<LiveConsultationPreviewDto | null>(null);
  const consultSeq = useSeqGuard();
  useEffect(() => { void cloakIpc.paranoidAction("status", { remoteRoute: route, pendingQuestionReview: review !== null }).then((r) => setParanoidStatus(r as typeof paranoidStatus)).catch(() => {}); }, [route, state.securityProfile, state.offlineSessionEnforced, state.paranoidModeEnabled, phase3Status?.torState, review]);
  const buildConsultationPreview = useCallback((overrideText: string) => {
    const seq = consultSeq.next();
    const chatId = activeChatIdRef.current;
    const terms = [state.privateWords, state.projectProfiles.find((p) => p.id === state.activeProjectId)?.privateTerms ?? ""].join("\n").split(/[\n,]/).map((s) => s.trim()).filter((s) => s.length >= 3);
    const localHistoryMessages = chat.messages.map((m) => m.text).filter(Boolean);
    const localAttachments = draftFiles.map((f) => ({ name: f.name, charCount: f.text.length }));
    void cloakIpc.paranoidAction("prepare_live_consultation", {
      draftText: overrideText,
      localAttachments,
      localHistoryMessages,
      localNotesCharCount: 0,
      prohibitedLocalValues: localAttachments.map((a) => a.name),
      policy: { blockSecrets: true, maskEntities: true, privateTerms: terms },
      viaTor: true,
      quote: {
        model: "zkapi-default",
        provider: "zkapi",
        destination: "zkAPI over Tor · fresh circuit",
        maxChargeMicroUsd: state.spendPolicy.enabled ? state.spendPolicy.perCallLimitMicroUsd : null,
        remainingBudgetMicroUsd: state.spendPolicy.enabled ? Math.max(0, state.spendPolicy.dailyLimitMicroUsd - (state.spendSnapshot.spentTodayMicroUsd + state.spendSnapshot.reservedMicroUsd)) : null,
        ceilingEnforceable: state.spendPolicy.enabled && !state.spendSnapshot.corruptLedgerReason,
        stoppableNow: true,
        privacyBoundaryNote: "zkAPI separates payment credentials from inference. The provider can still read the submitted abstract question; Cloak does not claim confidential execution or zero retention without independent evidence.",
      },
    }).then((res) => {
      if (!consultSeq.isCurrent(seq) || activeChatIdRef.current !== chatId) return;
      setConsultPreview(res as unknown as LiveConsultationPreviewDto);
      setConsultOpen(true);
    }).catch((err) => {
      if (!consultSeq.isCurrent(seq) || activeChatIdRef.current !== chatId) return;
      fail(err, chatId);
    });
  }, [chat.messages, consultSeq, draftFiles, state.privateWords, state.projectProfiles, state.activeProjectId, state.spendPolicy, state.spendSnapshot]);
  const removeConsultationFact = (factId: string) => {
    if (!consultPreview) return;
    const chatId = activeChatIdRef.current;
    const terms = [state.privateWords, state.projectProfiles.find((p) => p.id === state.activeProjectId)?.privateTerms ?? ""].join("\n").split(/[\n,]/).map((s) => s.trim()).filter((s) => s.length >= 3);
    void cloakIpc.paranoidAction("remove_fact", {
      review: consultPreview.review,
      factId,
      policy: { blockSecrets: true, maskEntities: true, privateTerms: terms },
      priorUserTurns: [],
    }).then((next) => {
      if (activeChatIdRef.current !== chatId) return;
      const updated = next as { questionSent?: string };
      if (typeof updated.questionSent === "string") {
        setConsultDraft(updated.questionSent);
        buildConsultationPreview(updated.questionSent);
      }
    }).catch((err) => fail(err, chatId));
  };

  const fail = (err: unknown, id = chat.id) => setError({ chat: id, text: errText(err) });
  const syncTraces = (s: NearTracesSnapshotDto) => setExportedTraceIds(new Set(s.exported.map((f) => f.chatId.toLowerCase())));
  const readRewordingModel = useEffectEvent(() => { const id = chat.id; cloakIpc.getRewordingModel().then(setRewordingModel, (e: unknown) => fail(e, id)); });
  useEffect(() => { readRewordingModel(); }, []);
  const { downloads: dlProgress } = useModelDownloads(catalog, () => {
    readRewordingModel(); cloakIpc.listGgufCatalog().then(setCatalog).catch(() => undefined); cloakIpc.getManagedLlamaStatus().then(setManaged).catch(() => undefined);
  });
  const isDownloading = (id: string) => id in dlProgress;
  const rewordNeed = !rewordsHere || !rewordingModel || canReword ? null
    : !rewordingModel.fits ? `${rewordingModel.blocked ?? "This PC can't run the model."} Rewording is on, so nothing goes as written. ${rewordLocked ? "Use Local AI to chat." : "Turn Rewrite wording off in Connected Apps, or use Local AI or NEAR."}`
    : rewordingModel.state === "downloading" || isDownloading(rewordingModel.id) ? "Downloading the Prompt Rewriter. You can send once it is on this PC."
    : rewordingModel.blocked !== null ? `${rewordingModel.blocked} Free up space to download the Prompt Rewriter.` : "Download the Prompt Rewriter to send. Rewording is on, so nothing goes as written.";

  const { dictating, transcribing, toggle: toggleDictation, cancel: cancelDictation } = useDictation({
    onStart: () => setError(null), draft: () => history.readDraft(activeChatIdRef.current).text, onDraft: (text, done) => { setPrompt(text); if (done) composerRef.current?.focus(); },
    onNoSpeech: () => onAnnounce("No speech heard. Try again."), onError: (text) => setError({ chat: activeChatIdRef.current, text }),
  });

  useEffect(() => {
    setVisibleLimit(WINDOW_STEP);
    setReview((r) => (r && r.chatId !== chat.id ? null : r));
    consultSeq.next();
    setConsultOpen(false);
    setConsultPreview(null);
    setConsultDraft("");
  }, [chat.id, consultSeq]);
  useEffect(() => {
    stopReading();
    cancelDictation();
    setError((p) => (p && p.chat === chat.id ? null : p));
  }, [chat.id, route, cancelDictation]);
  useEffect(() => { if (isLocalProfile) return; let a = true; void cloakIpc.listNearTraces().then((s) => { if (a) syncTraces(s); }).catch(() => {}); return () => { a = false; }; }, [isLocalProfile, state.nearShareTraces]);
  const refreshPhoneName = useCallback(() => { void cloakIpc.getPhoneCompanionStatus(false).then((st) => setPhonePairedName(st.pairedDeviceName ?? null)).catch(() => {}); }, []);
  useEffect(() => { if (!isLocalProfile) refreshPhoneName(); }, [isLocalProfile, refreshPhoneName]);
  useTauriEvent(cloakIpc.onPhoneCompanionUpdated, refreshPhoneName);
  useEffect(() => { onScreen.current = true; const h = () => { if (document.hidden) stopReading(); }; document.addEventListener("visibilitychange", h); return () => { onScreen.current = false; document.removeEventListener("visibilitychange", h); }; }, []);
  const onReplyArrived = useEffectEvent((chatId: string, reply: ChatMessage) => { if (onScreen.current && chatId === chat.id && state.localVoiceAutoSpeak && reply.text.trim()) readAloud(reply.id, reply.text).catch((e) => fail(e, chatId)); });
  useEffect(() => {
    if (!isUnavailableBoundless(pickedRoute) && !routeAllowedInProfile(pickedRoute, state.securityProfile)) setPickedRoute("local");
  }, [pickedRoute, state.securityProfile]);

  const loadModels = (listRoute: CloudRoute): Promise<ModelLists[CloudRoute]> => {
    const running = loads.current.get(listRoute); if (running) return running;
    const load = cloakIpc.listProviderModels(listRoute).then(CLOUD_ROUTES[listRoute].parse).then((list) => { setLists((p) => ({ ...p, [listRoute]: list })); if (listRoute === "near") setNearFailed(false); return list; }, (err: unknown) => { if (listRoute === "near") setNearFailed(true); throw err; }).finally(() => { loads.current.delete(listRoute); });
    loads.current.set(listRoute, load); return load;
  };
  const lookForLocalModels = async () => {
    const seq = lookSeq.next();
    setLooking(true);
    try {
      const [, status, nextCatalog] = await Promise.all([onRefreshLocalServers(), cloakIpc.getManagedLlamaStatus(), cloakIpc.listGgufCatalog()]);
      if (lookSeq.isCurrent(seq)) {
        setManaged(status);
        setCatalog(nextCatalog);
      }
    } catch (err) {
      fail(err);
    } finally {
      if (lookSeq.isCurrent(seq)) setLooking(false);
    }
  };
  const onModelsShown = useEffectEvent(() => { if (route === "local") void lookForLocalModels(); else if (routeAllowedInProfile(route, state.securityProfile) && !state.offlineSessionEnforced && !(route === "zkapi" && !zkapiReady) && lists[route] == null) loadModels(route).catch(() => undefined); });
  useEffect(() => { onModelsShown(); }, [route]);
  const saveChatModel = async (r: CloudRoute, model: string) => { try { await cloakIpc.setChatModel(r, model); } catch (err) { fail(err); } };
  const onVeniceListed = useEffectEvent((list: VeniceModel[]) => { const pick = veniceDefault(list, state.chatModels.venice, state.veniceAllTiers); if (pick !== undefined && pick !== state.chatModels.venice) void saveChatModel("venice", pick); });
  useEffect(() => { if (lists.venice != null) onVeniceListed(lists.venice); }, [lists.venice]);

  const hasProgress = (m: GgufModelStatusDto) => (m.id in dlProgress) || m.hasPartials || m.downloadedBytes > 0;
  const isRecModel = (m: GgufModelStatusDto) => m.recommended || m.hardwareRecommended || (catalogMemGb != null && catalogMemGb >= 32 && isFeatured32GbModel(m));
  const picker = useMemo((): ModelPicker => {
    if (route !== "local") return CLOUD_ROUTES[route].picker(lists, { allTiers: state.veniceAllTiers, filter: surplusFilter, nearFailed });
    if (looking && !builtIns.length && !localServers.length) return { rows: [], red: [], status: "Looking for models on this PC…", note: null };
    const offered = builtIns.filter((m) => isGgufRunnable(m));
    const kept = offered.filter((m) => isRecModel(m) || m.installed || hasProgress(m) || (managed?.running && managed.modelId === m.id));
    const rows: ModelChoice[] = [
      ...(kept.length ? kept : offered).map((m) => { const detail = [m.installed ? "Ready" : (m.id in dlProgress) ? "Downloading…" : "Download needed", ...(m.hasVisionMmproj ? ["Vision"] : []), ...(m.capabilities.includes("Coding tools") ? ["Tools"] : [])].join(" · "); return { key: `builtin::${m.id}`, label: `${m.name} · ${detail}`, detail, model: m.name, builtInId: m.id, effort: m.capabilities.includes("Thinking depth") }; }),
      ...localServers.flatMap((srv) => srv.models.map((m) => ({ key: `local::${srv.baseUrl}::${m}`, label: `${m} · ${srv.baseUrl}`, detail: srv.baseUrl, model: m, serverBaseUrl: srv.baseUrl, effort: srv.effortModels.includes(m) }))),
    ];
    return { rows, red: [], status: rows.length ? null : "Cloak couldn't find any models on this PC.", note: null };
  }, [route, looking, managed, builtIns, catalogMemGb, dlProgress, localServers, lists, nearFailed, state.veniceAllTiers, surplusFilter]);

  const { primaryRec, onboardingModel, altRecs } = useMemo(() => {
    const fitting = builtIns.filter((m) => isGgufRunnable(m) && (catalogMemGb == null || catalogMemGb >= m.needsMemoryGb));
    const primary = fitting.find((m) => m.recommended) ?? fitting.find((m) => m.hardwareRecommended) ?? fitting[0] ?? null;
    const ready = builtIns.some((m) => m.installed && isGgufRunnable(m)) || localServers.some((s) => s.models.length > 0);
    const onboarding = route !== "local" || ready ? null : (builtIns.find((m) => !m.installed && hasProgress(m)) ?? primary);
    return { primaryRec: primary, onboardingModel: onboarding, altRecs: !onboarding || hasProgress(onboarding) ? [] : fitting.filter((m) => m.id !== onboarding.id && !m.installed && isRecModel(m)) };
  }, [route, builtIns, localServers, dlProgress, catalogMemGb]);

  const startingModel = (r: DoorRoute) => (r === "local" ? state.defaultModel : CLOUD_ROUTES[r].defaultModel(lists, state.chatModels[r], state.veniceAllTiers));
  const activeModel = chatModel ?? startingModel(route), configured = credentialsStatus?.configuredProviders;
  const continueOptions: ContinueOption[] = (["near", ...(configured?.includes("phala") ? ["phala" as const] : []), "venice", "surplus", ...(tempoAvailable ? ["tempo" as const] : []), ...COMPAT_ROUTES.filter((r) => configured?.includes(r)), ...(state.platform !== "linux" && phase3Status?.zkapiSupported !== false ? ["zkapi" as const] : [])] as CloudRoute[])
    .filter((r) => routeAllowedInProfile(r, state.securityProfile)).map((r) => ({ route: r, model: startingModel(r) }));
  const server = route === "local" ? state.localServerUrl : null, shownChoices = [...picker.rows, ...picker.red];
  const activeChoice: ModelChoice | null = !activeModel ? null : (shownChoices.find((c) => c.model === activeModel && (c.serverBaseUrl ?? null) === server) ?? { key: `active::${activeModel}`, label: server ? `${activeModel} · ${server}` : route === "local" ? localModelName(activeModel) : activeModel, detail: server ?? "", model: activeModel });
  const unlistedChoice = activeChoice && !shownChoices.includes(activeChoice) ? activeChoice : null, modelStop = route === "local" && state.localServerUrl === null ? (managed?.stop ?? null) : null;

  const openNewChat = (nextRoute: DoorRoute) => { if (!history.busy) { history.newChat(); setPickedRoute(nextRoute); } };
  const switchesHere = (target: DoorRoute) => !agentChat && target !== route && isTokenRoute(route) && isTokenRoute(target);
  const chooseRoute = (target: DoorRoute) => {
    if (target === route) return;
    history.setAgentOn(false);
    if (chatStarted && !switchesHere(target)) return openNewChat(target);
    history.updateDraft(chat.id, (d) => ({ text: d.text, route: target, files: [], notice: null }));
    if (chatStarted) setProviderSwitch({ chat: chat.id, route: target }); else setPickedRoute(target);
  };
  const startNewChat = () => { if (!history.busy) { history.newChat(); setModelFocus((n) => n + 1); } };
  useEffect(() => { if (modelFocus > 0) modelSelectRef.current?.focus(); }, [modelFocus]);
  const answering = chat.pending !== null;
  useEffect(() => { const held = document.activeElement; if (wasAnswering.current && !answering && (held === document.body || (held instanceof HTMLButtonElement && held.disabled))) composerRef.current?.focus(); wasAnswering.current = answering; }, [answering]);
  const stopTurn = () => { if (!chat.pending || !stoppable) return; const id = chat.id; (chat.pending.steps ? cloakIpc.stopAgentTask(id) : cloakIpc.stopChatTurn(chat.pending.turnId)).catch((e) => fail(e, id)); };
  const onRanChanged = useEffectEvent(() => { if (isLocalProfile) return; const id = chat.id; cloakIpc.ranAgentChats().then((ids) => setRanChats(new Set(ids)), (e: unknown) => fail(e, id)); });
  useEffect(() => { onRanChanged(); }, [isLocalProfile, chat.id, answering, vmRunning]);

  const openedRequest = useRef<ChatOpenRequest | null>(null);
  const onOpenRequest = useEffectEvent((req: ChatOpenRequest) => {
    if (openedRequest.current === req) return; openedRequest.current = req;
    if (req.kind === "compose") {
      history.setAgentOn(false); const opened = history.newChat(req.source); if (req.route) setPickedRoute(req.route);
      if (opened) setPrompt(req.text, req.route ?? pickedRoute, opened); requestAnimationFrame(() => composerRef.current?.focus());
    } else if (req.route === null) startNewChat(); else openNewChat(req.route);
    onOpenRequestHandled();
  });
  useEffect(() => { if (openRequest && !history.busy) onOpenRequest(openRequest); }, [openRequest, history.busy]);

  const attachFiles = async (paths?: string[]) => {
    const session = attachmentSession.current; paths ??= await pickAttachmentFiles();
    if (!paths.length || session !== attachmentSession.current) return;
    const recs = paths.filter(isRecording).length; setAttaching((n) => n + 1); setAttachingRecordings((n) => n + recs);
    const read = await Promise.allSettled(paths.map(async (p) => photoForLocalModel(await cloakIpc.readChatAttachment(p))));
    if (session !== attachmentSession.current) return;
    setAttaching((n) => n - 1); setAttachingRecordings((n) => n - recs);
    const files = read.flatMap((r) => (r.status === "fulfilled" ? [r.value] : [])), errors = read.flatMap((r) => (r.status === "rejected" ? [errText(r.reason)] : []));
    history.updateDraft(activeChatIdRef.current, (d) => ({ ...d, route: "local", files: [...d.files.filter((f) => !files.some((nf) => nf.name === f.name)), ...files], notice: errors.length ? errors.join(" ") : null }));
  };
  const onDragDrop = useEffectEvent((ev: DragDropEvent) => {
    if (ev.type === "leave") return setDropping(false);
    const ratio = window.devicePixelRatio, under = document.elementFromPoint(ev.position.x / ratio, ev.position.y / ratio), onComp = under !== null && composerFormRef.current?.contains(under) === true;
    if (ev.type !== "drop") return setDropping(onComp && route === "local");
    setDropping(false); if (!onComp) return;
    if (route === "local") void attachFiles(ev.paths); else history.updateDraft(chat.id, (d) => ({ ...d, route, notice: CLOUD_DROP_NOTICE }));
  });
  useEffect(() => { if (!isTauriRuntime()) return; let live = true, stop = () => {}; void getCurrentWebview().onDragDropEvent((e) => onDragDrop(e.payload)).then((u) => { if (live) stop = u; else u(); }); return () => { live = false; stop(); }; }, []);
  useWindowKeydown((e) => {
    const ctrlOnly = e.ctrlKey && !e.altKey && !e.shiftKey && !e.metaKey, ctrlShift = e.ctrlKey && e.shiftKey && !e.altKey && !e.metaKey;
    if (ctrlOnly && e.key.toLowerCase() === "n" && !document.querySelector("dialog[open]")) { e.preventDefault(); startNewChat(); }
    else if (ctrlOnly && e.key === "." && stoppable) { e.preventDefault(); stopTurn(); }
    else if (ctrlShift && e.key.toLowerCase() === "d" && !sending && !transcribing && !document.querySelector("dialog[open]")) { e.preventDefault(); void toggleDictation(); }
  });

  const handleModelChange = async (key: string) => {
    const choice = shownChoices.find((c) => c.key === key); if (!choice) return;
    if (route === "local") {
      const builtIn = builtIns.find((m) => m.id === choice.builtInId); if (builtIn && !builtIn.installed) return onOpenLocalModels();
      const baseUrl = builtIn ? null : choice.serverBaseUrl; if (baseUrl === undefined) return;
      try { await cloakIpc.setLocalServer(baseUrl, choice.model); await onRefreshState(); } catch (err) { fail(err); }
      return;
    }
    if (chatModel !== undefined) { if (choice.model === chatModel || history.busy) return; history.setAgentOn(agentChat); openNewChat(route); }
    await saveChatModel(route, choice.model);
  };

  const sentReply = sentFor === null ? undefined : messages.find((m) => m.sentRequest?.turnId === sentFor), sentShown = sentReply?.sentRequest ?? (chat.pending?.turnId === sentFor ? chat.pending.sentRequest : undefined);
  const listedChats = history.chats.filter((c) => !isEmptyChat(c, allDrafts[c.id])), cancelRewrite = (id: string | undefined) => { if (id) cloakIpc.cancelReword(id).catch((e) => fail(e)); };
  const deleteChat = async () => {
    if (deleting === null) return;
    const id = deleting, at = listedChats.findIndex((c) => c.id === id); setFocusAfterDelete({ chat: listedChats[at + 1]?.id ?? listedChats[at - 1]?.id ?? null }); setDeleting(null); cloakStarts[id]?.stop.abort();
    if (await history.remove(id)) {
      if (listedChats[at]?.messages[0]?.route === "near") { try { syncTraces(await cloakIpc.removeNearTrace(id)); } catch (e) { fail(e); } }
      onAnnounce("Chat deleted");
    }
  };

  const canUseNotes = !taskmarket && chat.continuedFrom === null && ragFolders.length > 0, useRag = canUseNotes && history.includeNotes;
  const livePendingText = useSyncExternalStore(history.subscribeStreams, () => history.readStream(chat.pending?.turnId));
  const deferredPendingText = useDeferredValue(chat.pending && !chat.pending.steps ? livePendingText : "");
  const nearTraceTurns = useMemo(() => (route === "near" ? extractNearTraceTurns(chat) : []), [route, chat]), chatTraceExported = exportedTraceIds.has(chat.id.toLowerCase());
  const handleToggleChatTrace = async () => {
    setTraceBusy(true);
    try { syncTraces(chatTraceExported ? await cloakIpc.removeNearTrace(chat.id) : await cloakIpc.exportNearTrace(chat.id, chat.messages[0]?.model ?? "", chat.created, nearTraceTurns)); onAnnounce(chatTraceExported ? "Removed exported NEAR trace" : "Exported NEAR trace to this PC"); }
    catch (err) { fail(err); } finally { setTraceBusy(false); }
  };
  const activeSupportsVision = route === "local" && localModelSupportsVision(activeModel, builtIns, managed), textOnly = route === "local" && !activeSupportsVision;
  const visionBlocked = textOnly && draftFiles.some((f) => f.kind === "image" && !f.text), photoTextOnly = textOnly && !visionBlocked && draftFiles.some((f) => f.kind === "image"), installedVisionBuiltIn = builtIns.find((m) => m.installed && m.hasVisionMmproj) ?? null;
  useEffect(() => { if (focusAfterDelete === null) return; const next = focusAfterDelete.chat; (next === null ? composerRef.current : document.querySelector<HTMLElement>(`[data-chat-id="${CSS.escape(next)}"] button`))?.focus(); }, [focusAfterDelete]);
  const stoppedBuiltIn = route === "local" && !(state.localServerUrl !== null || localServers.some((s) => s.active)) && activeChoice?.builtInId ? (builtIns.find((m) => m.id === activeChoice.builtInId && m.installed && !(managed?.running && managed.modelId === m.id)) ?? null) : null;
  const rawPreview = useScrubPreview(prompt.trim(), state.firewallSnapshot.maskEntities, 120), preview = rawPreview && (rawPreview.secretCount > 0 || rawPreview.entityCount > 0) ? rawPreview : null;
  useEffect(() => {
    const switched = prevChatIdRef.current !== chat.id; prevChatIdRef.current = chat.id;
    if (switched) nearBottomRef.current = true;
    if (!nearBottomRef.current) return;
    endRef.current?.scrollIntoView({ behavior: switched || Boolean(livePendingText) || window.matchMedia?.("(prefers-reduced-motion: reduce)").matches ? "auto" : "smooth", block: "nearest" });
  }, [chat.id, messages.length, sending, livePendingText, chat.pending?.steps?.length, chat.rewording !== null, chat.unsent !== null]);

  const guarantees = useMemo(() => {
    const fw = state.firewallSnapshot, proj = !taskmarket && activeProject ? [{ label: "Project", ok: true, value: [activeProject.name, activeProject.approvedFolders.length ? plural(activeProject.approvedFolders.length, "folder", "folders") : null, activeProject.privateTerms ? "extra private words" : null].filter(Boolean).join(" · ") }] : [];
    const shield = { label: "Privacy Shield", value: fw.blockSecrets ? (fw.maskEntities ? "Blocks secrets, replaces details" : "Blocks secrets") : "Secret blocking off", ok: fw.blockSecrets };
    const rewording = agentChat ? [] : [{ label: "Rewording", value: neverReword ? "Off, sent as written" : reviewsRewrites ? `Rewritten on this ${deviceNoun(state.platform)}, you check it` : `Rewritten on this ${deviceNoun(state.platform)}`, ok: !neverReword }];
    const cap = { label: "Daily cap", value: state.spendPolicy.enabled ? `${formatMicroUsd(state.spendSnapshot.spentTodayMicroUsd)} / ${formatMicroUsd(state.spendPolicy.dailyLimitMicroUsd)}` : "Spend cap off", ok: state.spendPolicy.enabled };
    if (isUnavailableBoundless(route)) return [{ label: "Provider", value: DOOR_ROUTE_META[route].label, ok: false }];
    const transport = (viaTor: boolean, direct = "Direct connection", directOk = false) => ({ label: "Transport", value: viaTor ? "Over Tor" : direct, ok: viaTor || directOk });
    if (route === "local") return [...proj, { label: "Network", value: server ? "The server may forward requests." : "Nothing leaves this PC", ok: !server }, { label: server ? "Server" : "Engine", value: server ?? "Built-in model on this PC", ok: !server }, { label: "Library", value: useRag ? `On (${plural(ragFolders.length, "folder", "folders")})` : ragFolders.length ? "Off for this message" : "No folders added", ok: true }, { label: server ? "Cloak fee" : "Cost", value: "$0.00", ok: true }];
    if (route === "zkapi") return [...proj, { label: "Tier", value: "Private Cloud · Unlinkable ZK / Tor", ok: true }, { label: "Isolation", value: sealedVmIsolationDetail(state.platform), ok: true }, { label: "Anonymity", value: "One-time key, Tor and Cover Traffic always on", ok: true }, ...rewording, shield, { label: "Payments", value: sealedVmPaymentDiskLabel(state.platform), ok: true }];
    const tail = [shield, cap];
    if (route === "near") return [...proj, { label: "Tier", value: "Private Cloud · Hardware TEE (E2EE)", ok: true }, { label: "Hardware", value: fw.nearRequireSignature ? "Verified, signed replies required" : "Verified", ok: true }, transport(fw.nearTor, "Direct connection", true), ...tail];
    if (route === "phala") return [...proj, { label: "Tier", value: "Private Cloud · Verified TEE", ok: true }, { label: "Hardware", value: "Gateway checked, signed receipts", ok: true }, transport(fw.tokenTor), ...rewording, ...tail];
    if (isTokenRoute(route)) return [...proj, { label: "Tier", value: "Private Cloud · Zero-retention", ok: true }, { label: "Provider", value: route === "tempo" ? "Boundless, paid per prompt in USDC.e" : route === "surplus" ? `Surplus Intelligence · ${state.surplusRequireZdr !== false ? "ZDR enforced" : "standard"}` : "Venice, zero retention", ok: true }, transport(fw.tokenTor), ...rewording, ...tail];
    return [...proj, { label: "Tier", value: "Standard Cloud (API key — remote provider sees scrubbed text)", ok: false }, { label: "Provider", value: SUGGESTED_PROVIDER[route], ok: true }, transport(route === "prime_inference" && Boolean(state.primeTor), "Direct HTTPS"), ...tail];
  }, [route, state, server, ragFolders.length, useRag, activeProject, taskmarket, agentChat, neverReword, reviewsRewrites]);

  const turnRequest = (chatId: string, resend: ChatResend, before: ChatMessage[], turnId: string, continued: boolean, reviewed?: string): ChatTurnRequest => {
    const isTaskmarket = (history.current(chatId) ?? chat).source === "taskmarket";
    return { ...resend, attachments: resend.route === "local" ? filesForModel(resend.attachments, activeSupportsVision) : resend.attachments, localServerUrl: server, omitLocalContext: isTaskmarket, turnId, chatId, history: earlierMessages(before, activeSupportsVision ? resend.model : undefined, server), useRag: !isTaskmarket && !continued && useRag, continued, reviewed };
  };
  const startBuiltInModel = async (builtIn: GgufModelStatusDto) => {
    setStarting(builtIn.name);
    try { const res = await (modelStart.current ??= startManagedLlamaChecked(builtIn.id).finally(() => { modelStart.current = null; })); if (res.status) setManaged(res.status); return res; }
    finally { setStarting(null); }
  };
  const startChosenModel = async (model: string): Promise<ModelStop | null> => {
    const [status, cat] = await Promise.all([cloakIpc.getManagedLlamaStatus(), cloakIpc.listGgufCatalog()]);
    const builtIn = cat.models.find((m) => m.name === model) ?? cat.models.find((m) => m.recommended);
    if (!builtIn || (status.running && status.modelId === builtIn.id)) return null;
    const { status: next, error: startErr } = await startBuiltInModel(builtIn);
    if (!startErr && next) { onAnnounce(next.summary); return null; }
    if (next?.stop?.modelId === builtIn.id) return next.stop;
    throw startErr;
  };
  const cloakNeed = useEffectEvent((sendRoute: DoorRoute, task: boolean): "start" | { stop: string | null } | null => {
    const fw = state.firewallSnapshot, needs = routeAllowedInProfile(sendRoute, state.securityProfile) && (task || sendRoute === "zkapi" ? !cloakRunning : isTokenRoute(sendRoute) ? fw.tokenTor && !cloakRunning : (sendRoute === "near" ? fw.nearTor && Boolean(credentialsStatus?.hasNearKey) : sendRoute === "phala" && fw.tokenTor && Boolean(credentialsStatus?.configuredProviders?.includes("phala"))) && phase3Status?.torState !== "running");
    return !needs ? null : cloudStop ? { stop: waitingWords(cloudStop.part, cloudStop.stop) } : "start";
  });
  const cloakFirst = async (chatId: string, sendRoute: DoorRoute, task = false): Promise<{ stop: string | null } | null> => {
    const need = cloakNeed(sendRoute, task); if (need !== "start") return need;
    const stop = new AbortController(), stopped = new Promise<{ stop: string | null }>((res) => stop.signal.addEventListener("abort", () => res({ stop: null })));
    setCloakStarts((prev) => ({ ...prev, [chatId]: { started: Date.now(), stop } }));
    try { return await Promise.race([onStartCloak(stop.signal).then(() => null), stopped]); } catch (err) { return { stop: errText(err) }; }
    finally { setCloakStarts((prev) => (prev[chatId]?.stop === stop ? (() => { const next = { ...prev }; delete next[chatId]; return next; })() : prev)); }
  };
  useEffect(() => { if (isLocalProfile) Object.values(cloakStarts).forEach((s) => s.stop.abort()); }, [isLocalProfile, cloakStarts]);

  const ask = async (chatId: string, resend: ChatResend, question: ChatMessage, before: ChatMessage[], fresh: boolean, continued: boolean, reviewed?: string) => {
    const turnId = crypto.randomUUID(), turn = history.beginTurn(chatId, turnId, resend.route, resend.model), localServer = resend.route === "local" ? server : undefined;
    const failAns = (text: string, stopped: boolean) => turn.answer({ id: crypto.randomUUID(), role: "assistant", text, route: resend.route, model: resend.model, failure: { kind: "notSent", stopped, question, resend, localServer } });
    setError(null); if (fresh) turn.show(question);
    try {
      const modelStopped = resend.route === "local" && state.localServerUrl === null ? await startChosenModel(resend.model) : null;
      if (modelStopped) return failAns(modelStopWords(modelStopped), false);
      const cloakStopped = await cloakFirst(chatId, resend.route);
      if (cloakStopped) return failAns(cloakStopped.stop ?? "", cloakStopped.stop === null);
      const request = turnRequest(chatId, resend, before, turnId, continued, reviewed);
      let buffered = "", flushTimer: number | null = null;
      const flush = () => { if (flushTimer !== null) { window.clearTimeout(flushTimer); flushTimer = null; } if (buffered) { const c = buffered; buffered = ""; turn.write(c); } };
      let resp: ChatTurnResponse;
      try { resp = await cloakIpc.sendChatTurn(request, (piece) => { buffered += piece; if (flushTimer === null) flushTimer = window.setTimeout(flush, 65); }); } finally { flush(); }
      const sentPhoto = resp.route === "local" && !resp.blocked && !resp.failure && !resp.stopped && request.attachments.some((f) => f.imageDataBase64);
      const { reply: text, blockReason: _br, timestamp: _ts, stopped, failure, tokens, nearSignature, sentRequest, ...rest } = resp;
      const reply: ChatMessage = { ...rest, role: "assistant", text, pays: resend.pays, tokens: tokens ?? undefined, nearSignature: nearSignature ?? undefined, sentRequest: sentRequest ?? undefined, photoServer: sentPhoto ? server : undefined, failure: failure ? { kind: failure, stopped, question, resend, localServer } : undefined };
      turn.answer(reply);
      if (!resp.blocked && !resp.failure) onReplyArrived(chatId, reply);
      if (!resp.blocked) { await turn.save(question); if (!resp.failure) await turn.save(reply); }
      await onRefreshState();
      const msg = resp.neuralPiiBlocked ? "Smart masking unavailable — nothing was sent" : resp.blocked ? "Secret blocked before it was sent" : resp.stopped ? "Stopped" : resp.failure ? "Request failed" : null;
      if (msg) onAnnounce(msg);
    } catch (err) { fail(err, chatId); } finally { turn.end(); }
  };

  const runTask = async (chatId: string, taskRoute: "zkapi" | "tempo" | "venice", model: string, text: string) => {
    const turn = history.beginTurn(chatId, crypto.randomUUID(), taskRoute, model, true); setError(null);
    const task: ChatMessage = { id: crypto.randomUUID(), role: "user", text, route: taskRoute, model, agent: true }; turn.show(task);
    const steps: AgentStep[] = []; let reworded: string | undefined;
    try {
      const ending = cloakIpc.startAgentTask({ chatId, route: taskRoute, model, task: text }, (u) => { if (u.kind === "step") { steps.push(u.step); turn.step(u.step); } else { reworded = u.text; turn.reworded(u.text); } });
      ending.catch(() => undefined); await turn.save(task);
      const end = await ending, reply: ChatMessage = { id: crypto.randomUUID(), role: "assistant", text: end.kind === "answered" ? end.answer : "", route: taskRoute, model, steps, reworded };
      if (end.kind === "answered") { turn.answer(reply); onReplyArrived(chatId, reply); } else { turn.answer({ ...reply, end }); onAnnounce(taskEndTitle(end)); }
      await turn.save(reply); await onRefreshState();
    } catch (err) { fail(err, chatId); } finally { turn.end(); }
  };
  const boxModel = async (): Promise<string | { stop: string }> => {
    if (route === "local" && stoppedBuiltIn && starting === null) {
      const { status: st, error: startErr } = await startBuiltInModel(stoppedBuiltIn);
      if (startErr) return { stop: errText(startErr) };
      await onRefreshState(); return st?.modelName ?? (activeModel || stoppedBuiltIn.name);
    }
    if (activeModel !== "" || (route !== "venice" && route !== "zkapi")) return activeModel;
    setReadingModels(true);
    try {
      const list = await loadModels(route), pick = CLOUD_ROUTES[route].defaultModel({ ...lists, [route]: list }, state.chatModels[route], state.veniceAllTiers);
      return pick || { stop: route === "venice" ? "Venice lists no private models right now." : "The service lists no model now. Try again later." };
    } catch (err) { return { stop: route === "zkapi" ? "Cloak couldn't read zkAPI's models. Try again." : errText(err) }; }
    finally { setReadingModels(false); }
  };
  const emptyComposer = (chatId = activeChatIdRef.current) => history.updateDraft(chatId, () => EMPTY_DRAFT);
  const putInBox = (chatId: string, back: BoxBack) => history.updateDraft(chatId, (d) => ({ ...d, route: d.route ?? route, text: back.text ? (d.text.trim() === "" ? back.text : `${d.text}\n\n${back.text}`) : d.text, files: [...d.files.filter((f) => !back.files.some((bf) => bf.name === f.name)), ...back.files] }));
  const startFromBox = async (chatId: string, task: boolean, back: BoxBack): Promise<string | null> => {
    const model = (await cloakFirst(chatId, route, task)) ?? (await boxModel());
    if (typeof model === "string") return model;
    putInBox(chatId, back); if (model.stop !== null) setError({ chat: chatId, text: model.stop }); return null;
  };
  const submitTask = async () => { cancelDictation(); const text = prompt.trim(); if (!text || busy || runBlock !== null || !hasAgent(route)) return; const chatId = chat.id, back = { text, files: draftFiles }; emptyComposer(chatId); const model = await startFromBox(chatId, true, back); if (model !== null) await runTask(chatId, route, model, text); };
  const runAgain = async (taskRoute: "zkapi" | "tempo" | "venice", model: string, text: string) => { const chatId = chat.id, s = await cloakFirst(chatId, taskRoute, true); if (s === null) await runTask(chatId, taskRoute, model, text); else if (s.stop !== null) setError({ chat: chatId, text: s.stop }); };
  const boxDraft = (allowScrubAndSend: boolean, overridePrompt?: string) => {
    cancelDictation(); const files = draftFiles; if (visionBlocked) return null;
    const rawPrompt = overridePrompt ?? prompt;
    const defPrompt = files.every((f) => f.kind === "audio" || f.kind === "video") ? "Summarize the attached transcript and list key takeaways." : files.every((f) => f.kind === "image" && !f.text) ? "Describe what you see in the attached image." : "Summarize the attached local files.";
    const trimmed = rawPrompt.trim() || (files.length ? defPrompt : ""); if (!trimmed || busy || attaching > 0) return null;
    return { prompt: trimmed, text: allowScrubAndSend && preview && overridePrompt === undefined ? preview.scrubbed : trimmed, files, allowScrubAndSend, back: { text: rawPrompt.trim(), files } };
  };
  const draftTurn = (box: NonNullable<ReturnType<typeof boxDraft>>, model: string): DraftTurn => {
    const pays = route === "venice" ? venicePays : undefined;
    return { question: { id: crypto.randomUUID(), role: "user", text: box.text, route, model, pays, attachments: box.files.length ? box.files.map(holdAttachment) : undefined }, resend: { route, model, prompt: box.prompt, wording: { kind: "asWritten" }, allowScrubAndSend: box.allowScrubAndSend, attachments: box.files, pays } };
  };
  const asNewChat = <T extends DraftTurn>(t: T): T => { const pays = t.resend.route === "venice" ? state.venicePays : undefined; return { ...t, question: { ...t.question, pays }, resend: { ...t.resend, pays } }; };
  const askDraft = (chatId: string, fresh: boolean, draft: DraftTurn, reviewed?: string) => { const t = fresh ? asNewChat(draft) : draft, now = history.current(chatId); if (now) void ask(chatId, t.resend, t.question, now.messages, true, now.continuedFrom !== null, fresh ? undefined : reviewed); };
  const send = (to: DoorRoute, go: (chatId: string, fresh: boolean) => void) => { const from = messages.at(-1)?.route, turns = earlierMessages(messages).length / 2; if (from !== undefined && from !== to && turns > 0) setSwitching({ to, from, turns, go }); else go(chat.id, false); };
  const closeSwitch = useCallback(() => setSwitching(null), []), switchTo = switching ? DOOR_ROUTE_META[switching.to].shortLabel : "", switchFrom = switching ? DOOR_ROUTE_META[switching.from].shortLabel : "";

  const rewordIn = async (chatId: string, to: DoorRoute, original: string, again: boolean): Promise<RewordOutcomeDto> => {
    const id = crypto.randomUUID(); history.reword(chatId, { rewording: { id, route: to, original, started: Date.now(), again }, stop: null });
    try { return await cloakIpc.rewordTexts(id, [original]); } catch (err) { return { outcome: "stopped", reason: "refused", title: "Couldn't rewrite this prompt.", detail: errText(err) }; }
    finally { history.reword(chatId, { rewording: null }); }
  };
  const sendWaiting = (chatId: string, unsent: UnsentTurn, wording: TurnWording, reviewed?: string) => { history.reword(chatId, { unsent: null, stop: null }); const now = history.current(chatId); if (now) void ask(chatId, { ...unsent.resend, wording }, wording.kind === "reworded" ? { ...unsent.question, reworded: wording.text.trim() } : unsent.question, now.messages, true, now.continuedFrom !== null, reviewed); };
  const rewordFlow = async (chatId: string, draft: DraftTurn, opts: { again: boolean; back: BoxBack | null; sends: boolean }) => {
    const outcome = await rewordIn(chatId, draft.resend.route, draft.resend.prompt, opts.again), cur = history.current(chatId);
    if (!cur || (opts.again && !cur.unsent)) return;
    if (outcome.outcome === "stopped") { const backTxt = opts.again ? "The message is as it was." : "Your message is back in the box."; history.reword(chatId, { stop: { title: outcome.title, detail: outcome.detail ? `${backTxt} ${outcome.detail}` : backTxt, back: opts.back, again: opts.again } }); return; }
    const unsent: UnsentTurn = opts.again ? { ...cur.unsent!, reworded: outcome.texts[0] } : { ...draft, reworded: outcome.texts[0] };
    if (opts.sends) sendWaiting(chatId, unsent, { kind: "reworded", text: unsent.reworded }); else history.reword(chatId, { unsent });
  };
  const sendUnsent = (wording: TurnWording, reviewed?: string) => { const u = chat.unsent; if (!u) return; const left = chat.id; send(u.resend.route, (chatId, fresh) => { if (!fresh) return sendWaiting(chatId, u, wording, reviewed); history.reword(left, { unsent: null, stop: null }); sendWaiting(chatId, asNewChat(u), wording); }); };
  const sendTurn = (allowScrubAndSend: boolean) => {
    if (boxHeld) return; const box = boxDraft(allowScrubAndSend); if (!box) return;
    const sourceChatId = chat.id;
    const go = async (chatId: string, fresh: boolean) => { emptyComposer(sourceChatId); const model = await startFromBox(chatId, false, box.back); if (model === null) return; const draft = draftTurn(box, model); if (!rewordsHere) askDraft(chatId, fresh, draft); else void rewordFlow(chatId, fresh ? asNewChat(draft) : draft, { again: false, back: box.back, sends: !reviewsRewrites }); };
    if (rewordsHere && reviewsRewrites) void go(chat.id, false); else send(route, (chatId, fresh) => void go(chatId, fresh));
  };

  const runReview = async (of: "box" | "unsent", expectedFp?: string, overridePrompt?: string) => {
    const targetChatId = chat.id, seq = reviewSeq.next(); setReviewBusy(true);
    try {
      const turn = await (async () => {
        if (of === "unsent") { const u = chat.unsent; if (!u) return null; const wording: TurnWording = { kind: "reworded", text: u.reworded }; return { resend: { ...u.resend, wording }, send: (fp: string) => sendUnsent(wording, fp) }; }
        const box = boxDraft(false, overridePrompt); if (!box) return null;
        const listed = activeModel === "" && (route === "venice" || route === "zkapi"), model = (listed ? await cloakFirst(targetChatId, route) : null) ?? (await boxModel());
        if (typeof model !== "string") { if (model.stop !== null) setError({ chat: targetChatId, text: model.stop }); return null; }
        const draft = draftTurn(box, model); return { resend: draft.resend, send: (fp: string) => send(route, (chatId, fresh) => { emptyComposer(targetChatId); askDraft(chatId, fresh, draft, fp); }) };
      })();
      if (!reviewSeq.isCurrent(seq) || activeChatIdRef.current !== targetChatId) return;
      const res = turn ? await cloakIpc.reviewChatTurn(turnRequest(targetChatId, turn.resend, messages, crypto.randomUUID(), chat.continuedFrom !== null)) : null;
      if (!reviewSeq.isCurrent(seq) || activeChatIdRef.current !== targetChatId) return;
      if (res && res.state !== "ready") setError({ chat: targetChatId, text: res.reason });
      const ready = res?.state === "ready" ? res : null;
      if (!turn || !ready) setReview(null); else if (expectedFp !== undefined && ready.fingerprint === expectedFp) { setReview(null); turn.send(ready.fingerprint); } else setReview({ chatId: targetChatId, of, ready, stale: expectedFp !== undefined });
    } catch (err) { if (reviewSeq.isCurrent(seq)) { setReview(null); fail(err, targetChatId); } }
    finally { if (reviewSeq.isCurrent(seq)) setReviewBusy(false); }
  };

  const tryCloud = useCallback((at: number) => { const q = messages.slice(0, at).reverse().find((m) => m.role === "user"); if (q) setContinuing({ chatId: chat.id, origin: chat.source, title: chatTitle(chat, history.readDraft(chat.id)), question: q.text, answer: messages[at].text, earlierTurns: messages.filter((m) => m.role === "user").length > 1, attachments: (q.attachments?.length ?? 0) > 0 }); }, [chat, messages, history]);
  const continueInCloud = (option: ContinueOption, text: string) => { const from = continuing; setContinuing(null); if (!from) return; const opened = history.newChat(from.origin, { id: from.chatId, title: from.title }); if (opened !== null) { history.setAgentOn(false); reviewChat.current = opened; setPickedRoute(option.route); setPrompt(text, option.route, opened); } };
  const onChatOpened = useEffectEvent(() => { if (reviewChat.current !== chat.id) return; reviewChat.current = null; composerRef.current?.focus(); if (!rewordsHere) void runReview("box"); });
  useEffect(() => { onChatOpened(); }, [chat.id]);
  const giveBack = useEffectEvent(() => { const stop = history.current(chat.id)?.stop, back = stop?.back; if (stop && back) { history.reword(chat.id, { stop: { ...stop, back: null } }); putInBox(chat.id, back); } });
  useEffect(() => { giveBack(); }, [chat.id, chat.stop]);
  const { retryHint, retryModel } = (() => {
    const failure = messages.at(-1)?.failure;
    if (failure?.resend.route !== "local") return {};
    const { question, resend, localServer: original } = failure;
    if (original && server === null && !question.attachments?.length) {
      const installed = builtIns.filter((m) => m.installed), rm = installed.find((m) => m.name === activeModel || m.id === activeModel)?.name ?? (managed?.running ? managed.modelName : null) ?? (installed.find((m) => m.recommended) ?? installed[0])?.name;
      if (rm) return { retryModel: rm };
    }
    if (original !== server || resend.model !== activeModel) return { retryHint: `To ask again, select ${resend.model} on ${original ?? "the built-in engine"}.` };
    if (textOnly && resend.attachments.some((f) => f.imageDataBase64)) return { retryHint: "Restore photo support for this model to ask again." };
    return {};
  })();
  const retry = async (failedId: string, failure: ChatFailure) => {
    const resend = retryModel ? { ...failure.resend, model: retryModel } : failure.resend, question = retryModel ? { ...failure.question, model: retryModel } : failure.question;
    history.dismiss(chat.id, failedId); await ask(chat.id, resend, question, messages.filter((m) => m.id !== failedId), false, chat.continuedFrom !== null);
  };
  const handleToggleRead = useCallback((id: string, text: string) => { toggleReading(id, text).catch((err) => setError({ chat: chat.id, text: errText(err) })); }, [chat.id]);

  const hasCloudSecrets = route !== "local" && state.firewallSnapshot.blockSecrets && (preview?.secretCount ?? 0) > 0;
  const torRule: "nearTor" | "tokenTor" | null = route === "near" ? "nearTor" : isTokenRoute(route) || route === "phala" ? "tokenTor" : null, torOn = torRule !== null && state.firewallSnapshot[torRule];
  const torLabel = route === "near" ? "NEAR" : DOOR_ROUTE_META[route].shortLabel, torActiveHere = route === "near" || route === "phala" ? phase3Status?.torState === "running" : cloakRunning;
  const torTip = !torOn ? `Tor is off, so ${torLabel} sees this PC's address. Click to send over Tor.` : torActiveHere ? `Tor is on, so ${torLabel} sees a Tor address, not yours. It's slower. Click to go direct.` : `Tor is on for ${torLabel}. Cloak starts when you send and connects through Tor. Click to go direct.`;
  const threadUsage = useMemo(() => messages.reduce((acc, m) => { if (m.role === "assistant" && !m.blocked) { if (m.tokens) acc.totalTokens += m.tokens.input + m.tokens.output; if (m.costMicroUsd && m.costMicroUsd > 0) acc.costMicroUsd += m.costMicroUsd; } return acc; }, { totalTokens: 0, costMicroUsd: 0 }), [messages]);
  const hiddenCount = Math.max(0, messages.length - visibleLimit), windowedMessages = hiddenCount > 0 ? messages.slice(hiddenCount) : messages, quickstartBadge = getQuickstartBadgeState(state.completedCodingAgentQuickstart, true);
  const chatList = (
    <ChatList
      overlay={drawerOverlay} onCloseOverlay={drawerOverlay ? onToggleDrawer : undefined}
      chats={listedChats} drafts={allDrafts} openId={chat.id} newChatOpen={isEmptyChat(chat, curDraft)} busy={history.busy}
      projects={state.projectProfiles} activeProjectId={state.activeProjectId} exportedTraceIds={exportedTraceIds}
      onSelectProject={async (id: string | null) => { try { const n = await cloakIpc.setActiveProjectProfile(id); onStateUpdated(n); onAnnounce(`Active project: ${id ? n.projectProfiles.find((p) => p.id === id)?.name ?? "Project" : "All folders"}`); } catch (e) { fail(e); } }}
      onManageProjects={() => setModal("projects")} onSelect={history.select} onDelete={setDeleting}
      onNewChat={() => { startNewChat(); if (drawerOverlay) onToggleDrawer?.(); }}
    />
  );

  return (
    <div className="relative flex h-full min-h-0 gap-4">
      {drawerOpen && (drawerOverlay ? <div className="absolute inset-0 z-40 flex bg-black/35" onClick={onToggleDrawer}><div className="h-full max-w-full shadow-xl" onClick={(e) => e.stopPropagation()}>{chatList}</div></div> : chatList)}
      <div className="@container flex min-w-0 flex-1 flex-col gap-4">
        <header className="space-y-2 pb-2 border-b border-hairline">
          <div className="flex flex-wrap items-center gap-2">
            {onToggleDrawer && workspaceTab === "chat" && (
              <button
                type="button"
                aria-label={drawerOpen ? "Hide chats sidebar" : "Show chats sidebar"}
                aria-expanded={drawerOpen}
                title={`${drawerOpen ? "Hide" : "Show"} chats sidebar (Ctrl+Alt+S)`}
                onClick={onToggleDrawer}
                className={[
                  "inline-flex h-[32px] w-[32px] shrink-0 items-center justify-center",
                  "rounded-[7px] border cursor-pointer transition-colors",
                  drawerOpen
                    ? "border-strong bg-active text-ink"
                    : "border-hairline bg-card text-sec hover:bg-hover hover:text-ink",
                ].join(" ")}
              >
                <PanelLeft aria-hidden="true" className="h-4 w-4" />
              </button>
            )}
            <div
              role="tablist"
              aria-label="Chat workspace mode"
              className="inline-flex shrink-0 items-center rounded-[8px] border border-hairline bg-subtle p-0.5"
            >
              <button
                type="button"
                role="tab"
                aria-selected={workspaceTab === "chat"}
                data-testid="chat.tab.chat"
                onClick={() => setWorkspaceTab("chat")}
                className={[
                  "rounded-[6px] px-2.5 py-1 text-[12px] font-medium cursor-pointer transition-colors",
                  workspaceTab === "chat"
                    ? "bg-card text-ink shadow-xs"
                    : "text-sec hover:text-ink",
                ].join(" ")}
              >
                Chat
              </button>
              <button
                type="button"
                role="tab"
                aria-selected={workspaceTab === "agent"}
                data-testid="chat.tab.agent"
                onClick={() => setWorkspaceTab("agent")}
                className={[
                  "rounded-[6px] px-2.5 py-1 text-[12px] font-medium cursor-pointer transition-colors",
                  workspaceTab === "agent"
                    ? "bg-card text-ink shadow-xs"
                    : "text-sec hover:text-ink",
                ].join(" ")}
              >
                Agent
              </button>
            </div>
            {workspaceTab === "chat" && (
              <div className="flex min-w-0 flex-1 flex-wrap items-center gap-2">
                <CloudProviderPicker
                  state={state}
                  route={route}
                  chatStarted={chatStarted}
                  switchesHere={switchesHere}
                  tempoAvailable={tempoAvailable}
                  credentialsStatus={credentialsStatus}
                  phase3Status={phase3Status}
                  onSelectRoute={chooseRoute}
                  onConfigureProvider={(tab) => onOpenPrivateCloud(tab)}
                  onOpenLocalModels={onOpenLocalModels}
                />
              </div>
            )}
            <div className="flex flex-wrap shrink-0 items-center gap-1.5">
              {(threadUsage.totalTokens > 0 || threadUsage.costMicroUsd > 0) && <button type="button" onClick={() => onOpenPrivateCloud()} title="Thread usage summary · Open Private Cloud & Cloud Spend Activity" className="inline-flex items-center gap-1.5 rounded-full border border-hairline bg-subtle px-2.5 py-1 text-[11px] font-medium tabular-nums text-sec cursor-pointer hover:bg-hover">{threadUsage.totalTokens > 0 && <span>{formatInt(threadUsage.totalTokens)} tok</span>}{threadUsage.costMicroUsd > 0 && <span className="text-ink">{formatMicroUsd(threadUsage.costMicroUsd)}</span>}</button>}
              {route === "near" && nearTraceTurns.length > 0 && <button type="button" disabled={traceBusy} aria-label={chatTraceExported ? "Remove Trace" : "Export Trace"} onClick={() => void handleToggleChatTrace()} title={chatTraceExported ? "Remove this chat's exported trace from the Traces folder" : "Export this NEAR chat as a local trace file"} className="cloak-btn-secondary inline-flex items-center gap-1.5"><Download aria-hidden="true" className="h-3.5 w-3.5" /><span className="hidden @[640px]:inline whitespace-nowrap">{chatTraceExported ? "Remove Trace" : "Export Trace"}</span></button>}
              {onOpenPhonePairing && <button type="button" aria-label={phonePairedName ? "Phone Paired" : "Pair Phone"} onClick={onOpenPhonePairing} title={phonePairedName ? `Paired with ${phonePairedName}` : "Pair Regents Mobile"} className="cloak-btn-secondary inline-flex items-center gap-1.5"><Smartphone aria-hidden="true" className={`h-3.5 w-3.5 ${phonePairedName ? "text-ok" : ""}`} /><span className="hidden @[640px]:inline whitespace-nowrap">{phonePairedName ? "Phone Paired" : "Pair"}</span></button>}
              <button type="button" onClick={() => setModal("quickstart")} title={quickstartBadge.tooltip} aria-label={`Coding-Agent Protection Quickstart (${quickstartBadge.accessibilityValue})`} data-testid="coding-agent-quickstart-button" className="cloak-quickstart-btn inline-flex min-h-[30px] items-center gap-1.5 px-2.5 py-1 text-[12px] font-medium cursor-pointer shrink-0">{state.completedCodingAgentQuickstart ? <ShieldCheck aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-ok" /> : <Shield aria-hidden="true" className="h-3.5 w-3.5 shrink-0" />}<span className="hidden @[640px]:inline whitespace-nowrap">{state.completedCodingAgentQuickstart ? "Agents protected" : "Protect agents"}</span></button>
              <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5" aria-label="Delete this chat" disabled={!chatStarted || history.busy} title="Delete this chat" onClick={() => setDeleting(chat.id)}><Trash2 aria-hidden="true" className="h-3.5 w-3.5" /><span className="hidden @[640px]:inline whitespace-nowrap">Delete</span></button>
            </div>
          </div>
          {workspaceTab === "chat" && (
          <div className="flex flex-wrap items-center gap-2">
            <div className="flex min-w-0 flex-1 items-center gap-2">
              <Cpu aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-muted" /><label htmlFor="chat-model-select" className="sr-only">Active model</label>
              <select ref={modelSelectRef} id="chat-model-select" value={activeChoice?.key ?? ""} aria-describedby="chat-model-hint" title={activeChoice?.label} disabled={starting !== null || cloakStart !== null} onFocus={() => onModelsShown()} onChange={(e) => void handleModelChange(e.target.value)} className="cloak-input w-full max-w-[260px] min-w-0 truncate py-1 text-[12px]">
                {picker.status !== null && <option value="" disabled className="text-[12px]">{picker.status}</option>}{unlistedChoice && <option value={unlistedChoice.key} className="text-[12px]">{unlistedChoice.label}</option>}
                {picker.rows.map((c) => <option key={c.key} value={c.key} title={c.detail} className="text-[12px]">{c.label}</option>)}
                {picker.red.length > 0 && <optgroup label="NEAR AI Red">{picker.red.map((c) => <option key={c.key} value={c.key} title={c.detail} className="text-[12px]">{c.label}</option>)}</optgroup>}
                {picker.note !== null && <option value="" disabled className="text-[12px]">{picker.note}</option>}
              </select>
              {route === "surplus" && <input type="search" aria-label="Filter Surplus models" value={surplusFilter} onChange={(e) => setSurplusFilter(e.target.value)} placeholder="Search models…" className="cloak-input w-full max-w-[150px] min-w-0 py-1 text-[11.5px]" />}
            </div>
            {state.securityProfile === "privateCloud" && <button type="button" aria-haspopup="dialog" onClick={() => { setSuggesting(true); setSuggestions(null); cloakIpc.smartPrivateSuggestions().then(setSuggestions, (e: unknown) => { setSuggesting(false); fail(e); }); }} className="inline-flex shrink-0 items-center gap-1 text-[11.5px] font-medium leading-snug text-sec cursor-pointer hover:underline"><Sparkles aria-hidden="true" className="h-3 w-3" />Suggestions</button>}
            {(() => { const hint = starting !== null ? `Starting ${starting}…` : chatModel !== undefined ? `Choosing a different model starts a new chat with ${DOOR_ROUTE_META[route].label}.` : server ? "This server may forward requests." : (activeChoice?.detail ?? ""); return <p id="chat-model-hint" title={hint || undefined} dir="auto" className="min-w-0 text-right text-[11.5px] leading-snug text-muted">{hint}</p>; })()}
          </div>
          )}
        </header>

        <div className={workspaceTab === "agent" ? "flex min-h-0 flex-1 flex-col" : "hidden"} aria-hidden={workspaceTab !== "agent"}>
          <AgentView
            state={state}
            catalog={catalog}
            managed={managed}
            isVisible={workspaceTab === "agent"}
            onRefreshState={onRefreshState}
            onManagedUpdated={setManaged}
            onOpenLocalModels={onOpenLocalModels}
            onAnnounce={onAnnounce}
          />
        </div>

        <div
          className={[
            workspaceTab === "chat" ? "grid" : "hidden",
            "min-h-0 flex-1 grid-rows-[1fr_auto] gap-4 overflow-y-auto overscroll-contain",
            "@3xl:grid-cols-[1fr_256px] @3xl:grid-rows-1",
          ].join(" ")}
        >
          <div className="flex min-w-0 flex-col gap-3 @3xl:min-h-0">
            <div ref={transcriptRef} onScroll={(e) => { const el = e.currentTarget; nearBottomRef.current = el.scrollHeight - el.scrollTop - el.clientHeight <= 64; }} className={`cloak-card flex-1 overflow-y-auto overscroll-contain p-4 @max-3xl:[contain:size] ${preview ? "@max-3xl:min-h-16" : "@max-3xl:min-h-32"}`} aria-label="Conversation transcript">
              <div className="mx-auto flex min-h-full w-full max-w-[780px] flex-col space-y-3">
              {chat.continuedFrom && <AlertBanner tone="info" icon={<GitBranch aria-hidden="true" className="h-3.5 w-3.5" />} title={<span className="[overflow-wrap:anywhere]">Continued from local chat “{chat.continuedFrom.title}”</span>} actions={history.chats.some((c) => c.id === chat.continuedFrom?.id) ? <button type="button" className="cloak-btn-secondary shrink-0 text-[11.5px]" onClick={() => chat.continuedFrom && history.select(chat.continuedFrom.id)}>Open Local Chat</button> : undefined}><p dir="auto" className="text-sec">Local files, local notes and earlier local turns were not copied.</p></AlertBanner>}
              {!chatStarted ? (
                <div className="flex flex-col items-center justify-start pt-5 pb-6 text-center space-y-4">
                  <CloakTileLogo size={40} />
                  <div className="space-y-1 max-w-md"><h1 className="text-[17px] font-semibold tracking-tight">{server ? "Chat" : "Private Chat"} · {DOOR_ROUTE_META[route].label}</h1><p dir="auto" className="text-[12.5px] text-sec">{route === "local" ? server ? "Cloak cannot verify where this server processes messages." : `Local on this ${deviceNoun(state.platform)}.` : `Privacy Shield checks every message on this ${deviceNoun(state.platform)} before it is sent.`}</p></div>
                  {onboardingModel ? (() => {
                    const live = dlProgress[onboardingModel.id], done = live?.downloadedBytes ?? onboardingModel.downloadedBytes, total = live?.totalBytes || onboardingModel.totalBytes;
                    const hasPartial = Boolean(onboardingModel.hasPartials) || done > 0, startDl = (id: string) => void cloakIpc.downloadGgufModel(id).catch((e) => fail(e));
                    return (
                      <div className="w-full max-w-lg rounded-[10px] border border-hairline bg-subtle p-4 text-left space-y-3">
                        <div className="space-y-1">
                          <div className="flex flex-wrap items-center gap-2"><span className="text-[13.5px] font-semibold">{onboardingModel.name}</span>{primaryRec?.id === onboardingModel.id && <span className="text-[11px] font-medium text-ok">Recommended</span>}</div>
                          {!live && <p className="text-[12px] tabular-nums text-sec">{hasPartial ? `${formatBytesProgress(done, total)} · Paused` : `${formatGbValue(onboardingModel.downloadGb)} download${catalogMemGb ? ` for ${Math.round(catalogMemGb)} GB ${deviceNoun(state.platform)}` : ""}, then it works offline.`}</p>}
                        </div>
                        {!live && hasPartial && <ProgressBar percent={total > 0 ? (done / total) * 100 : 0} label="Paused download" tone="cta" />}
                        <div className="flex flex-wrap items-center gap-2">
                          {live ? (
                            <div className="w-full"><ModelProgressStrip phase={live.phase} downloadedBytes={done} totalBytes={total} onPause={() => void cloakIpc.pauseGgufDownload(onboardingModel.id).catch((e) => fail(e))} onCancel={() => void cloakIpc.cancelGgufDownload(onboardingModel.id).catch((e) => fail(e))} /></div>
                          ) : (
                            <div className="flex flex-wrap items-center gap-1.5">
                              <button type="button" onClick={() => startDl(onboardingModel.id)} className="cloak-btn-primary">{hasPartial ? "Continue" : "Download"}</button>
                              {hasPartial && <button type="button" onClick={() => void cloakIpc.cancelGgufDownload(onboardingModel.id).catch((e) => fail(e))} className="cloak-btn-secondary">Remove partial</button>}
                            </div>
                          )}
                          <button type="button" onClick={onOpenLocalModels} className="ml-auto text-[12px] font-medium text-info hover:underline cursor-pointer">More Models…</button>
                        </div>
                        {altRecs.length > 0 && (
                          <div className="border-t border-hairline pt-2.5 space-y-2">
                            {altRecs.map((alt) => (
                              <div key={alt.id} className="flex items-center justify-between gap-2">
                                <div className="min-w-0"><p className="truncate text-[12.5px] font-medium">{alt.name}</p><p className="text-[11.5px] tabular-nums text-sec">Also recommended · {formatGbValue(alt.downloadGb)}</p></div>
                                <button type="button" onClick={() => startDl(alt.id)} className="cloak-btn-secondary shrink-0 text-[11.5px]">{alt.downloadedBytes > 0 ? "Continue" : "Download"}</button>
                              </div>
                            ))}
                          </div>
                        )}
                      </div>
                    );
                  })() : !taskmarket && !prompt && !draftFiles.length && (
                    <div className="flex flex-wrap justify-center gap-2 max-w-lg">{starterPromptsFor(state.platform).map((item) => <button key={item.label} type="button" onClick={() => setPrompt(item.prompt)} className="cloak-btn-secondary text-[12px]">{item.label}</button>)}</div>
                  )}
                  {!trioGuideDismissed && !phonePairedName && onOpenPhonePairing && (
                    <div className="w-full max-w-lg rounded-[10px] border border-hairline bg-subtle p-3.5 text-left space-y-2.5">
                      <div className="flex items-start justify-between gap-2"><div className="flex items-center gap-2"><Smartphone aria-hidden="true" className="h-4 w-4 text-info shrink-0" /><span className="text-[13px] font-semibold">Connect Phone &amp; Regents Account</span></div><DismissX onClick={() => setTrioGuideDismissed(true)} /></div>
                      <p className="text-[12px] leading-relaxed text-sec">Pair Regents Mobile to chat with this {deviceNoun(state.platform)}&apos;s local models on the go, hand off threads, and approve actions on your phone.</p>
                      <div className="flex flex-wrap items-center gap-2"><button type="button" onClick={onOpenPhonePairing} className="cloak-btn-primary text-[12px]">Pair Phone…</button><button type="button" onClick={onOpenGeneral} className="cloak-btn-secondary text-[12px]">Link Regents Account…</button></div>
                    </div>
                  )}
                </div>
              ) : (
                <>
                  {hiddenCount > 0 && <div className="flex justify-center"><button type="button" onClick={() => setVisibleLimit((n) => n + WINDOW_STEP)} className="cloak-btn-secondary text-[11.5px]">Show earlier messages ({formatInt(hiddenCount)} hidden)</button></div>}
                  {agentChat ? windowedMessages.map((msg, idx) => { const i = hiddenCount + idx; if (msg.role !== "user") return null; const next = messages[i + 1], reply = next?.role === "assistant" ? next : null, newest = i === lastTask; return <TaskCard key={msg.id} task={msg} reply={reply} running={newest && reply === null && chat.pending?.steps ? chat.pending : null} newest={newest} block={runBlock} busy={busy} onStop={stopTurn} answerTools={reply && <ReadAloudButton reading={readingId === reply.id} onClick={() => handleToggleRead(reply.id, reply.text)} />} onRunAgain={() => { if (hasAgent(msg.route)) void runAgain(msg.route, msg.model, msg.text); }} />; })
                    : windowedMessages.map((msg, idx) => { const i = hiddenCount + idx; return msg.failure ? <FailedReply key={msg.id} msg={msg} failure={msg.failure} retryHint={retryHint} retryModel={retryModel} newest={i === messages.length - 1} busy={busy} onRetry={(f) => void retry(msg.id, f)} onDismiss={() => history.dismiss(chat.id, msg.id)} onShowSent={() => setSentFor(msg.sentRequest?.turnId ?? null)} /> : <ChatMessageCard key={msg.id} msg={msg} index={i} canContinueCloud={continueOptions.length > 0} reading={readingId === msg.id} onTryCloud={tryCloud} onShowSent={setSentFor} onToggleRead={handleToggleRead} onAnnounce={onAnnounce} />; })}
                  {chat.pending && !chat.pending.steps && deferredPendingText !== "" && (
                    <article aria-label="Assistant reply" aria-busy="true" className="me-2 sm:me-6 rounded-[9px] border border-hairline bg-card p-3.5 space-y-2">
                      <div className="flex flex-wrap items-center justify-between gap-2 text-[11.5px]">
                        <span className="min-w-0 truncate font-semibold" title={routeModelLabel(chat.pending.route, chat.pending.model)}>
                          {routeModelLabel(chat.pending.route, chat.pending.model)}
                        </span>
                        {chat.pending.route === "near" && (
                          <span
                            title="Decrypted live from NEAR's enclave. Ed25519 signature check runs once complete."
                            className="inline-flex items-center gap-1 rounded-full bg-warn-bg px-2 py-0.5 text-[11px] font-medium text-warn"
                          >
                            Streaming · E2EE v4 · Unverified until complete
                          </span>
                        )}
                      </div>
                      <AnswerText text={deferredPendingText} />
                    </article>
                  )}
                  {chat.pending && !chat.pending.steps && (
                    <PendingTurnRow
                      key={chat.pending.turnId}
                      pending={chat.pending}
                      cloakStarted={cloakStart?.started ?? null}
                      requireNearSignature={state.firewallSnapshot.nearRequireSignature}
                      onShowSent={() => setSentFor(chat.pending?.turnId ?? null)}
                    />
                  )}
                  {chat.rewording && !chat.rewording.again && <article aria-label="Your message" aria-busy="true" className="ms-4 sm:ms-10 rounded-[9px] border border-strong bg-subtle p-3.5 space-y-2"><div className="text-[11.5px] font-semibold">You</div><Pane title="Original"><MessageText text={chat.rewording.original} /></Pane><RewritingRow started={chat.rewording.started} onCancel={() => cancelRewrite(chat.rewording?.id)} /></article>}
                  {chat.unsent && (
                    <article aria-label="Your message, not sent" className="ms-4 sm:ms-10 rounded-[9px] border border-strong bg-subtle p-3.5 space-y-3">
                      <div className="flex items-center justify-between gap-2 text-[11.5px]"><span className="font-semibold">You</span><div className="flex items-center gap-1.5"><span className="inline-flex items-center gap-1 font-medium text-warn"><PencilLine aria-hidden="true" className="h-3 w-3" />Not sent</span><button type="button" aria-label="Discard" title="Discard" disabled={chat.rewording !== null} onClick={() => history.reword(chat.id, { unsent: null, stop: null })} className="inline-flex h-6 w-6 items-center justify-center rounded-[6px] text-muted cursor-pointer hover:bg-active disabled:cursor-not-allowed disabled:opacity-45"><X aria-hidden="true" className="h-3.5 w-3.5" /></button></div></div>
                      <WordingPanes original={chat.unsent.question.text} rewritten={<textarea dir="auto" aria-label="Rewritten" rows={4} value={chat.unsent.reworded} readOnly={chat.rewording !== null || sending} onChange={(e) => { if (chat.unsent) history.reword(chat.id, { unsent: { ...chat.unsent, reworded: e.target.value } }); }} className="cloak-input w-full resize-y text-[13px] leading-relaxed" />} />
                      {chat.unsent.question.attachments && <AttachmentChips files={chat.unsent.question.attachments} resolveHeld />}
                      {chat.stop?.again && <RewordNotice stop={chat.stop} onDismiss={() => history.reword(chat.id, { stop: null })} />}
                      {chat.rewording?.again ? <RewritingRow started={chat.rewording.started} onCancel={() => cancelRewrite(chat.rewording?.id)} /> : (
                        <div className="flex flex-wrap items-center gap-2">
                          <button type="button" aria-label="Rewrite" title="Rewrite" disabled={rewordingChat !== undefined || !canReword || busy} onClick={() => { if (chat.unsent) void rewordFlow(chat.id, chat.unsent, { again: true, back: null, sends: false }); }} className="cloak-btn-secondary inline-flex items-center justify-center px-2"><PencilLine aria-hidden="true" className="h-3.5 w-3.5" /></button>
                          <button type="button" aria-label="Review cloud request" title="Review cloud request" disabled={busy || reviewBusy} onClick={() => void runReview("unsent")} className="cloak-btn-secondary inline-flex items-center justify-center px-2"><Eye aria-hidden="true" className="h-3.5 w-3.5" /></button>
                          {(rewordLocked || !chat.unsent.reworded.trim()) && <span className="ml-auto text-[12px] text-sec">{rewordLocked ? lockWords : "Reword it to send."}</span>}
                          <div className={`flex items-stretch ${rewordLocked || !chat.unsent.reworded.trim() ? "" : "ml-auto"}`}>
                            <button type="button" disabled={!chat.unsent.reworded.trim() || busy} onClick={() => { if (chat.unsent) sendUnsent({ kind: "reworded", text: chat.unsent.reworded }); }} className={`cloak-btn-primary inline-flex items-center gap-1.5 ${rewordLocked ? "" : "!rounded-r-none"}`}><Send aria-hidden="true" className="h-3.5 w-3.5" />Send</button>
                            {!rewordLocked && <SendOptions blocked={busy} neverReword={neverReword} onSendOriginal={() => sendUnsent({ kind: "original" })} onNeverReword={(on) => void onUpdateRule({ rewriteMode: on ? "off" : "automatic" })} />}
                          </div>
                        </div>
                      )}
                    </article>
                  )}
                  <div ref={endRef} />
                </>
              )}
              </div>
            </div>

            {preview && <AlertBanner tone={preview.secretCount > 0 ? "err" : "warn"} role="status" icon={preview.secretCount > 0 ? <ShieldAlert aria-hidden="true" className="h-4 w-4" /> : <Sparkles aria-hidden="true" className="h-4 w-4" />} title={preview.secretCount > 0 ? `Live Privacy Shield: ${plural(preview.secretCount, "secret", "secrets")} detected (${preview.secretKinds.join(", ")})` : `Live Privacy Shield: ${plural(preview.entityCount, "personal detail", "personal details")} will be masked`} actions={<button type="button" onClick={() => { setPrompt(preview.scrubbed); onAnnounce("Scrubbed prompt in place"); }} className="cloak-btn-secondary inline-flex items-center gap-1 text-[11.5px]"><Eraser aria-hidden="true" className="h-3 w-3" />Apply scrub</button>}><p dir="auto" tabIndex={0} aria-label="Masked text" className="max-h-20 overflow-y-auto whitespace-pre-wrap [overflow-wrap:anywhere] font-mono-cloak rounded-[6px] border border-hairline bg-card px-2.5 py-1.5 text-[11.5px]">{preview.scrubbed}</p></AlertBanner>}
            {modelStop && (
              <SubtlePanel className="flex items-center gap-2 py-2 text-[12.5px]">
                <TriangleAlert aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-warn" />
                <p className="min-w-0 flex-1 truncate" title={modelStopWords(modelStop)}>{modelStopWords(modelStop)}</p>
                <button
                  type="button"
                  onClick={() => { if (modelStop.fix === "download" || isDownloading(modelStop.modelId)) onOpenLocalModels(); else void cloakIpc.downloadGgufModel(modelStop.modelId).catch((e) => fail(e)); }}
                  className="cloak-btn-primary shrink-0"
                >
                  {modelFixTitle(modelStop.fix, isDownloading(modelStop.modelId))}
                </button>
              </SubtlePanel>
            )}
            {chat.stop && !chat.stop.again && <RewordNotice stop={chat.stop} onDismiss={() => history.reword(chat.id, { stop: null })} />}
            {cloakStart && <SubtlePanel className="flex items-center gap-2 py-2 text-[12.5px]"><LoaderCircle aria-hidden="true" className="h-3.5 w-3.5 shrink-0 animate-spin text-sec" /><span role="status" className="font-medium">Starting Cloak…</span><Elapsed since={cloakStart.started} /><button type="button" onClick={() => cloakStart.stop.abort()} className="cloak-btn-secondary ml-auto shrink-0">Stop</button></SubtlePanel>}
            {rewordsElsewhere && <SubtlePanel className="flex items-center gap-2 py-2 text-[12.5px]"><PencilLine aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-sec" /><p className="min-w-0 flex-1">Another chat is rewriting a prompt.</p><button type="button" title="Cancel the other chat's prompt rewrite" onClick={() => cancelRewrite(rewordingChat?.rewording?.id)} className="cloak-btn-secondary shrink-0">Cancel</button></SubtlePanel>}
            {rewordNeed !== null && <AlertBanner tone="warn" role="status" actions={<button type="button" onClick={onOpenLocalModels} className="cloak-btn-primary shrink-0">Local Models…</button>}><p>{rewordNeed}</p></AlertBanner>}
            {error?.chat === chat.id && <p role="alert" className="text-[12.5px] [overflow-wrap:anywhere] text-err">{error.text}</p>}

            <form ref={composerFormRef} onSubmit={(e) => { e.preventDefault(); void (agentChat ? submitTask() : sendTurn(false)); }} className={`cloak-card relative p-3 space-y-2.5 ${dropping ? "!border-info shadow-[0_0_0_1px_var(--status-blue)]" : ""}`}>
              {dropping && <div className="pointer-events-none absolute inset-0 z-10 flex items-center justify-center rounded-[10px]" style={{ background: "color-mix(in srgb, var(--bg-card) 85%, transparent)" }}><span className="inline-flex items-center gap-1.5 rounded-full border border-strong bg-card px-3 py-1 text-[12px] font-medium"><Paperclip aria-hidden="true" className="h-3.5 w-3.5" />Drop files to attach</span></div>}
              <AttachmentChips files={draftFiles.map((f) => ({ ...f, file: f }))} onRemove={(name) => history.updateDraft(chat.id, (d) => ({ ...d, files: d.files.filter((x) => x.name !== name) }))} />
              {stoppedBuiltIn && starting === null && <SubtlePanel className="flex flex-wrap items-center justify-between gap-2 py-2 text-[12px] text-sec"><span><strong>{stoppedBuiltIn.name}</strong> is installed on this PC and stopped. Cloak starts it automatically when you send, or start it now.</span><button type="button" onClick={() => void handleModelChange(`builtin::${stoppedBuiltIn.id}`)} className="cloak-btn-secondary shrink-0 text-[11.5px]">Start model</button></SubtlePanel>}
              {visionBlocked && <AlertBanner tone="warn" role="status" actions={<>{installedVisionBuiltIn && <button type="button" onClick={() => void handleModelChange(`builtin::${installedVisionBuiltIn.id}`)} className="cloak-btn-primary text-[11.5px]">Switch to {installedVisionBuiltIn.name.split(" (")[0]}</button>}<button type="button" onClick={onOpenLocalModels} className="cloak-btn-secondary text-[11.5px]">Models…</button></>}><span><strong>{server ? activeModel : localModelName(activeModel)}</strong> can’t see photos, and Cloak found no text in one you attached. Switch to a Vision model to send it.</span></AlertBanner>}
              {photoTextOnly && <SubtlePanel className="flex flex-wrap items-center justify-between gap-2 py-2 text-[12px] text-muted"><span><strong className="text-ink">{server ? activeModel : localModelName(activeModel)}</strong> gets the text Cloak read in your photos, not the pictures.</span><button type="button" onClick={() => installedVisionBuiltIn ? void handleModelChange(`builtin::${installedVisionBuiltIn.id}`) : onOpenLocalModels()} className="cloak-btn-secondary shrink-0 text-[11.5px]">{installedVisionBuiltIn ? `Use ${installedVisionBuiltIn.name.split(" (")[0]}` : "Models…"}</button></SubtlePanel>}
              {(dictating || transcribing) && <div role="status" className="cloak-tone-ok flex items-center justify-between gap-2 rounded-[7px] px-2.5 py-1.5 text-[12px] text-ok"><span className="font-medium">{dictating ? "Listening offline on this PC…" : "Transcribing locally…"}</span>{dictating && <button type="button" onClick={() => void toggleDictation()} className="cloak-btn-secondary text-[11.5px]">Finish</button>}</div>}
              {draftNotice !== null && <AlertBanner tone="warn" role="status" actions={<DismissX onClick={() => history.updateDraft(chat.id, (d) => ({ ...d, notice: null }))} />}><span>{draftNotice}</span></AlertBanner>}
              {taskmarket && <p dir="auto" role="status" className="text-[12px] text-sec [overflow-wrap:anywhere]">Taskmarket · Project context, memory and Local notes are off. {server && <><bdi>{server}</bdi> may forward requests.</>}</p>}
              <label htmlFor="chat-composer" className="sr-only">{agentChat ? "Task" : "Message prompt"}</label>
              <textarea dir="auto" id="chat-composer" ref={composerRef} rows={3} value={prompt} onChange={(e) => setPrompt(e.target.value)} onKeyDown={(e) => { if ((e.ctrlKey || e.metaKey) && e.key === "Enter") { e.preventDefault(); void (agentChat ? submitTask() : sendTurn(false)); } }} placeholder={agentChat ? "Give the agent a task… (Ctrl+Enter to run)" : server ? "Message the selected server… (Ctrl+Enter to send)" : route === "local" ? "Ask anything locally on this PC… (Ctrl+Enter to send)" : `Message ${DOOR_ROUTE_META[route].label} behind Cloak Privacy Shield… (Ctrl+Enter to send)`} className="cloak-input w-full resize-none" />
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="flex flex-wrap items-center gap-2">
                  {!taskmarket && !chatStarted && state.platform !== "linux" && hasAgent(route) && <button type="button" role="switch" aria-checked={history.agentOn} title="Runs multi-step tasks inside the Sealed VM on this PC, paid the same way as this chat." onClick={() => history.setAgentOn(!history.agentOn)} className={`inline-flex items-center gap-1.5 rounded-full border bg-subtle px-2.5 py-1 text-[11.5px] font-medium text-ink cursor-pointer transition-colors hover:bg-hover ${history.agentOn ? "border-ok-border" : "border-hairline"}`}><span aria-hidden="true" className={`h-1.5 w-1.5 rounded-full ${history.agentOn ? "bg-ok" : "border border-muted"}`} /><Hammer aria-hidden="true" className="h-3.5 w-3.5" />Agent</button>}
                  {agentChat && chatStarted && vmRunning && chat.pending === null && !ranChats.has(chat.id) && <span title={STARTS_FRESH} className="inline-flex items-center gap-1 text-[11.5px] text-muted"><Info aria-hidden="true" className="h-3.5 w-3.5" />Starts fresh<span className="sr-only">. {STARTS_FRESH}</span></span>}
                  {route === "local" && activeChoice?.effort && <EffortMenu effort={state.responseEffort} onChange={(e) => void onUpdateSettings({ responseEffort: e })} />}
                  {route === "local" && <button type="button" onClick={async () => { try { await attachFiles(); } catch (e) { fail(e); } }} title="Attach text, PDF, DOCX, ODT, RTF, photo, audio or video files (or drop them here)." className="inline-flex items-center gap-1.5 rounded-full border border-hairline bg-subtle px-2.5 py-1 text-[11.5px] font-medium text-sec cursor-pointer hover:bg-hover"><Paperclip aria-hidden="true" className="h-3.5 w-3.5" />{attachingRecordings > 0 ? "Transcribing…" : attaching > 0 ? "Reading…" : "Attach"}</button>}
                  <DictationButton dictating={dictating} transcribing={transcribing} disabled={sending} onToggle={() => void toggleDictation()} />
                  {canUseNotes && !agentChat && <button type="button" aria-pressed={useRag} onClick={() => history.setIncludeNotes((v) => !v)} title="Add matching passages from your Library folders. They are included in the request." className={`inline-flex items-center gap-1.5 rounded-full border px-2.5 py-1 text-[11.5px] font-medium cursor-pointer transition-colors ${useRag ? "bg-ok-bg border-ok-border text-ok" : "bg-subtle border-hairline text-sec"}`}><BookOpen aria-hidden="true" className="h-3.5 w-3.5" /><span>Local notes ({formatInt(ragFolders.length)})</span></button>}
                  {!agentChat && torRule !== null && <PrivacyToggle label="Tor" on={torOn} busy={torOn && phase3Status?.torState === "bootstrapping"} tip={torTip} icon={<Waypoints aria-hidden="true" className="h-3.5 w-3.5" />} onToggle={() => void onUpdateRule({ [torRule]: !torOn })} />}
                  {route === "zkapi" && <PrivacyToggle label="Cover Traffic" on tip="Cover Traffic is always on for zkAPI. Bounded background pages over Tor; cannot prove anonymity." icon={<AudioWaveform aria-hidden="true" className="h-3.5 w-3.5" />} />}
                  {showParanoidPill && paranoidStatus && (
                    <button
                      type="button"
                      aria-expanded={paranoidDetailsOpen}
                      onClick={() => setParanoidDetailsOpen((v) => !v)}
                      className="inline-flex items-center gap-1 rounded-full border border-hairline bg-subtle px-2.5 py-1 text-[11px] font-medium text-sec cursor-pointer hover:bg-hover"
                    >
                      <Shield aria-hidden="true" className="h-3 w-3" />
                      {paranoidStatus.pillLabel}
                    </button>
                  )}
                  {state.paranoidModeEnabled && route === "local" && !state.offlineSessionEnforced && <button type="button" disabled={!prompt.trim()} onClick={() => { setConsultDraft(prompt); buildConsultationPreview(prompt); }} className="inline-flex items-center gap-1 rounded-full border border-hairline bg-subtle px-2.5 py-1 text-[11px] font-medium text-ink cursor-pointer hover:bg-hover disabled:opacity-45 disabled:cursor-not-allowed"><Lock aria-hidden="true" className="h-3 w-3" />Consult Remote (Abstract)</button>}
                </div>
                <div className="flex flex-wrap items-center gap-2">
                  {(agentChat || unavailable) && runBlock !== null && cloakStart === null && (
                    <span className="text-[12px] text-sec">{runBlock}</span>
                  )}
                  {!agentChat && chat.unsent !== null && <span className="text-[12px] text-sec">Send or discard the message above.</span>}
                  {!agentChat && route !== "local" && !rewordsHere && prompt.trim() !== "" && <button type="button" aria-label="Review cloud request" title="Review cloud request" disabled={busy || reviewBusy} onClick={() => void runReview("box")} className="cloak-btn-secondary inline-flex items-center justify-center px-2"><Eye aria-hidden="true" className="h-3.5 w-3.5" /></button>}
                  {!agentChat && !stoppable && hasCloudSecrets && <button type="button" disabled={busy || boxHeld} onClick={() => sendTurn(true)} className="cloak-btn-primary inline-flex items-center gap-1.5"><Eraser aria-hidden="true" className="h-3.5 w-3.5" />Scrub &amp; Send</button>}
                  {stoppable ? <button type="button" title="Stop (Ctrl+.)" onClick={stopTurn} className="cloak-btn-primary inline-flex items-center gap-1.5"><CircleStop aria-hidden="true" className="h-3.5 w-3.5" />Stop</button>
                    : agentChat ? <button type="submit" disabled={busy || runBlock !== null || !prompt.trim()} className="cloak-btn-primary inline-flex items-center gap-1.5"><Send aria-hidden="true" className="h-3.5 w-3.5" />Run</button>
                    : <button type="submit" disabled={busy || boxHeld || attaching > 0 || visionBlocked || (!prompt.trim() && draftFiles.length === 0)} className={`${hasCloudSecrets ? "cloak-btn-secondary" : "cloak-btn-primary"} inline-flex items-center gap-1.5`}>{rewordsHere && reviewsRewrites ? <PencilLine aria-hidden="true" className="h-3.5 w-3.5" /> : <Send aria-hidden="true" className="h-3.5 w-3.5" />}{sending ? "Sending…" : rewordsHere && reviewsRewrites ? "Rewrite" : hasCloudSecrets ? "Test Block" : "Send"}</button>}
                </div>
              </div>
              {showParanoidPill && paranoidDetailsOpen && paranoidStatus && (
                <SubtlePanel className="py-2 text-[11.5px] space-y-1.5">
                  <div className="flex items-center justify-between gap-2">
                    <span className="font-semibold text-ink">Paranoid Mode</span>
                    <button
                      type="button"
                      role="switch"
                      aria-checked={Boolean(state.paranoidModeEnabled)}
                      onClick={() => void (onToggleParanoidMode ? onToggleParanoidMode(!state.paranoidModeEnabled) : cloakIpc.setParanoidMode(!state.paranoidModeEnabled).then(onStateUpdated))}
                      className={`rounded-full border px-2.5 py-0.5 text-[11px] font-semibold cursor-pointer ${state.paranoidModeEnabled ? "bg-ok-bg border-ok-border text-ok" : "bg-card border-strong text-sec"}`}
                    >
                      {state.paranoidModeEnabled ? "On · Locked" : "Off"}
                    </button>
                  </div>
                  <p><strong>Selected:</strong> {paranoidStatus.selectedPosture} · <strong>Live:</strong> {paranoidStatus.liveReadiness}</p>
                  {paranoidStatus.missingPrerequisite && <p className="text-warn">{paranoidStatus.missingPrerequisite}</p>}
                  <p className="text-muted">{paranoidStatus.externalCloudAgentCaveat}</p>
                </SubtlePanel>
              )}
            </form>
          </div>

          <aside aria-label={server ? "Chat destination" : "Active privacy guarantees"} className="cloak-card flex min-w-0 flex-col justify-between p-4 space-y-4 self-start">
            <div className="min-w-0 space-y-3">
              <div className="flex items-center justify-between gap-2"><h2 className="text-[13px] font-semibold tracking-tight">{server ? "Chat destination" : "Active Guarantees"}</h2>{server ? <TriangleAlert aria-hidden="true" className="h-3.5 w-3.5 text-warn" /> : <Lock aria-hidden="true" className="h-3.5 w-3.5 text-ok" />}</div>
              <ul className="space-y-2.5">{guarantees.map((item) => <li key={item.label} className="cloak-subtle min-w-0 p-2.5 space-y-0.5"><div className="flex items-center gap-1.5 text-[11px] font-medium text-muted">{server && !item.ok ? <TriangleAlert aria-hidden="true" className="h-3 w-3 shrink-0 text-warn" /> : <CheckCircle2 aria-hidden="true" className={`h-3 w-3 shrink-0 ${item.ok ? "text-ok" : "text-warn"}`} />}<span>{item.label}</span></div><p className="text-[12px] font-medium pl-4.5 [overflow-wrap:anywhere]"><bdi>{item.value}</bdi></p></li>)}</ul>
            </div>
            {isLocalProfile ? <SubtlePanel className="p-2.5 space-y-2 text-[11.5px]"><p className="text-sec">Cloud routes are locked off by <strong>Local PC only</strong>.</p><button type="button" onClick={onOpenGeneral} className="cloak-btn-secondary w-full">Change in Settings</button></SubtlePanel>
              : !cloakRunning && <SubtlePanel className="p-2.5 space-y-2 text-[11.5px]"><p className="min-h-16 leading-snug text-sec">{cloudStop ? waitingWords(cloudStop.part, cloudStop.stop) : "Cloak isn't running. It starts when you send over Tor."}</p>{cloudStop?.stop.startAgain ? <button type="button" disabled={startingAgain} onClick={() => { setStartingAgain(true); void onStartAgain(cloudStop.part).finally(() => setStartingAgain(false)); }} className="cloak-btn-secondary inline-flex w-full items-center justify-center gap-1.5"><Play aria-hidden="true" className="h-3 w-3" />{startingAgain ? "Starting…" : "Start Again"}</button> : <button type="button" onClick={() => onOpenPrivateCloud()} className="cloak-btn-secondary w-full">Open Cloud AI</button>}</SubtlePanel>}
          </aside>
        </div>
      </div>

      <ConfirmModal open={deleting !== null} title="Delete chat?" body="It's removed from this PC and can't be brought back." confirmLabel="Delete" danger onClose={() => setDeleting(null)} onConfirm={() => void deleteChat()} />
      <Modal open={switching !== null} title={`Switch provider to ${switchTo}?`} onClose={closeSwitch}>
        <p className="text-[13px] text-sec">This thread has {switching ? plural(switching.turns, "earlier message", "earlier messages") : ""} from {switchFrom}. Sending here shares the full conversation context with {switchTo}, or you can start a new thread on {switchTo} with only this message.</p>
        <div className="mt-4 flex flex-wrap justify-end gap-2"><button type="button" className="cloak-btn-secondary" onClick={closeSwitch}>Cancel</button><button type="button" className="cloak-btn-secondary" onClick={() => { const h = switching; setSwitching(null); h?.go(chat.id, false); }}>Send All Thread Context</button><button type="button" data-autofocus className="cloak-btn-primary" onClick={() => { const h = switching; setSwitching(null); if (!h) return; const opened = history.newChat(chat.source); if (opened !== null) { history.setAgentOn(false); setPickedRoute(h.to); h.go(opened, true); } }}>Start New Thread</button></div>
      </Modal>
      <Modal open={suggesting && state.securityProfile === "privateCloud"} title="Suggestions" onClose={() => setSuggesting(false)} maxWidth="max-w-xl">
        <div className="space-y-1.5">{PRESETS.map(({ preset, label, Icon }) => { const s = suggestions?.find((x) => x.preset === preset), line = !s ? "Checking…" : s.ready ? (s.route === "venice" ? SUGGESTED_VENICE[state.venicePays] : SUGGESTED_PROVIDER[s.route]) : `Add funds or a NEAR API key to use ${label.toLowerCase()} cloud routing.`; return <button key={preset} type="button" disabled={!s} onClick={() => { if (!s) return; setSuggesting(false); history.setAgentOn(false); chooseRoute(s.route); cloakIpc.updateSettings({ smartPrivatePreset: s.preset }).catch((e: unknown) => fail(e)); }} className="flex w-full items-center gap-3 rounded-[10px] border border-hairline bg-card px-3 py-2.5 text-left cursor-pointer transition-colors hover:bg-hover disabled:cursor-default disabled:hover:bg-card"><span className="inline-flex h-8 w-8 shrink-0 items-center justify-center rounded-[8px] bg-hover text-sec"><Icon aria-hidden="true" className="h-4 w-4" /></span><span className="min-w-0 flex-1"><span className="block text-[13px] font-medium">{label}</span><span className="block min-h-[18px] truncate text-[12px] leading-snug text-sec" title={line}>{line}</span></span></button>; })}</div>
      </Modal>
      <ReviewDialog review={review && review.chatId === chat.id ? review.ready : null} stale={review?.stale ?? false} busy={reviewBusy} privateTermsRaw={[state.privateWords, state.projectProfiles.find((p) => p.id === state.activeProjectId)?.privateTerms ?? ""].join("\n")} spendPolicy={state.spendPolicy} spendSnapshot={state.spendSnapshot} onRefresh={() => review && review.chatId === chat.id && void runReview(review.of)} onApplyEditedQuestion={(txt) => { if (review?.of === "box") { setPrompt(txt); void runReview("box", undefined, txt); } }} onSend={() => review && review.chatId === chat.id && void runReview(review.of, review.ready.fingerprint)} onClose={() => setReview(null)} />
      <ParanoidConsultationModal
        open={consultOpen}
        draftText={consultDraft}
        preview={consultPreview}
        platform={state.platform}
        onEditDraft={(nextText) => { setConsultDraft(nextText); buildConsultationPreview(nextText); }}
        onRemoveFact={removeConsultationFact}
        onCopyScrubbed={(txt) => { void navigator.clipboard?.writeText(txt).catch(() => {}); onAnnounce("Copied scrubbed abstract question"); }}
        onClose={() => setConsultOpen(false)}
      />
      <ContinueDialog source={continuing} options={continueOptions} nearKey={Boolean(credentialsStatus?.hasNearKey)} onAddNearKey={() => { setContinuing(null); onOpenPrivateCloud(); }} onContinue={continueInCloud} onClose={() => setContinuing(null)} />
      <SentDialog
        key={sentFor}
        request={sentShown}
        signature={sentReply?.nearSignature}
        attestationSummary={sentReply?.attestationSummary}
        surplusReceipt={sentReply?.surplusReceipt}
        phalaReceipt={sentReply?.phalaReceipt}
        phalaProof={sentReply?.phalaProof}
        restoredCount={sentReply?.restoredCount}
        waiting={sentReply === undefined}
        onClose={() => setSentFor(null)}
      />
      {modal === "projects" && <Suspense fallback={null}><ProjectsModal open state={state} ragFolders={ragFolders} onStateUpdated={onStateUpdated} onAnnounce={onAnnounce} onClose={() => setModal(null)} /></Suspense>}
      {modal === "quickstart" && <Suspense fallback={null}><CodingAgentQuickstartModal open state={state} onStateUpdated={onStateUpdated} onOpenConnectedApps={onOpenConnectedApps} onOpenLiveTraffic={onOpenLiveTraffic} onAnnounce={onAnnounce} onClose={() => setModal(null)} /></Suspense>}
    </div>
  );
}
