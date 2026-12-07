import { useCallback, useEffect, useEffectEvent, useMemo, useRef, useState, type ReactNode } from "react";
import { getCurrentWebview, type DragDropEvent } from "@tauri-apps/api/webview";
import {
  AudioWaveform,
  BookOpen,
  Brain,
  CheckCircle2,
  ChevronDown,
  CircleStop,
  Cloud,
  CodeXml,
  Cpu,
  Download,
  Eraser,
  Eye,
  Gauge,
  GitBranch,
  Hammer,
  Hash,
  Info,
  LoaderCircle,
  Lock,
  Mic,
  Paperclip,
  PencilLine,
  Play,
  Send,
  ShieldAlert,
  ShieldCheck,
  Sparkles,
  Square,
  Trash2,
  TriangleAlert,
  Undo2,
  Volume2,
  Waypoints,
  X,
  Zap,
} from "lucide-react";
import {
  DOOR_ROUTE_META,
  RESPONSE_EFFORT_META,
  SECURITY_PROFILE_META,
  enforcesPromptRewriting,
  firstStop,
  formatMicroUsd,
  modelFixTitle,
  routeAllowedInProfile,
  routeRewords,
  type AgentStep,
  type AppStateSnapshot,
  type ChatAttachment,
  type ChatHistoryMessage,
  type ChatTurnFailure,
  type ChatTurnRequest,
  type ChatTurnResponse,
  type ChatTurnReview,
  type DiscoveredLocalServerDto,
  type DoorRoute,
  type FirewallRulePatch,
  type GgufModelStatusDto,
  type ManagedLlamaStatusDto,
  type ModelStop,
  type Phase3RuntimeStatusDto,
  type ProviderCredentialsStatusDto,
  type RagFolderDto,
  type ResponseEffort,
  type RewordOutcomeDto,
  type RewordingModelDto,
  type ScrubPreviewResult,
  type SmartPrivatePreset,
  type SmartPrivateSuggestionDto,
  type StopPart,
  type Stop,
  type TokenCounts,
  type TurnWording,
  type VenicePays,
} from "../types/cloak";
import { cloakIpc, isRecording, isTauriRuntime, pickAttachmentFiles, plural } from "../lib/ipc";
import {
  deviceNoun,
  sampleLocalPath,
  sealedVmIsolationDetail,
  sealedVmName,
  sealedVmPaymentDiskLabel,
  secretBackingName,
  type CloakPlatform,
} from "../lib/platform";
import { readAloud, stopReading, toggleReading, useReading } from "../lib/readAloud";
import { useDictation } from "../lib/voiceCapture";
import { extractNearTraceTurns } from "../components/NearTracesModal";
import { ProjectsModal } from "../components/ProjectsModal";
import {
  CodingAgentQuickstartButton,
  CodingAgentQuickstartModal,
} from "../components/CodingAgentQuickstartModal";
import {
  BOUNDLESS_DEFAULT_MODEL,
  NEAR_CATALOG,
  NEAR_DEFAULT_MODEL,
  SURPLUS_CATALOG,
  SURPLUS_DEFAULT_MODEL,
  boundlessRows,
  localModelName,
  nearRows,
  parseBoundlessModels,
  parseNearModels,
  parseSurplusModels,
  parseVeniceModels,
  parseZkapiModels,
  surplusRows,
  veniceDefault,
  veniceRows,
  zkapiDefault,
  zkapiRows,
  type BoundlessModel,
  type CloudRoute,
  type ModelRow,
  type NearModel,
  type SurplusModel,
  type VeniceModel,
  type ZkapiModel,
} from "../lib/models";
import {
  chatTitle,
  heldAttachment,
  holdAttachment,
  isEmptyChat,
  type ChatFailure,
  type ChatHistory,
  type ChatLink,
  type ChatMessage,
  type ChatResend,
  type RewordStop,
  type UnsentTurn,
} from "../lib/chatHistory";
import { AttachmentChip, photoForLocalModel } from "../components/ChatAttachments";
import { AnswerText } from "../components/AnswerText";
import { CloakTileLogo } from "../components/BrandMark";
import { ChatList } from "../components/ChatList";
import {
  ContinueDialog,
  Elapsed,
  PendingTurnRow,
  ReviewDialog,
  SentButton,
  SentDialog,
  SignatureLine,
  SurplusReceiptLine,
  signatureBorder,
  type ContinueOption,
  type ContinueSource,
} from "../components/ChatTurnDetails";
import { Modal, StatusPill } from "../components/Controls";
import { TaskCard, taskEndTitle } from "../components/TaskCard";
import { MessageText, Pane, WordingPanes } from "../components/WordingPanes";

interface ChatViewProps {
  history: ChatHistory;
  state: AppStateSnapshot;
  localServers: DiscoveredLocalServerDto[];
  ragFolders: RagFolderDto[];
  credentialsStatus: ProviderCredentialsStatusDto | null;
  phase3Status: Phase3RuntimeStatusDto | null;
  onRefreshState: () => Promise<void>;
  onStateUpdated: (next: AppStateSnapshot) => void;
  onRefreshLocalServers: () => Promise<DiscoveredLocalServerDto[]>;
  onUpdateRule: (patch: FirewallRulePatch) => Promise<void>;
  onSetResponseEffort: (effort: ResponseEffort) => Promise<void>;
  onOpenGeneral: () => void;
  onOpenConnectedApps: () => void;
  onOpenLiveTraffic: () => void;
  onOpenLocalModels: () => void;
  onOpenPrivateCloud: () => void;
  onStartAgain: (part: StopPart) => Promise<void>;
  /** Starts Tor, then the Sealed VM, whichever is not running; `stop` ends the start and stops what it started. */
  onStartCloak: (stop: AbortSignal) => Promise<void>;
  onAnnounce: (msg: string) => void;
  openRequest: ChatOpenRequest | null;
  onOpenRequestHandled: () => void;
}

/** A new chat to open: a keyboard shortcut's, on a provider or `null` for New Chat, or the Quick Bar's, with its text. */
export type ChatOpenRequest = { kind: "new"; route: DoorRoute | null } | { kind: "compose"; text: string };

/** Shown when files are dropped on a cloud chat, which never takes them (`ChatView.swift:2583`). */
const CLOUD_DROP_NOTICE =
  "Attachments stay on this PC. Drop files in a Local AI chat, or paste a reviewed text excerpt here.";

/** A stop in Chat's words, as the Mac's waiting row says it for "send" (`ChatView.swift:4446`). */
function waitingWords(part: StopPart, { title, remedy, startAgain }: Stop): string {
  return startAgain && part === "vm" ? `${title} Start Cloak again to send.` : `${title} ${remedy}`;
}

/** A local model's stop in Chat's words, as the Mac's waiting row says one with a fix (`ChatView.swift:4494`). */
function modelStopWords({ title, fix }: ModelStop): string {
  return fix === "repair" ? `${title} Repair it to ask.` : `${title} Download it to ask.`;
}

/** The tip on a provider that Allowed connections turns off. */
const ROUTE_OFF = "Off under Allowed connections in General.";
/** A message sent with files and no words asks for this, as on the Mac. */
const ATTACHMENTS_ONLY_PROMPT = "Summarize the attached local files.";
/** A message sent with no words, and only photos with no text in them, asks for this (`Chat.swift:1489`). */
const IMAGES_ONLY_PROMPT = "Describe what you see in the attached image.";
/** A message sent with no words, and only recordings, asks for this (`Chat.swift:1505`). */
const RECORDINGS_ONLY_PROMPT = "Summarize the attached transcript and list key takeaways.";

function localModelSupportsVision(
  modelName: string,
  builtIns: GgufModelStatusDto[],
  managed: ManagedLlamaStatusDto | null,
): boolean {
  const builtIn = builtIns.find((m) => m.name === modelName || m.id === modelName);
  if (builtIn) return builtIn.hasVisionMmproj;
  if (managed?.running && managed.modelName === modelName) return managed.hasVisionMmproj;
  const lower = modelName.toLowerCase();
  return (
    lower.includes("vision") ||
    lower.includes("-vl") ||
    lower.includes("vl:") ||
    lower.includes("llava") ||
    lower.includes("gemma-3") ||
    lower.includes("gemma3") ||
    lower.includes("qwen3.5") ||
    lower.includes("qwen3.8") ||
    lower.includes("inkling")
  );
}

/** Each cloud provider's models as it last listed them; `null` until a list reads. */
interface ModelLists {
  near: NearModel[] | null;
  venice: VeniceModel[] | null;
  surplus: SurplusModel[] | null;
  tempo: BoundlessModel[] | null;
  zkapi: ZkapiModel[] | null;
}

const MODEL_PARSERS: { [R in CloudRoute]: (raw: unknown) => NonNullable<ModelLists[R]> } = {
  near: parseNearModels,
  venice: parseVeniceModels,
  surplus: parseSurplusModels,
  tempo: parseBoundlessModels,
  zkapi: parseZkapiModels,
};

function starterPromptsFor(platform: CloakPlatform) {
  return [
    {
      label: "Ask local notes",
      prompt: `Summarize how ${secretBackingName(platform)} and .cloakvault backups protect keys in my local notes.`,
    },
    {
      label: "Test Privacy Shield secret block",
      prompt: "Check why this deploy failed with key sk-proj-test99887766554433221100 and email dev@acme-labs.example",
    },
    {
      label: "Test path & wallet masking",
      prompt: `Review ${sampleLocalPath(platform)} for 0x71C7656EC7ab88b098defB751B7401B5f6d8976F before shipping.`,
    },
  ];
}

/** Venice, Surplus, and Boundless are the token-inference providers a started chat can switch between in place. */
function switchesInPlace(from: DoorRoute, to: DoorRoute): boolean {
  const tokenRoute = (r: DoorRoute) => r === "venice" || r === "surplus" || r === "tempo";
  return from !== to && tokenRoute(from) && tokenRoute(to);
}

/** zkAPI, Boundless, and Venice chats have the agent, its model requests paid as theirs are (`Chat.Kind.hasAgent`). */
function hasAgent(route: DoorRoute): route is "zkapi" | "tempo" | "venice" {
  return route === "zkapi" || route === "tempo" || route === "venice";
}

/** The Smart Private Cloud presets in the Mac's order under Suggestions (`ChatView.swift:3648`). */
const PRESETS: ReadonlyArray<{ preset: SmartPrivatePreset; label: string; Icon: typeof Zap }> = [
  { preset: "coding", label: "Coding", Icon: CodeXml },
  { preset: "reasoning", label: "Reasoning", Icon: Brain },
  { preset: "fast", label: "Quick", Icon: Zap },
];

/** A suggested provider and what it gives, as the Mac's suggestions name it (`SmartPrivateRouter.swift:62`). */
const SUGGESTED_PROVIDER: Record<Exclude<CloudRoute, "venice">, string> = {
  near: "NEAR TEE · Hardware-attested TEE",
  surplus: "Surplus · Discounted ZDR · Base USDC",
  tempo: "Boundless · Local rewrite · Tempo USDC.e",
  zkapi: "zkAPI · Unlinkable ZK proofs · Tor",
};

/** Venice as a suggestion, by how a new Venice chat is paid (`ChatView.swift:3615`). */
const SUGGESTED_VENICE: Record<VenicePays, string> = {
  wallet: "Venice · Zero-retention · Base USDC",
  key: "Venice · Zero-retention · Venice API key",
};

/** A turn ready to send: the question shown in the chat and its request. */
interface DraftTurn {
  question: ChatMessage;
  resend: ChatResend;
}

/** What the box held at the press, to go back in it if its message is not sent (`Chat.swift:1479` `restoreDraft`). */
type BoxBack = NonNullable<RewordStop["back"]>;

/** The message box read at the press: the prompt, the text as it goes, its files, and what goes back in the box. */
interface BoxDraft {
  prompt: string;
  text: string;
  files: ChatAttachment[];
  allowScrubAndSend: boolean;
  back: BoxBack;
}

/** Why a send can't go: Cloak can't start, or its start failed; null once Stop ended the start. */
type CloakStop = { stop: string | null };

type ReadyReview = Extract<ChatTurnReview, { state: "ready" }>;

/** What a review is of: the message box, or the message reworded and waiting for Send. */
type ReviewOf = "box" | "unsent";

interface ModelChoice {
  key: string;
  label: string;
  detail: string;
  model: string;
  /** The loopback server a Local AI model runs on. */
  serverBaseUrl?: string;
  /** The id of one of Cloak's built-in models. */
  builtInId?: string;
  /** The model reads a response effort. */
  effort?: boolean;
}

function cloudChoices(route: CloudRoute, rows: ModelRow[]): ModelChoice[] {
  return rows.map((r) => ({ key: `${route}::${r.id}`, label: r.name, detail: r.detail, model: r.id }));
}

/** What the model list shows: its rows, NEAR's red models, a line above them and a line below. */
interface ModelPicker {
  rows: ModelChoice[];
  red: ModelChoice[];
  status: string | null;
  note: string | null;
}

/**
 * What a local model gets of `files`: the text of each, a photo's text included, and the
 * pictures only when it can see them, as on the Mac (`Chat.swift:2381`,
 * `LocalContext.swift:1550`). A photo with no text goes only to a model that can see it.
 */
function filesForModel(files: ChatAttachment[], withImages: boolean): ChatAttachment[] {
  return files.flatMap((file) => {
    if (withImages || file.kind !== "image") return [file];
    return file.text ? [{ ...file, imageDataBase64: null, imageMimeType: null }] : [];
  });
}

/** The files sent with `msg` whose text Cloak still holds, as the model gets them. */
function heldFiles(msg: ChatMessage, withImages: boolean): ChatAttachment[] {
  const held = (msg.attachments ?? []).flatMap((file) => {
    const kept = heldAttachment(file.id);
    return kept ? [kept] : [];
  });
  return filesForModel(held, withImages);
}

/**
 * Answered exchanges the model sees again, with the files sent in them while
 * Cloak still holds their text. Earlier photos go only to a model that can see
 * them, and their text to any, as on the Mac (`Chat.swift:2381`). Blocked,
 * failed or unanswered prompts stay out.
 */
function earlierMessages(messages: ChatMessage[], withImages: boolean): ChatHistoryMessage[] {
  return messages.flatMap((msg, i): ChatHistoryMessage[] => {
    const reply = messages[i + 1];
    return msg.role === "user" && reply?.role === "assistant" && !reply.blocked && !reply.failure
      ? [
          { role: "user", content: msg.text, reworded: msg.reworded ?? null, attachments: heldFiles(msg, withImages) },
          { role: "assistant", content: reply.text, reworded: null, attachments: [] },
        ]
      : [];
  });
}

/** What the provider counted for a reply, in its title's tip, as "1,204 tokens in, 356 out" (`ChatView.swift:2205`). */
function TokenMark({ tokens }: { tokens: TokenCounts }) {
  const words = `${tokens.input.toLocaleString()} ${tokens.input === 1 ? "token" : "tokens"} in, ${tokens.output.toLocaleString()} out`;
  return (
    <span
      role="img"
      aria-label={`Tokens: ${words}`}
      title={words}
      className="inline-flex h-6 w-6 shrink-0 items-center justify-center"
      style={{ color: "var(--text-muted)" }}
    >
      <Hash aria-hidden="true" className="h-3.5 w-3.5" />
    </span>
  );
}

function retryLabel(route: DoorRoute, failure: ChatTurnFailure): string {
  if (route === "local") return "Ask Again";
  return failure === "mayHaveSent" ? "Send Again" : "Retry";
}

function sentLine(route: DoorRoute, failure: ChatTurnFailure): string {
  if (route === "local") return "Nothing left this PC.";
  if (failure === "notSent") return "Nothing was sent.";
  return `Your message may have reached ${DOOR_ROUTE_META[route].label}. Sending again may be charged twice.`;
}

/** A turn that ended without an answer, or that the person stopped. It is never saved and never sent back to the model. */
function FailedReply({
  msg,
  failure,
  newest,
  busy,
  onRetry,
  onDismiss,
  onShowSent,
}: {
  msg: ChatMessage;
  failure: ChatFailure;
  newest: boolean;
  busy: boolean;
  onRetry: (failure: ChatFailure) => void;
  onDismiss: () => void;
  onShowSent: () => void;
}) {
  const charged = msg.route !== "local" && failure.kind === "mayHaveSent";
  return (
    <article
      aria-label={failure.stopped ? "Stopped request" : "Failed request"}
      className="mr-6 rounded-[9px] p-3.5 space-y-2"
      style={{
        background: "var(--status-amber-bg)",
        border: msg.nearSignature ? signatureBorder(msg.nearSignature) : "1px solid var(--status-amber-border)",
      }}
    >
      <div className="flex flex-wrap items-center justify-between gap-2 text-[11.5px]">
        <span className="font-semibold">
          {DOOR_ROUTE_META[msg.route].label} · {msg.model}
        </span>
        <div className="flex items-center gap-1.5">
          {msg.sentRequest && <SentButton onClick={onShowSent} />}
          <StatusPill
            tone={msg.neuralPiiBlocked ? "red" : "amber"}
            icon={<TriangleAlert aria-hidden="true" className="h-3 w-3" />}
          >
            {msg.neuralPiiBlocked
              ? "Firewall · Unavailable"
              : failure.stopped
                ? "Stopped"
                : "Not answered"}
          </StatusPill>
        </div>
      </div>
      {msg.text !== "" && <AnswerText text={msg.text} />}
      {msg.nearSignature && <SignatureLine signature={msg.nearSignature} />}
      <p className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
        {sentLine(msg.route, failure.kind)}
      </p>
      <div className="flex flex-wrap gap-2">
        {/* Only the newest failure can be asked again, so its answer lands right after its question. */}
        {newest && msg.neuralPiiBlocked && (
          <button
            type="button"
            className="cloak-btn-primary"
            disabled={busy}
            title="Send this single turn with regex and Private words masking only."
            onClick={() =>
              onRetry({
                ...failure,
                resend: { ...failure.resend, allowDegradedNeural: true },
              })
            }
          >
            Send Regex-Only
          </button>
        )}
        {newest && (
          <button
            type="button"
            className={msg.neuralPiiBlocked ? "cloak-btn-secondary" : "cloak-btn-primary"}
            disabled={busy}
            title={
              charged
                ? "The last request may already have reached the provider. Sending again can incur another charge."
                : undefined
            }
            onClick={() => onRetry(failure)}
          >
            {retryLabel(msg.route, failure.kind)}
          </button>
        )}
        <button type="button" className="cloak-btn-secondary" onClick={onDismiss}>
          Dismiss
        </button>
      </div>
    </article>
  );
}

function ReadAloudButton({ reading, onClick }: { reading: boolean; onClick: () => void }) {
  const label = reading ? "Stop reading" : "Read aloud";
  const Icon = reading ? CircleStop : Volume2;
  return (
    <button
      type="button"
      aria-label={label}
      title={label}
      onClick={onClick}
      className="inline-flex h-6 w-6 shrink-0 items-center justify-center rounded-[6px] cursor-pointer transition-colors duration-150 hover:bg-[var(--bg-active)]"
      style={{ color: reading ? "var(--status-blue)" : "var(--text-muted)" }}
    >
      <Icon aria-hidden="true" className="h-3.5 w-3.5" />
    </button>
  );
}

/**
 * A round switch under the message box, green while on, as the Mac's
 * `CompactPrivacyToggleButton` (`MenuPanel.swift:1103`). Without `onToggle` it
 * only shows a setting that cannot be changed here.
 */
function PrivacyToggle({
  label,
  on,
  busy = false,
  tip,
  icon,
  onToggle,
}: {
  label: string;
  on: boolean;
  busy?: boolean;
  tip: string;
  icon: ReactNode;
  onToggle?: () => void;
}) {
  return (
    <button
      type="button"
      aria-label={`${label}: ${on ? "on" : "off"}`}
      aria-disabled={onToggle ? undefined : true}
      title={tip}
      onClick={onToggle}
      className={`inline-flex h-[26px] w-[26px] shrink-0 items-center justify-center rounded-full transition-colors duration-150 ${onToggle ? "cursor-pointer" : "cursor-default"}`}
      style={
        on
          ? {
              background: "var(--status-green-bg)",
              border: "1px solid var(--status-green-border)",
              color: "var(--status-green)",
            }
          : {
              background: "var(--bg-card-subtle)",
              border: "1px solid var(--border-hairline)",
              color: "var(--text-secondary)",
            }
      }
    >
      {busy ? <LoaderCircle aria-hidden="true" className="h-3.5 w-3.5 animate-spin" /> : icon}
    </button>
  );
}

/** The tip on "Starts fresh" (`ChatView.swift:2603`). */
const STARTS_FRESH = "The agent won't remember the earlier tasks here.";

/** The Mac's Agent switch under an empty zkAPI or Boundless chat's box (`ChatView.swift:3224`): on, its first message is a task. */
function AgentSwitch({ on, onToggle }: { on: boolean; onToggle: () => void }) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={on}
      title="Runs multi-step tasks inside the Sealed VM on this PC, paid the same way as this chat."
      onClick={onToggle}
      className="inline-flex items-center gap-1.5 rounded-full px-2.5 py-1 text-[11.5px] font-medium cursor-pointer transition-colors duration-150 hover:bg-[var(--bg-hover)]"
      style={{
        background: "var(--bg-card-subtle)",
        border: on ? "1px solid var(--status-green-border)" : "1px solid var(--border-hairline)",
        color: "var(--text-primary)",
      }}
    >
      <span
        aria-hidden="true"
        className="h-1.5 w-1.5 rounded-full"
        style={on ? { background: "var(--status-green)" } : { border: "1px solid var(--text-muted)" }}
      />
      <Hammer aria-hidden="true" className="h-3.5 w-3.5" />
      Agent
    </button>
  );
}

/** The Mac's symbols for each response effort (`LocalLlama.swift:82`). */
const EFFORT_ICONS: Record<ResponseEffort, typeof Zap> = { low: Zap, medium: Gauge, high: Brain };

/** The Mac's Response effort menu (`ChatView.swift:2822`), for a local model that reads one. */
function EffortMenu({ effort, onChange }: { effort: ResponseEffort; onChange: (effort: ResponseEffort) => void }) {
  const { detail } = RESPONSE_EFFORT_META[effort];
  const Icon = EFFORT_ICONS[effort];
  return (
    <span className="relative inline-flex items-center">
      <Icon
        aria-hidden="true"
        className="pointer-events-none absolute left-2.5 h-3.5 w-3.5"
        style={{ color: "var(--text-secondary)" }}
      />
      <select
        aria-label="Response effort"
        title={`Response effort: ${detail}`}
        value={effort}
        onChange={(e) => onChange(e.target.value as ResponseEffort)}
        className="appearance-none rounded-full py-1 pl-7 pr-2.5 text-[11.5px] font-medium cursor-pointer transition-colors duration-150 hover:bg-[var(--bg-hover)]"
        style={{
          background: "var(--bg-card-subtle)",
          border: "1px solid var(--border-hairline)",
          color: "var(--text-secondary)",
        }}
      >
        {(Object.keys(RESPONSE_EFFORT_META) as ResponseEffort[]).map((value) => (
          <option key={value} value={value}>
            {RESPONSE_EFFORT_META[value].title}
          </option>
        ))}
      </select>
    </span>
  );
}

/** Tops a cloud chat continued from a local chat (`ChatView.swift:1000` on the Mac). */
function LinkedNote({ link, onOpen }: { link: ChatLink; onOpen: (() => void) | null }) {
  return (
    <div
      className="flex items-center gap-2.5 rounded-[9px] px-3 py-2 text-[12px]"
      style={{
        background: "color-mix(in srgb, var(--status-blue) 8%, transparent)",
        border: "1px solid color-mix(in srgb, var(--status-blue) 22%, transparent)",
      }}
    >
      <GitBranch aria-hidden="true" className="h-3.5 w-3.5 shrink-0" style={{ color: "var(--status-blue)" }} />
      <div className="min-w-0 flex-1 space-y-0.5">
        <p className="font-medium break-words">Continued from local chat “{link.title}”</p>
        <p style={{ color: "var(--text-secondary)" }}>Local files, local notes and earlier local turns were not copied.</p>
      </div>
      {onOpen && (
        <button type="button" className="cloak-btn-secondary shrink-0 text-[11.5px]" onClick={onOpen}>
          Open Local Chat
        </button>
      )}
    </div>
  );
}

/** A rewrite's stop detail after what became of the message, as the Mac says it (`Chat.Stop.detail`, `ChatView.swift:4575`). */
function stopDetail(back: string, detail: string): string {
  return detail === "" ? back : `${back} ${detail}`;
}

/** Why a rewrite stopped, with Dismiss (`Notice`, `ChatView.swift:4530`). */
function RewordNotice({ stop, onDismiss }: { stop: RewordStop; onDismiss: () => void }) {
  return (
    <div
      role="status"
      className="flex items-start justify-between gap-2 rounded-[9px] px-3 py-2.5 text-[12px]"
      style={{ background: "var(--status-amber-bg)", border: "1px solid var(--status-amber-border)" }}
    >
      <TriangleAlert aria-hidden="true" className="mt-0.5 h-3.5 w-3.5 shrink-0" style={{ color: "var(--status-amber)" }} />
      <div className="min-w-0 flex-1 space-y-0.5">
        <p className="font-semibold">{stop.title}</p>
        <p style={{ color: "var(--text-secondary)" }}>{stop.detail}</p>
      </div>
      <button
        type="button"
        aria-label="Dismiss"
        title="Dismiss"
        onClick={onDismiss}
        className="inline-flex h-5 w-5 shrink-0 items-center justify-center rounded-[5px] cursor-pointer transition-colors duration-150 hover:bg-[var(--bg-active)]"
        style={{ color: "var(--text-muted)" }}
      >
        <X aria-hidden="true" className="h-3.5 w-3.5" />
      </button>
    </div>
  );
}

/** A rewrite under way: how long it has run, and Cancel (`Progress`, `ChatView.swift:2080`). */
function RewritingRow({ started, onCancel }: { started: number; onCancel: () => void }) {
  return (
    <div className="flex h-8 items-center gap-2 text-[12.5px]" style={{ color: "var(--text-secondary)" }}>
      <LoaderCircle aria-hidden="true" className="h-3.5 w-3.5 shrink-0 animate-spin" />
      <span role="status">Rewriting</span>
      <Elapsed since={started} />
      <button type="button" onClick={onCancel} className="cloak-btn-secondary ml-auto">
        Cancel
      </button>
    </div>
  );
}

/**
 * The menu beside a waiting message's Send: Send Original Text, which sends it as written, off as
 * Send is; and Never reword, the setting itself (`SendOptions`, `ChatView.swift:1424`).
 */
function SendOptions({
  blocked,
  neverReword,
  onSendOriginal,
  onNeverReword,
}: {
  blocked: boolean;
  neverReword: boolean;
  onSendOriginal: () => void;
  onNeverReword: (on: boolean) => void;
}) {
  const [open, setOpen] = useState(false);
  const menu = useRef<HTMLDivElement | null>(null);
  useEffect(() => {
    if (!open) return;
    const outside = (e: PointerEvent) => {
      if (!menu.current?.contains(e.target as Node)) setOpen(false);
    };
    const escape = (e: KeyboardEvent) => {
      if (e.key === "Escape") setOpen(false);
    };
    document.addEventListener("pointerdown", outside);
    document.addEventListener("keydown", escape);
    return () => {
      document.removeEventListener("pointerdown", outside);
      document.removeEventListener("keydown", escape);
    };
  }, [open]);
  const item =
    "flex w-full items-center gap-2 rounded-[7px] px-2.5 py-1.5 text-left text-[12.5px] cursor-pointer transition-colors duration-150 hover:bg-[var(--bg-hover)] disabled:cursor-not-allowed disabled:opacity-45 disabled:hover:bg-transparent";
  return (
    <div ref={menu} className="relative">
      <button
        type="button"
        aria-label="Send Options"
        title="Send Options"
        aria-haspopup="menu"
        aria-expanded={open}
        onClick={() => setOpen((shown) => !shown)}
        className="cloak-btn-primary inline-flex h-full items-center"
        style={{
          borderTopLeftRadius: 0,
          borderBottomLeftRadius: 0,
          borderLeft: "1px solid color-mix(in srgb, var(--cta-text) 25%, transparent)",
          paddingInline: 6,
        }}
      >
        <ChevronDown aria-hidden="true" className="h-3.5 w-3.5" />
      </button>
      {open && (
        <div
          role="menu"
          className="cloak-popover absolute right-0 bottom-full z-20 mb-1.5 w-48 rounded-[10px] p-1"
          style={{ background: "var(--bg-card)", border: "1px solid var(--border-strong)", boxShadow: "var(--shadow-float)" }}
        >
          <button
            type="button"
            role="menuitem"
            disabled={blocked}
            onClick={() => {
              setOpen(false);
              onSendOriginal();
            }}
            className={item}
          >
            Send Original Text
          </button>
          <button
            type="button"
            role="menuitemcheckbox"
            aria-checked={neverReword}
            onClick={() => {
              setOpen(false);
              onNeverReword(!neverReword);
            }}
            className={item}
          >
            <CheckCircle2
              aria-hidden="true"
              className="h-3.5 w-3.5 shrink-0"
              style={{ color: neverReword ? "var(--status-green)" : "var(--text-muted)", opacity: neverReword ? 1 : 0.4 }}
            />
            Never reword
          </button>
        </div>
      )}
    </div>
  );
}

export function ChatView({
  history,
  state,
  localServers,
  ragFolders,
  credentialsStatus,
  phase3Status,
  onRefreshState,
  onStateUpdated,
  onRefreshLocalServers,
  onUpdateRule,
  onSetResponseEffort,
  onOpenGeneral,
  onOpenConnectedApps,
  onOpenLiveTraffic,
  onOpenLocalModels,
  onOpenPrivateCloud,
  onStartAgain,
  onStartCloak,
  onAnnounce,
  openRequest,
  onOpenRequestHandled,
}: ChatViewProps) {
  const zkapiReady = Boolean(phase3Status?.zkapiReady);
  /** Cloak runs: Tor and the Sealed VM are both up, as the Mac's `.running`. */
  const cloakRunning = phase3Status?.torState === "running" && phase3Status?.vmState === "running";
  const cloudStop = phase3Status ? firstStop(phase3Status) : null;
  const [startingAgain, setStartingAgain] = useState(false);
  const tempoAvailable = Boolean(credentialsStatus?.senderSidecarAvailable);

  const [pickedRoute, setPickedRoute] = useState<DoorRoute>(() => {
    const def = state.defaultRoute;
    if (!routeAllowedInProfile(def, state.securityProfile)) return "local";
    if (def === "tempo" && !tempoAvailable) return "local";
    return def;
  });
  const chat = history.openChat;
  const { messages } = chat;
  /** A turn or a task waits for Venice's or zkAPI's model list before it goes out. */
  const [readingModels, setReadingModels] = useState(false);
  const sending = chat.pending !== null || readingModels;
  /** The built-in model starting for a message, by name. */
  const [starting, setStarting] = useState<string | null>(null);
  // One start serves every message sent while the built-in model is still starting.
  const modelStart = useRef<Promise<ManagedLlamaStatusDto> | null>(null);
  /**
   * Cloak starting for a send or a run, in all chats: the chat it was pressed in, since when, and its
   * Stop (`Chat.autoStarting`). Nothing else in Chat sends, runs or rewords meanwhile (`Chat.canSubmit`).
   */
  const [cloakStart, setCloakStart] = useState<{ chat: string; started: number; stop: AbortController } | null>(null);
  /** Chat sends, runs and rewords nothing now: a turn is under way here, chats are loading, or Cloak is starting. */
  const busy = sending || history.busy || cloakStart !== null;
  /** What the box held when its send or run stopped before it went, to put back once the box has emptied. */
  const [putBack, setPutBack] = useState<{ chat: string; back: BoxBack } | null>(null);
  /**
   * Stop ends the open chat's turn while it is answered, as on the Mac. A Boundless Tempo
   * payment runs to its end, and a local turn can be stopped once its model has started.
   * A task stops on either provider. A turn waiting for Cloak's start stops with the start.
   */
  const stoppable =
    chat.pending !== null &&
    (chat.pending.steps !== undefined || chat.pending.route !== "tempo") &&
    starting === null &&
    cloakStart?.chat !== chat.id;
  /** Venice or Boundless picked in place for a started chat, as the Mac's Token Inference chats switch (`Chat.swift:1023`). */
  const [providerSwitch, setProviderSwitch] = useState<{ chat: string; route: DoorRoute } | null>(null);
  // A chat keeps the provider it last sent to, also after saved history loads.
  // The picker only chooses the provider for an empty chat; in a started chat
  // another provider or cloud model opens the empty chat instead, except that
  // Venice and Boundless switch in place.
  // A message being reworded or waiting for Send starts its chat too, on the provider it was written for.
  const chatStarted = messages.length > 0 || chat.unsent !== null || chat.rewording !== null;
  const route =
    (providerSwitch?.chat === chat.id ? providerSwitch.route : undefined) ??
    messages.at(-1)?.route ??
    chat.unsent?.resend.route ??
    chat.rewording?.route ??
    pickedRoute;
  // A cloud chat also keeps its model on each provider. Local AI can change model mid-chat.
  const chatModel =
    route === "local"
      ? undefined
      : (messages.filter((m) => m.route === route).at(-1)?.model ??
        (chat.unsent?.resend.route === route ? chat.unsent.resend.model : undefined));
  // A Venice chat is paid as its first Venice turn was; until then, as the setting says (`VeniceMode.swift:205`).
  const venicePays = messages.find((m) => m.route === "venice" && m.pays !== undefined)?.pays ?? state.venicePays;
  /** The chat is the agent's: its first message is a task or, while it is empty, the Agent switch is on in a zkAPI or Boundless chat (`Chat.isAgent`). */
  const agentChat = chatStarted
    ? messages[0]?.agent === true
    : history.agentOn && hasAgent(route);
  /** The newest task in the agent's chat, the one that can run again. */
  const lastTask = messages.map((m) => m.role).lastIndexOf("user");
  const vmRunning = phase3Status?.vmState === "running";
  /**
   * Why Run is off now: only when running is certain to stop, that is when Cloak isn't running and
   * Chat can't start it by the rule a message's start follows, a start being under way already
   * included (`Chat.runBlock`, `Chat.canAutoStart`).
   */
  const runBlock =
    cloakRunning || (routeAllowedInProfile(route, state.securityProfile) && cloudStop === null && cloakStart === null)
      ? null
      : "Start Cloak to run.";
  /** The chats that ran a task since the Sealed VM last started: only their agent has the earlier tasks (`Agent.ran`). */
  const [ranChats, setRanChats] = useState<ReadonlySet<string>>(() => new Set());
  /** Never reword: Chat's messages go as written, with no rewrite and no review (`AppSettings.neverReword`). */
  const neverReword = state.firewallSnapshot.rewriteMode === "off";
  /** Each new message waits, reworded, for its own Send (`AppSettings.review`). */
  const reviewsRewrites = state.firewallSnapshot.rewriteMode === "review";
  /** zkAPI only: no message to a provider that rewords goes as written (`SecurityProfile.enforcesPromptRewriting`). */
  const rewordLocked = enforcesPromptRewriting(state.securityProfile);
  /** The words beside a waiting message's Send under the lock (`Chat.originalBlock`). */
  const lockWords = `Prompt rewriting is locked ON with the '${SECURITY_PROFILE_META[state.securityProfile].title}' security profile.`;
  /** This chat's messages are reworded on this PC before they go: zkAPI, Venice and Boundless, not the agent's, Never reword off. */
  const rewordsHere = !agentChat && routeRewords(route) && !neverReword;
  /** The model that rewords messages on this PC, as Local Models shows it (`Chat.rewordingDownload`). */
  const [rewordingModel, setRewordingModel] = useState<RewordingModelDto | null>(null);
  const canReword = rewordingModel?.canReword === true;
  /** The chat whose rewrite is under way, in all chats: one model on this PC (`Chat.rewording`). */
  const rewordingChat = history.chats.find((c) => c.rewording !== null);
  /** Another chat's rewrite holds the model while this one would reword (`Chat.rewordsElsewhere`). */
  const rewordsElsewhere = rewordsHere && rewordingChat !== undefined && rewordingChat.id !== chat.id;
  /** The box takes no message now: one waits for Send here, or in a chat that rewords, a rewrite runs or the model can't reword (`Chat.canSubmit`). */
  const boxHeld = chat.unsent !== null || (rewordsHere && (rewordingChat !== undefined || !canReword));
  /** A send held until the person chooses where it goes: the chat's earlier turns went to another provider. `go` sends it in the chat it is given, `fresh` when that is a new thread. */
  const [switching, setSwitching] = useState<{
    to: DoorRoute;
    from: DoorRoute;
    turns: number;
    go: (chatId: string, fresh: boolean) => void;
  } | null>(null);
  /** Suggestions is open; its rows once read, as the Mac lists them in its model picker. */
  const [suggesting, setSuggesting] = useState(false);
  const [suggestions, setSuggestions] = useState<SmartPrivateSuggestionDto[] | null>(null);

  const [lists, setLists] = useState<ModelLists>({ near: null, venice: null, surplus: null, tempo: null, zkapi: null });
  const [surplusFilter, setSurplusFilter] = useState("");
  const [nearFailed, setNearFailed] = useState(false);
  const loads = useRef(new Map<CloudRoute, Promise<unknown>>());
  const [managed, setManaged] = useState<ManagedLlamaStatusDto | null>(null);
  /** Cloak's built-in models, as Local Models lists them. */
  const [builtIns, setBuiltIns] = useState<GgufModelStatusDto[]>([]);
  /** Built-in models being downloaded now, by id. */
  const [downloading, setDownloading] = useState<ReadonlySet<string>>(() => new Set());
  /**
   * Why a chat that rewords can't send now: rewording is on and the model is missing or can't run on this PC,
   * so nothing goes as written (`ModeSetupRequirement`, `ChatView.swift:2965`).
   */
  const rewordNeed =
    !rewordsHere || rewordingModel === null || canReword
      ? null
      : !rewordingModel.fits
        ? `${rewordingModel.blocked ?? "This PC can't run the model."} Rewording is on, so nothing goes as written. ${
            rewordLocked ? "Use Local AI to chat." : "Turn Rewrite wording off in Apps & Firewall, or use Local AI or NEAR."
          }`
        : rewordingModel.state === "downloading" || downloading.has(rewordingModel.id)
          ? "Downloading the Prompt Rewriter. You can send once it is on this PC."
          : rewordingModel.blocked !== null
            ? `${rewordingModel.blocked} Free up space to download the Prompt Rewriter.`
            : "Download the Prompt Rewriter to send. Rewording is on, so nothing goes as written.";
  const [looking, setLooking] = useState(false);
  const lookGen = useRef(0);
  const [useRag, setUseRag] = useState(true);
  const [expandedCitations, setExpandedCitations] = useState<Record<string, boolean>>({});
  const [prompt, setPrompt] = useState("");
  const [deleting, setDeleting] = useState<string | null>(null);
  /** Where the keyboard goes once a chat is deleted: a chat in the list, or the message box when none is left. */
  const [focusAfterDelete, setFocusAfterDelete] = useState<{ chat: string | null } | null>(null);
  /** The turn whose sent request is open. */
  const [sentFor, setSentFor] = useState<string | null>(null);
  /** The open review of the message box or of the waiting message; `stale` once it changed after the review was shown. */
  const [review, setReview] = useState<{ of: ReviewOf; ready: ReadyReview; stale: boolean } | null>(null);
  /** Cloak is working out the request to review. */
  const [reviewBusy, setReviewBusy] = useState(false);
  /** The local answer being carried into a new cloud chat. */
  const [continuing, setContinuing] = useState<ContinueSource | null>(null);
  /** The continued chat whose request opens for review once it shows. */
  const reviewChat = useRef<string | null>(null);
  const [modelFocus, setModelFocus] = useState(0);
  const [preview, setPreview] = useState<ScrubPreviewResult | null>(null);
  const [error, setError] = useState<{ chat: string; text: string } | null>(null);
  const endRef = useRef<HTMLDivElement | null>(null);
  const modelSelectRef = useRef<HTMLSelectElement | null>(null);
  const composerRef = useRef<HTMLTextAreaElement | null>(null);
  const wasAnswering = useRef(false);
  const readingId = useReading();
  /** The chat screen is showing, so a new reply may be read aloud on its own. */
  const onScreen = useRef(false);
  const composerFormRef = useRef<HTMLFormElement | null>(null);
  /** Messages sent from this screen; each one starts the next message's files afresh. */
  const [sentCount, setSentCount] = useState(0);
  // Files read for the next message belong to the chat, provider and message
  // they were attached for. Another chat or provider, or sending, starts with
  // none, and files still being read then are dropped, as on the Mac (`Chat.swift:685`).
  const draftKey = `${chat.id}:${route}:${sentCount}`;
  const [drafts, setDrafts] = useState<{ key: string; files: ChatAttachment[]; notice: string | null }>({
    key: draftKey,
    files: [],
    notice: null,
  });
  if (drafts.key !== draftKey) setDrafts({ key: draftKey, files: [], notice: null });
  const draftFiles = drafts.files;
  const draftNotice = drafts.notice;
  /** Files being read on this PC, and the recordings among them being transcribed. */
  const [attaching, setAttaching] = useState(0);
  const [attachingRecordings, setAttachingRecordings] = useState(0);
  /** Files are being dragged over the message box. */
  const [dropping, setDropping] = useState(false);
  /** Projects modal & exported NEAR trace ids (`ProjectProfile.swift`, `NearTraces.swift`). */
  const [projectsOpen, setProjectsOpen] = useState(false);
  /** Non-blocking 3-step Coding-Agent Protection Quickstart sheet (`CodingAgentQuickstartView.swift`). */
  const [quickstartOpen, setQuickstartOpen] = useState(false);
  const [exportedTraceIds, setExportedTraceIds] = useState<Set<string>>(() => new Set());
  const [traceBusy, setTraceBusy] = useState(false);
  /** Local offline dictation (`ChatView.swift`, plan row 15). */
  const {
    dictating,
    transcribing,
    toggle: toggleDictation,
    cancel: cancelDictation,
  } = useDictation({
    onStart: () => setError(null),
    draft: () => prompt,
    onDraft: (text, done) => {
      setPrompt(text);
      if (done) composerRef.current?.focus();
    },
    onNoSpeech: () => onAnnounce("No speech heard. Try again."),
    onError: (text) => setError({ chat: chat.id, text }),
  });

  // Stop dictation and reading when switching chat or route.
  useEffect(() => {
    stopReading();
    cancelDictation();
  }, [chat.id, route, cancelDictation]);

  // Load exported NEAR trace ids for badges and per-chat Export/Remove button.
  useEffect(() => {
    let active = true;
    void cloakIpc
      .listNearTraces()
      .then((snap) => {
        if (active) setExportedTraceIds(new Set(snap.exported.map((f) => f.chatId.toLowerCase())));
      })
      .catch(() => {});
    return () => {
      active = false;
    };
  }, [state.nearShareTraces]);

  // Reading also stops when the window is hidden.
  useEffect(() => {
    onScreen.current = true;
    const hidden = () => {
      if (document.hidden) stopReading();
    };
    document.addEventListener("visibilitychange", hidden);
    return () => {
      onScreen.current = false;
      document.removeEventListener("visibilitychange", hidden);
    };
  }, []);

  /** A new reply is read aloud on its own only in the chat open when it arrives, as on the Mac. */
  const onReplyArrived = useEffectEvent((chatId: string, reply: ChatMessage) => {
    if (!onScreen.current || chatId !== chat.id || !state.localVoiceAutoSpeak || reply.text.trim() === "") return;
    readAloud(reply.id, reply.text).catch((err) => setError({ chat: chatId, text: String(err) }));
  });

  useEffect(() => {
    if (!routeAllowedInProfile(pickedRoute, state.securityProfile)) setPickedRoute("local");
  }, [pickedRoute, state.securityProfile]);

  const chatModes = useMemo(() => {
    const modes: Array<{
      route: DoorRoute;
      label: string;
      enabled: boolean;
      badge?: string;
      tooltip?: string;
    }> = [
      {
        route: "local",
        label: "Local AI",
        enabled: true,
        tooltip: "Answered on this PC, for free.",
      },
      {
        route: "near",
        label: "NEAR TEE",
        enabled: routeAllowedInProfile("near", state.securityProfile),
        tooltip: routeAllowedInProfile("near", state.securityProfile)
          ? "NEAR's sealed hardware, encrypted end to end."
          : ROUTE_OFF,
      },
      {
        route: "venice",
        label: "Direct Venice",
        enabled: routeAllowedInProfile("venice", state.securityProfile),
        tooltip: routeAllowedInProfile("venice", state.securityProfile)
          ? "Venice, which keeps nothing you send."
          : ROUTE_OFF,
      },
      {
        route: "surplus",
        label: "Surplus",
        enabled: routeAllowedInProfile("surplus", state.securityProfile),
        tooltip: routeAllowedInProfile("surplus", state.securityProfile)
          ? "Discounted zero-retention routing across 500+ models via isolated Base USDC or Surplus API key."
          : ROUTE_OFF,
      },
    ];

    if (tempoAvailable) {
      const tempoAllowed = routeAllowedInProfile("tempo", state.securityProfile);
      modes.push({
        route: "tempo",
        label: "Boundless",
        enabled: tempoAllowed,
        tooltip: tempoAllowed
          ? "Boundless, paid per prompt in USDC.e."
          : ROUTE_OFF,
      });
    }

    // Open while Cloak is stopped: a zkAPI send starts it, as on the Mac (`Chat.swift:2140`).
    const zkAllowed = routeAllowedInProfile("zkapi", state.securityProfile);
    modes.push({
      route: "zkapi",
      label: "zkAPI",
      enabled: zkAllowed,
      badge: zkapiReady ? "Live" : "VM stopped",
      tooltip: !zkAllowed
        ? ROUTE_OFF
        : cloakRunning
          ? `Anonymous, over Tor through the ${sealedVmName(state.platform)}.`
          : `Anonymous, over Tor through the ${sealedVmName(state.platform)}. Cloak starts when you send.`,
    });

    return modes;
  }, [state.securityProfile, state.platform, tempoAvailable, zkapiReady, cloakRunning]);

  /** Reads `listRoute`'s models from the provider. A list already being read is shared. */
  const loadModels = <R extends CloudRoute>(listRoute: R): Promise<NonNullable<ModelLists[R]>> => {
    const running = loads.current.get(listRoute) as Promise<NonNullable<ModelLists[R]>> | undefined;
    if (running) return running;
    const load = cloakIpc
      .listProviderModels(listRoute)
      .then(MODEL_PARSERS[listRoute])
      .then(
        (list) => {
          setLists((prev) => ({ ...prev, [listRoute]: list }));
          if (listRoute === "near") setNearFailed(false);
          return list;
        },
        (err: unknown) => {
          if (listRoute === "near") setNearFailed(true);
          throw err;
        },
      )
      .finally(() => {
        loads.current.delete(listRoute);
      });
    loads.current.set(listRoute, load);
    return load;
  };

  /** Finds the models on this PC again: loopback servers and Cloak's own llama-server. */
  const lookForLocalModels = async () => {
    const gen = ++lookGen.current;
    setLooking(true);
    try {
      const [, status, catalog] = await Promise.all([
        onRefreshLocalServers(),
        cloakIpc.getManagedLlamaStatus(),
        cloakIpc.listGgufCatalog(),
      ]);
      if (gen === lookGen.current) {
        setManaged(status);
        setBuiltIns(catalog.models);
      }
    } catch (err) {
      setError({ chat: chat.id, text: String(err) });
    } finally {
      if (gen === lookGen.current) setLooking(false);
    }
  };

  /** Reads the rewording model again: as Chat opens, and as a download ends. */
  const readRewordingModel = useEffectEvent(() => {
    const chatId = chat.id;
    cloakIpc.getRewordingModel().then(setRewordingModel, (err: unknown) => setError({ chat: chatId, text: String(err) }));
  });

  useEffect(() => {
    readRewordingModel();
  }, []);

  // A download from Local Models shows as Downloading… here, and its model as Ready once it is checked.
  useEffect(() => {
    let unlisten: (() => void) | undefined;
    let gone = false;
    void cloakIpc
      .onModelDownloadProgress((ev) => {
        const underWay = ev.phase === "downloading" || ev.phase === "verifying";
        setDownloading((prev) => {
          if (prev.has(ev.modelId) === underWay) return prev;
          const next = new Set(prev);
          if (underWay) next.add(ev.modelId);
          else next.delete(ev.modelId);
          return next;
        });
        // A download that ends, stops or fails may be the rewording model's, or change the room it has.
        if (!underWay) readRewordingModel();
        if (ev.phase === "complete") {
          cloakIpc
            .listGgufCatalog()
            .then((catalog) => setBuiltIns(catalog.models))
            .catch(() => undefined);
          // A checked download puts right the model's stop, which leaves the row above the box.
          cloakIpc
            .getManagedLlamaStatus()
            .then(setManaged)
            .catch(() => undefined);
        }
      })
      .then((fn) => {
        if (gone) fn();
        else unlisten = fn;
      });
    return () => {
      gone = true;
      unlisten?.();
    };
  }, []);

  /** The model list is in view: read what it shows when it has not read yet, as the Mac does when its list opens. */
  const onModelsShown = useEffectEvent(() => {
    if (route === "local") {
      void lookForLocalModels();
      return;
    }
    if (!routeAllowedInProfile(route, state.securityProfile)) return;
    if (route === "zkapi" && !zkapiReady) return;
    if (lists[route] === null) loadModels(route).catch(() => undefined);
  });

  useEffect(() => {
    onModelsShown();
  }, [route]);

  /** Saves the model picked for a cloud provider, so new chats start on it after a restart too. */
  const saveChatModel = async (modelRoute: CloudRoute, model: string) => {
    try {
      await cloakIpc.setChatModel(modelRoute, model);
    } catch (err) {
      setError({ chat: chat.id, text: String(err) });
    }
  };

  // A saved Venice pick that Venice no longer offers moves to its first offered model (VeniceMode.swift on the Mac).
  const onVeniceListed = useEffectEvent((list: VeniceModel[]) => {
    const pick = veniceDefault(list, state.chatModels.venice, state.veniceAllTiers);
    if (pick !== undefined && pick !== state.chatModels.venice) void saveChatModel("venice", pick);
  });

  useEffect(() => {
    if (lists.venice !== null) onVeniceListed(lists.venice);
  }, [lists.venice]);

  const picker = useMemo((): ModelPicker => {
    switch (route) {
      case "local": {
        if (looking && builtIns.length === 0 && localServers.length === 0) {
          return { rows: [], red: [], status: "Looking for models on this PC…", note: null };
        }
        // As on the Mac (`ChatView.swift:3546`): the recommended model and those on this PC, downloading or running; all of them when none is.
        const offered = builtIns.filter((m) => m.installed || m.filename.toLowerCase().endsWith(".gguf"));
        const kept = offered.filter(
          (m) => m.recommended || m.installed || downloading.has(m.id) || (managed?.running && managed.modelId === m.id),
        );
        const rows: ModelChoice[] = [
          ...(kept.length > 0 ? kept : offered).map((m) => {
            const tags = [m.installed ? "Ready" : downloading.has(m.id) ? "Downloading…" : "Download needed"];
            if (m.hasVisionMmproj) tags.push("Vision");
            if (m.capabilities.includes("Coding tools")) tags.push("Tools");
            const detail = tags.join(" · ");
            return {
              key: `builtin::${m.id}`,
              label: `${m.name} · ${detail}`,
              detail,
              model: m.name,
              builtInId: m.id,
              effort: m.capabilities.includes("Thinking depth"),
            };
          }),
          ...localServers.flatMap((srv) =>
            srv.models.map((m) => ({
              key: `local::${srv.baseUrl}::${m}`,
              label: localModelName(m),
              detail: srv.baseUrl,
              model: m,
              serverBaseUrl: srv.baseUrl,
              effort: srv.effortModels.includes(m),
            })),
          ),
        ];
        return {
          rows,
          red: [],
          status: rows.length === 0 ? "Cloak couldn't find any models on this PC." : null,
          note: null,
        };
      }
      case "near": {
        const models = lists.near ?? NEAR_CATALOG;
        return {
          rows: cloudChoices("near", nearRows(models.filter((m) => !m.red))),
          red: cloudChoices("near", nearRows(models.filter((m) => m.red))),
          status: null,
          note: nearFailed ? "Couldn't refresh live NEAR catalog; showing verified default models." : null,
        };
      }
      case "venice": {
        const rows = cloudChoices("venice", veniceRows(lists.venice ?? [], state.veniceAllTiers));
        return { rows, red: [], status: rows.length === 0 ? "Venice models will appear when Cloak can reach Venice." : null, note: null };
      }
      case "surplus": {
        const allModels = lists.surplus ?? SURPLUS_CATALOG;
        const q = surplusFilter.trim().toLowerCase();
        const filtered = q
          ? allModels.filter((m) => m.id.toLowerCase().includes(q) || m.name.toLowerCase().includes(q))
          : allModels;
        const rows = cloudChoices("surplus", surplusRows(filtered));
        return {
          rows,
          red: [],
          status: rows.length === 0 ? "No Surplus models match that search." : null,
          note: null,
        };
      }
      case "tempo": {
        const rows = cloudChoices("tempo", boundlessRows(lists.tempo ?? []));
        return { rows, red: [], status: rows.length === 0 ? "Set up Boundless in Private Cloud to load its model list." : null, note: null };
      }
      case "zkapi": {
        const rows = cloudChoices("zkapi", zkapiRows(lists.zkapi ?? []));
        return { rows, red: [], status: rows.length === 0 ? "Start Cloak to load zkAPI models." : null, note: null };
      }
    }
  }, [route, looking, managed, builtIns, downloading, localServers, lists, nearFailed, state.veniceAllTiers, surplusFilter]);

  /** The model a new chat on `newRoute` starts with; empty when Venice or zkAPI has listed none yet. */
  const startingModel = (newRoute: DoorRoute): string => {
    switch (newRoute) {
      case "local":
        return state.defaultModel;
      case "near":
        return state.chatModels.near ?? NEAR_DEFAULT_MODEL;
      case "venice":
        return veniceDefault(lists.venice, state.chatModels.venice, state.veniceAllTiers) ?? "";
      case "surplus":
        return state.chatModels.surplus ?? SURPLUS_DEFAULT_MODEL;
      case "tempo":
        return state.chatModels.tempo ?? BOUNDLESS_DEFAULT_MODEL;
      case "zkapi":
        return zkapiDefault(lists.zkapi, state.chatModels.zkapi) ?? "";
    }
  };
  /** The model a turn is sent with. */
  const activeModel = chatModel ?? startingModel(route);
  /** The cloud providers a local answer may continue in: those the security profile allows and that are ready. */
  const continueOptions: ContinueOption[] = chatModes.flatMap((m) =>
    m.route !== "local" && m.enabled ? [{ route: m.route, model: startingModel(m.route) }] : [],
  );
  const shownChoices = [...picker.rows, ...picker.red];
  // The model in use is listed even when the provider no longer lists it.
  const activeChoice: ModelChoice | null =
    activeModel === ""
      ? null
      : (shownChoices.find((c) => c.model === activeModel) ?? {
          key: `active::${activeModel}`,
          label: route === "local" ? localModelName(activeModel) : activeModel,
          detail: "",
          model: activeModel,
        });
  const unlistedChoice = activeChoice && !shownChoices.includes(activeChoice) ? activeChoice : null;
  /** Why the last start of a local model stopped, shown above the box with its fix. */
  // A server the person chose answers as it is, so a built-in model's stop is not in the way.
  const modelStop = route === "local" && state.localServerUrl === null ? (managed?.stop ?? null) : null;

  /** Opens the empty chat on `nextRoute`. The open chat keeps its history. */
  const openNewChat = (nextRoute: DoorRoute) => {
    if (history.busy) return;
    history.newChat();
    setPickedRoute(nextRoute);
  };

  /**
   * Moves to `target` as its button does: an empty chat takes it, a started chat switches between Venice and
   * Boundless in place, and another provider opens a new chat. The agent's Boundless chat stays on Boundless,
   * and a provider picked turns the Agent switch off, as on the Mac (`ChatView.swift:3590`).
   */
  const switchesHere = (target: DoorRoute) => !agentChat && switchesInPlace(route, target);
  const chooseRoute = (target: DoorRoute) => {
    if (target === route) return;
    history.setAgentOn(false);
    if (!chatStarted) setPickedRoute(target);
    else if (switchesHere(target)) setProviderSwitch({ chat: chat.id, route: target });
    else openNewChat(target);
  };

  const openSuggestions = () => {
    setSuggesting(true);
    setSuggestions(null);
    cloakIpc.smartPrivateSuggestions().then(setSuggestions, (err: unknown) => {
      setSuggesting(false);
      setError({ chat: chat.id, text: String(err) });
    });
  };

  /** A suggestion moves to its provider and saves its preset, which connected apps fail over in (`applySmartPrivate`, `Chat.swift:951`). */
  const applySuggestion = (suggestion: SmartPrivateSuggestionDto) => {
    setSuggesting(false);
    history.setAgentOn(false);
    chooseRoute(suggestion.route);
    cloakIpc.setSmartPrivatePreset(suggestion.preset).catch((err: unknown) => setError({ chat: chat.id, text: String(err) }));
  };

  /** New Chat moves focus to the model list, so the person can pick provider and model. */
  const startNewChat = () => {
    if (history.busy) return;
    history.newChat();
    setModelFocus((n) => n + 1);
  };

  useEffect(() => {
    if (modelFocus > 0) modelSelectRef.current?.focus();
  }, [modelFocus]);

  const answering = chat.pending !== null;
  useEffect(() => {
    // Send is switched off while the box is empty, so focus left on Stop would drop to the page when the reply ends.
    const held = document.activeElement;
    const lost = held === document.body || (held instanceof HTMLButtonElement && held.disabled);
    if (wasAnswering.current && !answering && lost) composerRef.current?.focus();
    wasAnswering.current = answering;
  }, [answering]);

  const stopTurn = () => {
    if (!chat.pending || !stoppable) return;
    const chatId = chat.id;
    const stopped = chat.pending.steps ? cloakIpc.stopAgentTask(chatId) : cloakIpc.stopChatTurn(chat.pending.turnId);
    stopped.catch((err) => setError({ chat: chatId, text: String(err) }));
  };

  const onRanChanged = useEffectEvent(() => {
    const chatId = chat.id;
    cloakIpc.ranAgentChats().then(
      (ids) => setRanChats(new Set(ids)),
      (err: unknown) => setError({ chat: chatId, text: String(err) }),
    );
  });

  // A chat joins once its task has run, and all leave when the Sealed VM starts again.
  useEffect(() => {
    onRanChanged();
  }, [chat.id, answering, vmRunning]);

  /** The Quick Bar's Open in Chat: a new chat with its text in the message box (`QuickPrompt.swift:776`). */
  const composeNewChat = (text: string) => {
    history.setAgentOn(false);
    history.newChat();
    setPrompt((draft) => (draft.trim() === "" ? text : `${draft}\n\n${text}`));
    requestAnimationFrame(() => composerRef.current?.focus());
  };

  /** The request last opened: each one opens once, however often its effect runs. */
  const openedRequest = useRef<ChatOpenRequest | null>(null);
  const onOpenRequest = useEffectEvent((request: ChatOpenRequest) => {
    if (openedRequest.current === request) return;
    openedRequest.current = request;
    if (request.kind === "compose") composeNewChat(request.text);
    else if (request.route === null) startNewChat();
    else openNewChat(request.route);
    onOpenRequestHandled();
  });

  /** Read files join the next message; one with the same name replaces the one there (`Chat.swift:695`). */
  const onAttached = useEffectEvent((key: string, files: ChatAttachment[], errors: string[]) => {
    if (key !== draftKey) return;
    setDrafts((d) => ({
      key,
      files: [...d.files.filter((f) => !files.some((file) => file.name === f.name)), ...files],
      notice: errors.length > 0 ? errors.join(" ") : null,
    }));
  });

  /** Reads `paths` on this PC for the next message. */
  const attachFiles = async (paths: string[]) => {
    if (paths.length === 0) return;
    const key = draftKey;
    const recordings = paths.filter(isRecording).length;
    setAttaching((n) => n + 1);
    setAttachingRecordings((n) => n + recordings);
    const read = await Promise.allSettled(
      paths.map(async (path) => photoForLocalModel(await cloakIpc.readChatAttachment(path))),
    );
    setAttaching((n) => n - 1);
    setAttachingRecordings((n) => n - recordings);
    onAttached(
      key,
      read.flatMap((r) => (r.status === "fulfilled" ? [r.value] : [])),
      read.flatMap((r) =>
        r.status === "rejected" ? [r.reason instanceof Error ? r.reason.message : String(r.reason)] : [],
      ),
    );
  };

  const pickFiles = async () => {
    try {
      await attachFiles(await pickAttachmentFiles());
    } catch (err) {
      setError({ chat: chat.id, text: String(err) });
    }
  };

  const removeDraft = (name: string) => {
    setDrafts((d) => ({ ...d, files: d.files.filter((f) => f.name !== name) }));
  };

  /** Files dragged onto the message box: a Local AI chat reads them, a cloud chat says why it can't (`ChatView.swift:2579`). */
  const onDragDrop = useEffectEvent((event: DragDropEvent) => {
    if (event.type === "leave") {
      setDropping(false);
      return;
    }
    const ratio = window.devicePixelRatio;
    const under = document.elementFromPoint(event.position.x / ratio, event.position.y / ratio);
    const onComposer = under !== null && composerFormRef.current?.contains(under) === true;
    if (event.type !== "drop") {
      setDropping(onComposer && route === "local");
      return;
    }
    setDropping(false);
    if (!onComposer) return;
    if (route === "local") void attachFiles(event.paths);
    else setDrafts((d) => ({ ...d, notice: CLOUD_DROP_NOTICE }));
  });

  // Files dropped on the window reach the page through Tauri, never as an HTML drop.
  useEffect(() => {
    if (!isTauriRuntime()) return;
    let current = true;
    let stop = () => {};
    void getCurrentWebview()
      .onDragDropEvent((event) => onDragDrop(event.payload))
      .then((unlisten) => {
        if (current) stop = unlisten;
        else unlisten();
      });
    return () => {
      current = false;
      stop();
    };
  }, []);

  useEffect(() => {
    if (openRequest) onOpenRequest(openRequest);
  }, [openRequest]);

  const onShortcut = useEffectEvent((e: KeyboardEvent) => {
    const ctrlOnly = e.ctrlKey && !e.altKey && !e.shiftKey && !e.metaKey;
    const ctrlShift = e.ctrlKey && e.shiftKey && !e.altKey && !e.metaKey;
    if (ctrlOnly && e.key.toLowerCase() === "n" && !document.querySelector("dialog[open]")) {
      e.preventDefault();
      startNewChat();
    } else if (ctrlOnly && e.key === "." && stoppable) {
      // Ctrl+. stops, as Command-period does on the Mac.
      e.preventDefault();
      stopTurn();
    } else if (
      ctrlShift &&
      e.key.toLowerCase() === "d" &&
      !sending &&
      !transcribing &&
      !document.querySelector("dialog[open]")
    ) {
      e.preventDefault();
      void toggleDictation();
    }
  });

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => onShortcut(e);
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, []);

  const handleModelChange = async (key: string) => {
    const choice = shownChoices.find((c) => c.key === key);
    if (!choice) return;
    if (route === "local") {
      const builtIn = builtIns.find((m) => m.id === choice.builtInId);
      // A built-in model not on this PC yet opens Local Models to download it, as on the Mac.
      if (builtIn && !builtIn.installed) {
        onOpenLocalModels();
        return;
      }
      // A built-in model is chosen and starts when a message is sent, as on the Mac.
      const baseUrl = builtIn ? null : choice.serverBaseUrl;
      if (baseUrl === undefined) return;
      try {
        await cloakIpc.setLocalServer(baseUrl, choice.model);
        await onRefreshState();
      } catch (err) {
        setError({ chat: chat.id, text: String(err) });
      }
      return;
    }
    // A started cloud chat keeps its model: another one opens the empty chat, the agent's if this one was (`Chat.startChatForModelChange`).
    if (chatModel !== undefined) {
      if (choice.model === chatModel || history.busy) return;
      history.setAgentOn(agentChat);
      openNewChat(route);
    }
    await saveChatModel(route, choice.model);
  };

  const closeDelete = useCallback(() => setDeleting(null), []);
  const closeSent = useCallback(() => setSentFor(null), []);
  const closeReview = useCallback(() => setReview(null), []);
  const closeContinue = useCallback(() => setContinuing(null), []);
  // The dialog follows its turn from waiting to the reply that answers it.
  const sentReply = sentFor === null ? undefined : messages.find((m) => m.sentRequest?.turnId === sentFor);
  const sentShown =
    sentReply?.sentRequest ?? (chat.pending?.turnId === sentFor ? chat.pending.sentRequest : undefined);

  /** The chats in the list beside the transcript. */
  const listedChats = history.chats.filter((c) => !isEmptyChat(c));

  const deleteChat = async () => {
    if (deleting === null) return;
    const id = deleting;
    // Focus goes where the Mac's selection goes after a delete (`Chat.swift:1342`): to the chat that
    // takes its place in the list, else the one above it, else the message box.
    const at = listedChats.findIndex((c) => c.id === id);
    setFocusAfterDelete({ chat: listedChats[at + 1]?.id ?? listedChats[at - 1]?.id ?? null });
    setDeleting(null);
    const near = listedChats[at]?.messages[0]?.route === "near";
    // Its task ends with it, as on the Mac (`Chat.swift:1310`), and so do its rewrite and Cloak's start for it (`:1305`).
    if (listedChats[at]?.pending?.steps) {
      cloakIpc.stopAgentTask(id).catch((err) => setError({ chat: chat.id, text: String(err) }));
    }
    cancelRewrite(listedChats[at]?.rewording?.id);
    if (cloakStart?.chat === id) cloakStart.stop.abort();
    const removed = await history.remove(id);
    if (removed) {
      // Deleting a NEAR chat also deletes its exported trace, so no copy stays on this PC (`Chat.swift:1322`).
      if (near) {
        try {
          const snap = await cloakIpc.removeNearTrace(id);
          setExportedTraceIds(new Set(snap.exported.map((f) => f.chatId.toLowerCase())));
        } catch (err) {
          setError({ chat: chat.id, text: String(err) });
        }
      }
      onAnnounce("Chat deleted");
    }
  };

  const activeProject = state.projectProfiles.find((p) => p.id === state.activeProjectId) ?? null;

  const handleSelectProject = async (id: string | null) => {
    try {
      const next = await cloakIpc.setActiveProjectProfile(id);
      onStateUpdated(next);
      const label = id ? next.projectProfiles.find((p) => p.id === id)?.name ?? "Project" : "All folders";
      onAnnounce(`Active project: ${label}`);
    } catch (err) {
      setError({ chat: chat.id, text: String(err) });
    }
  };

  const nearTraceTurns = useMemo(
    () => (route === "near" ? extractNearTraceTurns(chat) : []),
    [route, chat],
  );
  const chatTraceExported = exportedTraceIds.has(chat.id.toLowerCase());

  const handleToggleChatTrace = async () => {
    setTraceBusy(true);
    try {
      const snap = chatTraceExported
        ? await cloakIpc.removeNearTrace(chat.id)
        : await cloakIpc.exportNearTrace(chat.id, chat.messages[0]?.model ?? "", chat.created, nearTraceTurns);
      setExportedTraceIds(new Set(snap.exported.map((f) => f.chatId.toLowerCase())));
      onAnnounce(chatTraceExported ? "Removed exported NEAR trace" : "Exported NEAR trace to this PC");
    } catch (err) {
      setError({ chat: chat.id, text: String(err) });
    } finally {
      setTraceBusy(false);
    }
  };

  const activeSupportsVision =
    route === "local" && localModelSupportsVision(activeModel, builtIns, managed);
  const textOnly = route === "local" && !activeSupportsVision;
  // A text-only model can't take a photo with no text in it; one with text sends its text (`Chat.swift:303`, `:310`).
  const visionBlocked = textOnly && draftFiles.some((f) => f.kind === "image" && !f.text);
  const photoTextOnly = textOnly && !visionBlocked && draftFiles.some((f) => f.kind === "image");
  const installedVisionBuiltIn = builtIns.find((m) => m.installed && m.hasVisionMmproj) ?? null;

  useEffect(() => {
    if (focusAfterDelete === null) return;
    const next = focusAfterDelete.chat;
    const target =
      next === null
        ? composerRef.current
        : document.querySelector<HTMLElement>(`[data-chat-id="${CSS.escape(next)}"] button`);
    target?.focus();
  }, [focusAfterDelete]);

  const activeExternalLocal = state.localServerUrl !== null || localServers.some((s) => s.active);
  const stoppedBuiltIn =
    route === "local" && !activeExternalLocal && activeChoice?.builtInId
      ? (builtIns.find(
          (m) =>
            m.id === activeChoice.builtInId &&
            m.installed &&
            !(managed?.running && managed.modelId === m.id),
        ) ?? null)
      : null;

  const currentChatIdRef = useRef(chat.id);
  currentChatIdRef.current = chat.id;

  useEffect(() => {
    setError((prev) => (prev && prev.chat === chat.id ? null : prev));
  }, [route, chat.id]);

  useEffect(() => {
    const trimmed = prompt.trim();
    if (!trimmed) {
      setPreview(null);
      return;
    }
    let active = true;
    const timer = window.setTimeout(() => {
      void cloakIpc
        .scrubPreview(trimmed, state.firewallSnapshot.maskEntities)
        .then((res) => {
          if (active) setPreview(res);
        })
        .catch(() => {
          if (active) setPreview(null);
        });
    }, 120);
    return () => {
      active = false;
      window.clearTimeout(timer);
    };
  }, [prompt, state.firewallSnapshot.maskEntities, state.privateWords]);

  useEffect(() => {
    // "nearest" scrolls the transcript only, never the area around it.
    endRef.current?.scrollIntoView({ behavior: "smooth", block: "nearest" });
  }, [
    chat.id,
    messages.length,
    sending,
    chat.pending?.text,
    chat.pending?.steps?.length,
    chat.rewording !== null,
    chat.unsent !== null,
  ]);

  const guarantees = useMemo(() => {
    const fw = state.firewallSnapshot;
    const projectItem = activeProject
      ? [
          {
            label: "Project",
            value: [
              activeProject.name,
              activeProject.approvedFolders.length > 0
                ? `${activeProject.approvedFolders.length} folder${activeProject.approvedFolders.length === 1 ? "" : "s"}`
                : null,
              activeProject.privateTerms ? "extra private words" : null,
            ]
              .filter(Boolean)
              .join(" · "),
            ok: true,
          },
        ]
      : [];
    const shield = {
      label: "Privacy Shield",
      value: fw.blockSecrets
        ? fw.maskEntities
          ? "Blocks secrets, replaces details"
          : "Blocks secrets"
        : "Secret blocking off",
      ok: fw.blockSecrets,
    };
    // The door rewords every agent task, unchecked, whatever the chat's rewording settings, so they are not shown.
    const rewording = agentChat
      ? []
      : [
          {
            label: "Rewording",
            value: neverReword
              ? "Off, sent as written"
              : reviewsRewrites
                ? "Rewritten on this PC, you check it"
                : "Rewritten on this PC",
            ok: !neverReword,
          },
        ];
    const dailyCap = {
      label: "Daily cap",
      value: state.spendPolicy.enabled
        ? `${formatMicroUsd(state.spendSnapshot.spentTodayMicroUsd)} / ${formatMicroUsd(state.spendPolicy.dailyLimitMicroUsd)}`
        : "Spend cap off",
      ok: state.spendPolicy.enabled,
    };
    if (route === "local") {
      const activeServer = localServers.find((s) => s.active);
      return [
        ...projectItem,
        { label: "Network", value: "Nothing leaves this PC", ok: true },
        {
          label: "Engine",
          value: `${activeServer ? activeServer.kind : "Built-in model"} on this PC`,
          ok: true,
        },
        {
          label: "Library",
          value:
            ragFolders.length > 0 && useRag
              ? `On (${ragFolders.length} folder${ragFolders.length === 1 ? "" : "s"})`
              : ragFolders.length > 0
                ? "Off for this message"
                : "No folders added",
          ok: true,
        },
        { label: "Cost", value: "$0.00", ok: true },
      ];
    }
    if (route === "zkapi") {
      return [
        ...projectItem,
        { label: "Isolation", value: sealedVmIsolationDetail(state.platform), ok: true },
        { label: "Anonymity", value: "One-time key, Tor and Cover Traffic always on", ok: true },
        ...rewording,
        shield,
        { label: "Payments", value: sealedVmPaymentDiskLabel(state.platform), ok: true },
      ];
    }
    if (route === "near") {
      return [
        ...projectItem,
        { label: "Encryption", value: "End to end", ok: true },
        {
          label: "Hardware",
          value: fw.nearRequireSignature ? "Verified, signed replies required" : "Verified",
          ok: true,
        },
        { label: "Transport", value: fw.nearTor ? "Over Tor" : "Direct connection", ok: true },
        shield,
        dailyCap,
      ];
    }
    return [
      ...projectItem,
      {
        label: "Provider",
        value:
          route === "tempo"
            ? "Boundless, paid per prompt in USDC.e"
            : route === "surplus"
              ? `Surplus Intelligence · ${state.surplusRequireZdr !== false ? "ZDR enforced" : "standard"}`
              : "Venice, zero retention",
        ok: true,
      },
      { label: "Transport", value: fw.tokenTor ? "Over Tor" : "Direct connection", ok: fw.tokenTor },
      ...rewording,
      shield,
      dailyCap,
    ];
  }, [route, state, localServers, ragFolders.length, useRag, activeProject, agentChat, neverReword, reviewsRewrites]);

  /** The request for `resend` in `chatId`, with the transcript `before` the model may see again, in a chat `continued` from a local one or not. */
  const turnRequest = (
    chatId: string,
    resend: ChatResend,
    before: ChatMessage[],
    turnId: string,
    continued: boolean,
    reviewed?: string,
  ): ChatTurnRequest => ({
    ...resend,
    attachments:
      resend.route === "local" ? filesForModel(resend.attachments, activeSupportsVision) : resend.attachments,
    turnId,
    chatId,
    history: earlierMessages(before, activeSupportsVision),
    useRag: ragFolders.length > 0 ? useRag : false,
    continued,
    reviewed,
  });

  /**
   * As the Mac's `Chat.ask`: with no server chosen, Local AI answers with the built-in model
   * `model` names, or else the recommended one, which starts first when it isn't running.
   * Gives the stop when the start stopped for the model's files, which the row above the box
   * shows with its fix.
   */
  const startChosenModel = async (model: string): Promise<ModelStop | null> => {
    const [status, catalog] = await Promise.all([cloakIpc.getManagedLlamaStatus(), cloakIpc.listGgufCatalog()]);
    const builtIn = catalog.models.find((m) => m.name === model) ?? catalog.models.find((m) => m.recommended);
    if (builtIn === undefined || (status.running && status.modelId === builtIn.id)) return null;
    setStarting(builtIn.name);
    try {
      modelStart.current ??= cloakIpc.startManagedLlama(builtIn.id).finally(() => {
        modelStart.current = null;
      });
      const started = await modelStart.current;
      setManaged(started);
      onAnnounce(started.summary);
      return null;
    } catch (err) {
      const stopped = await cloakIpc.getManagedLlamaStatus();
      setManaged(stopped);
      if (stopped.stop?.modelId !== builtIn.id) throw err;
      return stopped.stop;
    } finally {
      setStarting(null);
    }
  };

  /**
   * As the Mac's `needsRunning` (`Chat.swift:2140`, `:2091`): a zkAPI send, an agent's task on either
   * provider (`task`; `:1489`, `:1589`), and a Venice or Boundless send over Tor, go through the Sealed
   * VM, and NEAR over Tor needs Tor, so Cloak starts first when it isn't running. A provider Allowed
   * connections turns off, and a part that stopped for a reason, never start it (`Chat.canAutoStart`):
   * then why. Read as Cloak is now, for a send that goes after a rewrite.
   */
  const cloakNeed = useEffectEvent((sendRoute: DoorRoute, task: boolean): "start" | CloakStop | null => {
    const fw = state.firewallSnapshot;
    const needsRunning =
      routeAllowedInProfile(sendRoute, state.securityProfile) &&
      (task || sendRoute === "zkapi"
        ? !cloakRunning
        : sendRoute === "venice" || sendRoute === "tempo" || sendRoute === "surplus"
          ? fw.tokenTor && !cloakRunning
          : sendRoute === "near" &&
            fw.nearTor &&
            Boolean(credentialsStatus?.hasNearKey) &&
            phase3Status?.torState !== "running");
    if (!needsRunning) return null;
    if (cloudStop) return { stop: waitingWords(cloudStop.part, cloudStop.stop) };
    return "start";
  });

  /**
   * Starts Cloak first when a send or a run in `chatId` needs it, as the Mac's `Chat.startThen`
   * (`Chat.swift:1396`): the banner above the box shows the start, and its Stop ends the wait at once.
   * Gives null once the send can go.
   */
  const cloakFirst = async (chatId: string, sendRoute: DoorRoute, task = false): Promise<CloakStop | null> => {
    const need = cloakNeed(sendRoute, task);
    if (need !== "start") return need;
    const stop = new AbortController();
    const stopped = new Promise<CloakStop>((resolve) => {
      stop.signal.addEventListener("abort", () => resolve({ stop: null }));
    });
    setCloakStart({ chat: chatId, started: Date.now(), stop });
    try {
      return await Promise.race([onStartCloak(stop.signal).then(() => null), stopped]);
    } catch (err) {
      return { stop: String(err) };
    } finally {
      setCloakStart(null);
    }
  };

  // A start ends once no cloud is allowed, as on the Mac (`Chat.swift:524`).
  useEffect(() => {
    if (state.securityProfile === "localOnly") cloakStart?.stop.abort();
  }, [state.securityProfile, cloakStart]);

  /**
   * One request for `question` in `chatId`. `before` is the transcript the model
   * may see again; `reviewed` is the fingerprint of the request the person reviewed.
   */
  const ask = async (
    chatId: string,
    resend: ChatResend,
    question: ChatMessage,
    before: ChatMessage[],
    fresh: boolean,
    continued: boolean,
    reviewed?: string,
  ) => {
    const turnId = crypto.randomUUID();
    const turn = history.beginTurn(chatId, turnId, resend.route, resend.model);
    setError(null);
    if (fresh) turn.show(question);

    try {
      const modelStopped =
        resend.route === "local" && state.localServerUrl === null ? await startChosenModel(resend.model) : null;
      if (modelStopped !== null) {
        // Nothing was asked: the question waits with Send again, for once the model is fixed.
        turn.answer({
          id: crypto.randomUUID(),
          role: "assistant",
          text: modelStopWords(modelStopped),
          route: resend.route,
          model: resend.model,
          failure: { kind: "notSent", stopped: false, question, resend },
        });
        return;
      }
      const cloakStopped = await cloakFirst(chatId, resend.route);
      if (cloakStopped !== null) {
        // Nothing was asked: the question waits with Send again, for once Cloak starts.
        turn.answer({
          id: crypto.randomUUID(),
          role: "assistant",
          text: cloakStopped.stop ?? "",
          route: resend.route,
          model: resend.model,
          failure: { kind: "notSent", stopped: cloakStopped.stop === null, question, resend },
        });
        return;
      }
      const resp: ChatTurnResponse = await cloakIpc.sendChatTurn(
        turnRequest(chatId, resend, before, turnId, continued, reviewed),
        turn.write,
      );

      const reply: ChatMessage = {
        id: resp.id,
        role: "assistant",
        text: resp.reply,
        route: resp.route,
        model: resp.model,
        pays: resend.pays,
        blocked: resp.blocked,
        neuralPiiBlocked: resp.neuralPiiBlocked,
        degradedPrivacyReason: resp.degradedPrivacyReason ?? undefined,
        secretKinds: resp.secretKinds,
        entitiesMasked: resp.entitiesMasked,
        costMicroUsd: resp.costMicroUsd,
        tokens: resp.tokens ?? undefined,
        restoredCount: resp.restoredCount,
        nearSignature: resp.nearSignature ?? undefined,
        sentRequest: resp.sentRequest ?? undefined,
        surplusReceipt: resp.surplusReceipt ?? undefined,
        usageReceipt: resp.usageReceipt ?? undefined,
        attestationSummary: resp.attestationSummary,
        citations: resp.citations,
        guarantees: resp.guarantees,
        failure: resp.failure ? { kind: resp.failure, stopped: resp.stopped, question, resend } : undefined,
      };
      turn.answer(reply);
      if (!resp.blocked && !resp.failure) onReplyArrived(chatId, reply);
      // The firewall verdict covers the full request, including attached notes.
      // Keep a refused cloud exchange entirely in memory. Any other question is
      // saved (again on retry, which keeps one copy); a failed reply never is.
      if (!resp.blocked) {
        await turn.save(question);
        if (!resp.failure) await turn.save(reply);
      }
      await onRefreshState();
      if (resp.neuralPiiBlocked) {
        onAnnounce("Smart masking unavailable — nothing was sent");
      } else if (resp.blocked) {
        onAnnounce("Secret blocked before it was sent");
      } else if (resp.stopped) {
        onAnnounce("Stopped");
      } else if (resp.failure) {
        onAnnounce("Request failed");
      }
    } catch (err) {
      setError({ chat: chatId, text: String(err) });
    } finally {
      turn.end();
    }
  };

  /** Venice's or zkAPI's model for a turn when none is listed yet: their list is read first, as on the Mac. */
  const modelForSend = async (listRoute: "venice" | "zkapi"): Promise<string | { stop: string }> => {
    if (listRoute === "venice") {
      try {
        const model = veniceDefault(await loadModels("venice"), state.chatModels.venice, state.veniceAllTiers);
        return model ?? { stop: "Venice lists no private models right now." };
      } catch (err) {
        return { stop: String(err) };
      }
    }
    try {
      const model = zkapiDefault(await loadModels("zkapi"), state.chatModels.zkapi);
      return model ?? { stop: "The service lists no model now. Try again later." };
    } catch {
      return { stop: "Cloak couldn't read zkAPI's models. Try again." };
    }
  };

  /**
   * Runs `text` as a new turn of the agent's chat `chatId`, from the press. Its model requests go
   * through the door, paid as the chat's are; the task is kept as it starts, and its steps and
   * answer once it ends (`Chat.run`, `Agent.run`).
   */
  const runTask = async (chatId: string, taskRoute: "zkapi" | "tempo" | "venice", model: string, text: string) => {
    const turn = history.beginTurn(chatId, crypto.randomUUID(), taskRoute, model, true);
    setError(null);
    const task: ChatMessage = { id: crypto.randomUUID(), role: "user", text, route: taskRoute, model, agent: true };
    turn.show(task);
    const steps: AgentStep[] = [];
    let reworded: string | undefined;
    try {
      const ending = cloakIpc.startAgentTask({ chatId, route: taskRoute, model, task: text }, (update) => {
        if (update.kind === "step") {
          steps.push(update.step);
          turn.step(update.step);
        } else {
          reworded = update.text;
          turn.reworded(update.text);
        }
      });
      // Read below, once the task is kept; Stop reaches it meanwhile.
      ending.catch(() => undefined);
      await turn.save(task);
      const end = await ending;
      const reply: ChatMessage = {
        id: crypto.randomUUID(),
        role: "assistant",
        text: end.kind === "answered" ? end.answer : "",
        route: taskRoute,
        model,
        steps,
        reworded,
      };
      if (end.kind === "answered") {
        turn.answer(reply);
        onReplyArrived(chatId, reply);
      } else {
        turn.answer({ ...reply, end });
        onAnnounce(taskEndTitle(end));
      }
      await turn.save(reply);
      // A task that ended may have paid for its model requests.
      await onRefreshState();
    } catch (err) {
      setError({ chat: chatId, text: String(err) });
    } finally {
      turn.end();
    }
  };

  /**
   * The model a turn from the box goes with: the one chosen, else the first Venice or zkAPI lists. zkAPI's
   * list, and Venice's with Tor on, come through the Sealed VM, so Cloak runs before they are read, as on the Mac.
   */
  const boxModel = async (): Promise<string | { stop: string }> => {
    // Auto-start an installed built-in local model if it stopped (e.g. after app restart or sleep).
    if (route === "local" && stoppedBuiltIn && starting === null) {
      setStarting(stoppedBuiltIn.name);
      try {
        const status = await cloakIpc.startManagedLlama(stoppedBuiltIn.id);
        setManaged(status);
        await onRefreshState();
        return status.modelName ?? (activeModel || stoppedBuiltIn.name);
      } catch (err) {
        return { stop: String(err) };
      } finally {
        setStarting(null);
      }
    }
    if (activeModel !== "" || (route !== "venice" && route !== "zkapi")) return activeModel;
    setReadingModels(true);
    try {
      return await modelForSend(route);
    } finally {
      setReadingModels(false);
    }
  };

  /**
   * After the press in `chatId`, the box emptied: Cloak starts first when the send or run needs it
   * (`Chat.startThen`), then the model is read. A start that is refused, fails or is stopped, or a list
   * that can't be read, sends nothing and puts `back` in the box again, saying why unless Stop ended it
   * (`Chat.swift:1479` `restoreDraft`). Gives the model it goes with.
   */
  const startFromBox = async (chatId: string, task: boolean, back: BoxBack): Promise<string | null> => {
    const model = (await cloakFirst(chatId, route, task)) ?? (await boxModel());
    if (typeof model === "string") return model;
    setPutBack({ chat: chatId, back });
    if (model.stop !== null) setError({ chat: chatId, text: model.stop });
    return null;
  };

  /**
   * Runs the task in the message box, unless running it is certain to stop (`Chat.canSubmit`). The box
   * empties at the press; Cloak starts first when it isn't running, before zkAPI's list is read through
   * it, and a start that stops puts the task back in the box, not run (`Chat.swift:1489`).
   */
  const submitTask = async () => {
    cancelDictation();
    const text = prompt.trim();
    if (!text || busy || runBlock !== null || !hasAgent(route)) return;
    const chatId = chat.id;
    const back = { text, files: draftFiles };
    emptyComposer();
    const model = await startFromBox(chatId, true, back);
    if (model !== null) await runTask(chatId, route, model, text);
  };

  /** Runs a task that ended without an answer again, as a new task, once Cloak is running (`Chat.runAgain`). */
  const runAgain = async (taskRoute: "zkapi" | "tempo" | "venice", model: string, text: string) => {
    const chatId = chat.id;
    const cloakStopped = await cloakFirst(chatId, taskRoute, true);
    if (cloakStopped === null) await runTask(chatId, taskRoute, model, text);
    else if (cloakStopped.stop !== null) setError({ chat: chatId, text: cloakStopped.stop });
  };

  /** The message box as it would go now, or null when there is nothing to send now. */
  const boxDraft = (allowScrubAndSend: boolean): BoxDraft | null => {
    cancelDictation();
    const files = draftFiles;
    if (visionBlocked) return null;
    const defaultPrompt = files.every((f) => f.kind === "audio" || f.kind === "video")
      ? RECORDINGS_ONLY_PROMPT
      : files.every((f) => f.kind === "image" && !f.text)
        ? IMAGES_ONLY_PROMPT
        : ATTACHMENTS_ONLY_PROMPT;
    const trimmed = prompt.trim() || (files.length > 0 ? defaultPrompt : "");
    // A message waits for its files, as on the Mac (`Chat.swift:628`): sent sooner, it would go without them.
    if (!trimmed || busy || attaching > 0) return null;
    return {
      prompt: trimmed,
      text: allowScrubAndSend && preview ? preview.scrubbed : trimmed,
      files,
      allowScrubAndSend,
      back: { text: prompt.trim(), files },
    };
  };

  /** The turn `box` makes with `model`. */
  const draftTurn = (box: BoxDraft, model: string): DraftTurn => {
    const pays = route === "venice" ? venicePays : undefined;
    return {
      question: {
        id: crypto.randomUUID(),
        role: "user",
        text: box.text,
        route,
        model,
        pays,
        attachments: box.files.length > 0 ? box.files.map(holdAttachment) : undefined,
      },
      resend: {
        route,
        model,
        prompt: box.prompt,
        wording: { kind: "asWritten" },
        allowScrubAndSend: box.allowScrubAndSend,
        attachments: box.files,
        pays,
      },
    };
  };

  /** Empties the message box once its message goes. */
  const emptyComposer = () => {
    setPrompt("");
    setPreview(null);
    setSentCount((n) => n + 1);
  };

  /** `turn` as it goes alone to a new chat: paid as a new Venice chat is, not as the one it left. */
  const asNewChat = <T extends DraftTurn>(turn: T): T => {
    const pays = turn.resend.route === "venice" ? state.venicePays : undefined;
    return { ...turn, question: { ...turn.question, pays }, resend: { ...turn.resend, pays } };
  };

  /** Sends `draft` as written in `chatId`, after that chat's whole transcript; `fresh` when it is a new thread. */
  const askDraft = (chatId: string, fresh: boolean, draft: DraftTurn, reviewed?: string) => {
    const turn = fresh ? asNewChat(draft) : draft;
    const now = history.current(chatId);
    if (!now) return;
    void ask(chatId, turn.resend, turn.question, now.messages, true, now.continuedFrom !== null, fresh ? undefined : reviewed);
  };

  /**
   * Sends a message to `to` with `go`, first asking where it goes when the chat's answered turns went to
   * another provider (`Chat.swift:1046`): `go` takes the chat it is sent in, `fresh` when that is a new thread.
   */
  const send = (to: DoorRoute, go: (chatId: string, fresh: boolean) => void) => {
    const from = messages.at(-1)?.route;
    // Each answered turn is a question and its reply.
    const turns = earlierMessages(messages, false).length / 2;
    if (from !== undefined && from !== to && turns > 0) setSwitching({ to, from, turns, go });
    else go(chat.id, false);
  };

  /** Start New Thread: the message goes alone to a new chat on the new provider (`Chat.swift:1082`). */
  const startThread = () => {
    const held = switching;
    setSwitching(null);
    if (!held) return;
    const opened = history.newChat();
    if (opened === null) return;
    history.setAgentOn(false);
    setPickedRoute(held.to);
    held.go(opened, true);
  };

  /** Send All Thread Context: the whole chat goes to the new provider, through the Privacy Shield like every turn (`Chat.swift:1067`). */
  const shareThread = () => {
    const held = switching;
    setSwitching(null);
    held?.go(chat.id, false);
  };

  const closeSwitch = useCallback(() => setSwitching(null), []);
  const switchTo = switching ? DOOR_ROUTE_META[switching.to].shortLabel : "";
  const switchFrom = switching ? DOOR_ROUTE_META[switching.from].shortLabel : "";

  /** Cancel on a rewrite under way, in whichever chat it is (`Chat.cancel`). */
  const cancelRewrite = (id: string | undefined) => {
    if (id) cloakIpc.cancelReword(id).catch((err) => setError({ chat: chat.id, text: String(err) }));
  };

  /** Rewords `original` in `chatId` on this PC, the one rewrite at a time; Cancel, Pause, Stop and Quit end it with a stop (`Chat.start`). */
  const rewordIn = async (chatId: string, to: DoorRoute, original: string, again: boolean): Promise<RewordOutcomeDto> => {
    const id = crypto.randomUUID();
    history.reword(chatId, { rewording: { id, route: to, original, started: Date.now(), again }, stop: null });
    try {
      return await cloakIpc.rewordTexts(id, [original]);
    } catch (err) {
      return { outcome: "stopped", reason: "refused", title: "Couldn't rewrite this prompt.", detail: String(err) };
    } finally {
      history.reword(chatId, { rewording: null });
    }
  };

  /**
   * Rewords the new message `draft` in `chatId`. Reworded, it waits for its own Send, or with `sends`
   * (Review off) goes at once; stopped, it is never sent and goes back to the box as written (`Chat.reword`).
   */
  const rewordNew = async (chatId: string, draft: DraftTurn, back: NonNullable<RewordStop["back"]>, sends: boolean) => {
    const outcome = await rewordIn(chatId, draft.resend.route, draft.resend.prompt, false);
    if (!history.current(chatId)) return;
    if (outcome.outcome === "stopped") {
      const detail = stopDetail("Your message is back in the box.", outcome.detail);
      history.reword(chatId, { stop: { title: outcome.title, detail, back, again: false } });
      return;
    }
    const unsent: UnsentTurn = { ...draft, reworded: outcome.texts[0] };
    if (sends) sendWaiting(chatId, unsent, { kind: "reworded", text: unsent.reworded });
    else history.reword(chatId, { unsent });
  };

  /** Reword again on the waiting message, from what was written; a stop leaves the message as it was (`Chat.reword(_:in:)`). */
  const rewordAgain = async (chatId: string, unsent: UnsentTurn) => {
    const outcome = await rewordIn(chatId, unsent.resend.route, unsent.resend.prompt, true);
    const now = history.current(chatId)?.unsent;
    if (!now) return;
    if (outcome.outcome === "stopped") {
      const detail = stopDetail("The message is as it was.", outcome.detail);
      history.reword(chatId, { stop: { title: outcome.title, detail, back: null, again: true } });
    } else {
      history.reword(chatId, { unsent: { ...now, reworded: outcome.texts[0] } });
    }
  };

  /** Sends the waiting message `unsent` in `chatId` with `wording`, after that chat's whole transcript (`Chat.send`). */
  const sendWaiting = (chatId: string, unsent: UnsentTurn, wording: TurnWording, reviewed?: string) => {
    history.reword(chatId, { unsent: null, stop: null });
    const now = history.current(chatId);
    if (!now) return;
    // Sent as written, it is shown with its Original alone (`Chat.sendOriginal`).
    const question = wording.kind === "reworded" ? { ...unsent.question, reworded: wording.text.trim() } : unsent.question;
    void ask(chatId, { ...unsent.resend, wording }, question, now.messages, true, now.continuedFrom !== null, reviewed);
  };

  /** Send, or Send Original Text, on the open chat's waiting message; to a new thread it moves there (`Chat.confirmProviderSwitchNewThread`). */
  const sendUnsent = (wording: TurnWording, reviewed?: string) => {
    const unsent = chat.unsent;
    if (!unsent) return;
    const left = chat.id;
    send(unsent.resend.route, (chatId, fresh) => {
      if (!fresh) return sendWaiting(chatId, unsent, wording, reviewed);
      history.reword(left, { unsent: null, stop: null });
      sendWaiting(chatId, asNewChat(unsent), wording);
    });
  };

  /**
   * Send in the message box. In a chat that rewords, the message is reworded on this PC first and never
   * goes as written: with Review on it then waits for its own Send, else it goes once reworded (`Chat.submit`).
   */
  const sendTurn = (allowScrubAndSend: boolean) => {
    if (boxHeld) return;
    const box = boxDraft(allowScrubAndSend);
    if (!box) return;
    // The box empties at the press; Cloak starts first when the message needs it (`Chat.submit`).
    const go = async (chatId: string, fresh: boolean) => {
      emptyComposer();
      const model = await startFromBox(chatId, false, box.back);
      if (model === null) return;
      const draft = draftTurn(box, model);
      if (!rewordsHere) askDraft(chatId, fresh, draft);
      else void rewordNew(chatId, fresh ? asNewChat(draft) : draft, box.back, !reviewsRewrites);
    };
    // With Review on, the reworded message waits for its own Send, which asks where it goes.
    if (rewordsHere && reviewsRewrites) void go(chat.id, false);
    else send(route, (chatId, fresh) => void go(chatId, fresh));
  };

  /** What `resend` would send, worked out on this PC with nothing sent; a blocked one shows why. */
  const reviewOf = async (resend: ChatResend): Promise<ReadyReview | null> => {
    const result = await cloakIpc.reviewChatTurn(
      turnRequest(chat.id, resend, messages, crypto.randomUUID(), chat.continuedFrom !== null),
    );
    if (result.state === "ready") return result;
    setError({ chat: chat.id, text: result.reason });
    return null;
  };

  /** The request `of` names, the message box or the waiting message as reworded, and how it is sent once reviewed. */
  const toReview = async (of: ReviewOf): Promise<{ resend: ChatResend; send: (fingerprint: string) => void } | null> => {
    if (of === "unsent") {
      const unsent = chat.unsent;
      if (!unsent) return null;
      const wording: TurnWording = { kind: "reworded", text: unsent.reworded };
      return { resend: { ...unsent.resend, wording }, send: (fingerprint) => sendUnsent(wording, fingerprint) };
    }
    const box = boxDraft(false);
    if (!box) return null;
    // With no model chosen, zkAPI's list, and Venice's with Tor on, are read through the Sealed VM, so Cloak starts first.
    const listed = activeModel === "" && (route === "venice" || route === "zkapi");
    const model = (listed ? await cloakFirst(chat.id, route) : null) ?? (await boxModel());
    if (typeof model !== "string") {
      if (model.stop !== null) setError({ chat: chat.id, text: model.stop });
      return null;
    }
    const draft = draftTurn(box, model);
    return {
      resend: draft.resend,
      send: (fingerprint) =>
        send(route, (chatId, fresh) => {
          emptyComposer();
          askDraft(chatId, fresh, draft, fingerprint);
        }),
    };
  };

  /** Opens, or refreshes, the review of the message box or of the waiting message (`Chat.swift:1904`). */
  const openReview = async (of: ReviewOf) => {
    setReviewBusy(true);
    try {
      const turn = await toReview(of);
      const ready = turn && (await reviewOf(turn.resend));
      setReview(ready ? { of, ready, stale: false } : null);
    } catch (err) {
      setReview(null);
      setError({ chat: chat.id, text: String(err) });
    } finally {
      setReviewBusy(false);
    }
  };

  /** Sends the reviewed request only while it still matches what was shown; otherwise shows the new one (`Chat.swift:1948`). */
  const sendReviewed = async () => {
    if (!review) return;
    setReviewBusy(true);
    try {
      const turn = await toReview(review.of);
      const fresh = turn && (await reviewOf(turn.resend));
      if (!turn || !fresh) {
        setReview(null);
      } else if (fresh.fingerprint !== review.ready.fingerprint) {
        setReview({ of: review.of, ready: fresh, stale: true });
      } else {
        setReview(null);
        turn.send(fresh.fingerprint);
      }
    } catch (err) {
      setReview(null);
      setError({ chat: chat.id, text: String(err) });
    } finally {
      setReviewBusy(false);
    }
  };

  /** "Try a cloud model…" on the local answer at `at` (`Chat.swift:1832`). */
  const tryCloud = (at: number) => {
    const question = messages.slice(0, at).reverse().find((m) => m.role === "user");
    if (!question) return;
    setContinuing({
      chatId: chat.id,
      title: chatTitle(chat),
      question: question.text,
      answer: messages[at].text,
      earlierTurns: messages.filter((m) => m.role === "user").length > 1,
      attachments: (question.attachments?.length ?? 0) > 0,
    });
  };

  /** Opens a new cloud chat linked to the local one, with `text` in the message box, then its review (`Chat.swift:1848`). */
  const continueInCloud = (option: ContinueOption, text: string) => {
    const from = continuing;
    setContinuing(null);
    if (!from) return;
    const opened = history.continueChat({ id: from.chatId, title: from.title });
    if (opened === null) return;
    history.setAgentOn(false);
    reviewChat.current = opened;
    setPickedRoute(option.route);
    setPrompt(text);
  };

  // A chat that rewords opens no review of the box: its message is reworded first, and reviewed then.
  const onChatOpened = useEffectEvent(() => {
    if (reviewChat.current !== chat.id) return;
    reviewChat.current = null;
    if (!rewordsHere) void openReview("box");
  });

  useEffect(() => {
    onChatOpened();
  }, [chat.id]);

  /** Puts `back` in the box after what the box holds, so nothing in it is lost; its files join the box's as attached files do. */
  const putInBox = (back: BoxBack) => {
    if (back.text !== "") setPrompt((draft) => (draft.trim() === "" ? back.text : `${draft}\n\n${back.text}`));
    setDrafts((d) => ({
      ...d,
      files: [...d.files.filter((f) => !back.files.some((file) => file.name === f.name)), ...back.files],
    }));
  };

  /** A new message whose rewrite stopped goes back to the box as written once its chat shows (`Chat.giveBack`). */
  const giveBack = useEffectEvent(() => {
    // Read as it is now, so a second run of this effect finds the message already given back.
    const stop = history.current(chat.id)?.stop;
    const back = stop?.back;
    if (!stop || !back) return;
    history.reword(chat.id, { stop: { ...stop, back: null } });
    putInBox(back);
  });

  useEffect(() => {
    giveBack();
  }, [chat.id, chat.stop]);

  /**
   * A send or run whose start stopped goes back to the box it emptied, once that has rendered, while its
   * chat is open and still there (`Chat.swift:1479` `restoreDraft`).
   */
  const restoreDraft = useEffectEvent(() => {
    if (putBack === null) return;
    setPutBack(null);
    if (putBack.chat === chat.id && history.current(chat.id)) putInBox(putBack.back);
  });

  useEffect(() => {
    restoreDraft();
  }, [putBack]);

  /** Asks a failed question again in place: the notice goes, the question stays once. */
  const retry = async (failedId: string, failure: ChatFailure) => {
    history.dismiss(chat.id, failedId);
    await ask(
      chat.id,
      failure.resend,
      failure.question,
      messages.filter((m) => m.id !== failedId),
      false,
      chat.continuedFrom !== null,
    );
  };

  const hasCloudSecrets =
    route !== "local" &&
    state.firewallSnapshot.blockSecrets &&
    (preview?.secretCount ?? 0) > 0;

  /** The Tor switch this provider follows: NEAR has its own, Venice/Surplus/Boundless share one (`ChatView.swift:2620`, `:3827`). */
  const torRule: "nearTor" | "tokenTor" | null =
    route === "near"
      ? "nearTor"
      : route === "venice" || route === "tempo" || route === "surplus"
        ? "tokenTor"
        : null;
  const torOn = torRule !== null && state.firewallSnapshot[torRule];
  const torTip =
    torRule === "nearTor"
      ? torOn
        ? phase3Status?.torState === "running"
          ? "Tor is on for NEAR, so NEAR sees a Tor address, not yours. It's slower. Click to turn it off."
          : "Tor is on for NEAR. Cloak starts when you send and connects through Tor. Click to go direct."
        : "Tor is off for NEAR, so NEAR sees this PC's address. Click to send over Tor."
      : torOn
        ? cloakRunning
          ? `Tor is on, so ${route === "venice" ? "Venice" : route === "surplus" ? "Surplus" : "Boundless"} sees a Tor address, not yours. It's slower. Click to go direct.`
          : "Tor is on. Cloak starts when you send and connects through Tor. Click to go direct."
        : "Tor is off, so it's faster, and the provider sees this PC's address. Click to send over Tor.";

  const threadUsage = useMemo(() => {
    let inputTokens = 0;
    let outputTokens = 0;
    let costMicroUsd = 0;
    for (const m of messages) {
      if (m.role !== "assistant" || m.blocked) continue;
      if (m.tokens) {
        inputTokens += m.tokens.input;
        outputTokens += m.tokens.output;
      }
      if (m.costMicroUsd && m.costMicroUsd > 0) {
        costMicroUsd += m.costMicroUsd;
      }
    }
    return {
      totalTokens: inputTokens + outputTokens,
      costMicroUsd,
    };
  }, [messages]);

  return (
    <div className="flex h-full min-h-0 gap-4">
      <ChatList
        chats={listedChats}
        openId={chat.id}
        newChatOpen={isEmptyChat(chat)}
        busy={history.busy}
        projects={state.projectProfiles}
        activeProjectId={state.activeProjectId}
        exportedTraceIds={exportedTraceIds}
        onSelectProject={(id) => void handleSelectProject(id)}
        onManageProjects={() => setProjectsOpen(true)}
        onNewChat={startNewChat}
        onSelect={history.select}
        onDelete={setDeleting}
      />

      <div className="@container flex min-w-0 flex-1 flex-col gap-4">
        {/* Top Mode & Model Selector Bar: two rows that never wrap, so its height is the same for every provider and model. */}
        <header className="pb-1.5" style={{ borderBottom: "1px solid var(--border-hairline)" }}>
          <div className="flex items-start gap-3">
            {/* Room is kept under the routes for the thin scrollbar a narrow window shows, and around them for the focus ring. */}
            <div
              className="-mx-1 -mt-1 flex h-[42px] min-w-0 flex-1 items-start gap-1.5 overflow-x-auto overflow-y-hidden px-1 pt-1"
              role="group"
              aria-label="Chat execution route"
            >
              {chatModes.map((m) => {
                const selected = route === m.route;
                const opensChat = chatStarted && !selected && !switchesHere(m.route);
                return (
                  <button
                    key={m.route}
                    type="button"
                    disabled={!m.enabled}
                    aria-pressed={selected}
                    title={m.enabled && opensChat ? "Opens a new chat" : m.tooltip}
                    onClick={() => chooseRoute(m.route)}
                    className="inline-flex shrink-0 items-center gap-1.5 whitespace-nowrap rounded-[7px] px-3 py-1.5 text-[12.5px] font-medium cursor-pointer disabled:opacity-45 disabled:cursor-not-allowed"
                    style={
                      selected
                        ? {
                            background: "var(--cta-bg)",
                            color: "var(--cta-text)",
                          }
                        : {
                            background: "var(--bg-card)",
                            border: "1px solid var(--border-hairline)",
                            color: "var(--text-primary)",
                          }
                    }
                  >
                    <span>{m.label}</span>
                    {m.badge && (
                      <span
                        className="rounded px-1.5 py-0.5 text-[10px] font-semibold"
                        style={
                          m.badge === "Live"
                            ? {
                                background: "var(--status-green-bg)",
                                color: "var(--status-green)",
                              }
                            : {
                                background: "var(--bg-hover)",
                                color: "var(--text-muted)",
                              }
                        }
                      >
                        {m.badge}
                      </span>
                    )}
                  </button>
                );
              })}
            </div>

            <div className="flex shrink-0 items-center gap-2">
              {(threadUsage.totalTokens > 0 || threadUsage.costMicroUsd > 0) && (
                <button
                  type="button"
                  onClick={onOpenPrivateCloud}
                  title="Thread usage summary · Open Private Cloud & Cloud Spend Activity"
                  className="inline-flex items-center gap-1.5 rounded-full px-2.5 py-1 text-[11px] font-medium tabular-nums cursor-pointer transition-colors duration-150 hover:bg-[var(--bg-hover)]"
                  style={{
                    background: "var(--bg-card-subtle)",
                    border: "1px solid var(--border-hairline)",
                    color: "var(--text-secondary)",
                  }}
                >
                  {threadUsage.totalTokens > 0 && (
                    <span>{threadUsage.totalTokens.toLocaleString()} tok</span>
                  )}
                  {threadUsage.costMicroUsd > 0 && (
                    <span style={{ color: "var(--text-primary)" }}>
                      {formatMicroUsd(threadUsage.costMicroUsd)}
                    </span>
                  )}
                </button>
              )}
              {route === "near" && nearTraceTurns.length > 0 && (
                <button
                  type="button"
                  disabled={traceBusy}
                  onClick={() => void handleToggleChatTrace()}
                  title={
                    chatTraceExported
                      ? "Remove this chat's exported trace from the Traces folder"
                      : "Export this NEAR chat as a local trace file"
                  }
                  className="cloak-btn-secondary inline-flex items-center gap-1.5"
                >
                  <Download aria-hidden="true" className="h-3.5 w-3.5" />
                  {chatTraceExported ? "Remove Trace" : "Export Trace"}
                </button>
              )}
              <CodingAgentQuickstartButton
                completed={state.completedCodingAgentQuickstart}
                onClick={() => setQuickstartOpen(true)}
              />
              <button
                type="button"
                className="cloak-btn-secondary inline-flex items-center gap-1.5"
                disabled={!chatStarted || history.busy}
                title="Delete this chat"
                onClick={() => setDeleting(chat.id)}
              >
                <Trash2 aria-hidden="true" className="h-3.5 w-3.5" />
                Delete
              </button>
            </div>
          </div>
          {/* One line kept for the model, Suggestions and the model's price or the hint, so the transcript never moves. */}
          <div className="flex items-center gap-3">
            <div className="flex min-w-0 items-center gap-2">
              <Cpu aria-hidden="true" className="h-3.5 w-3.5 shrink-0" style={{ color: "var(--text-muted)" }} />
              <label htmlFor="chat-model-select" className="sr-only">
                Active model
              </label>
              {/* One width for every model; a long name ends in an ellipsis and shows whole on hover. */}
              <select
                ref={modelSelectRef}
                id="chat-model-select"
                value={activeChoice?.key ?? ""}
                aria-describedby="chat-model-hint"
                title={activeChoice?.label}
                disabled={starting !== null || cloakStart !== null}
                onFocus={() => onModelsShown()}
                onChange={(e) => void handleModelChange(e.target.value)}
                className="cloak-input w-[260px] min-w-0 truncate py-1 text-[12px]"
              >
                {picker.status !== null && (
                  <option value="" disabled>
                    {picker.status}
                  </option>
                )}
                {unlistedChoice && <option value={unlistedChoice.key}>{unlistedChoice.label}</option>}
                {picker.rows.map((c) => (
                  <option key={c.key} value={c.key} title={c.detail}>
                    {c.label}
                  </option>
                ))}
                {picker.red.length > 0 && (
                  <optgroup label="NEAR AI Red">
                    {picker.red.map((c) => (
                      <option key={c.key} value={c.key} title={c.detail}>
                        {c.label}
                      </option>
                    ))}
                  </optgroup>
                )}
                {picker.note !== null && (
                  <option value="" disabled>
                    {picker.note}
                  </option>
                )}
              </select>
              {route === "surplus" && (
                <input
                  type="search"
                  aria-label="Filter Surplus models"
                  value={surplusFilter}
                  onChange={(e) => setSurplusFilter(e.target.value)}
                  placeholder="Search models…"
                  className="cloak-input w-[150px] py-1 text-[11.5px]"
                />
              )}
            </div>
            {state.securityProfile === "privateCloud" && (
              <button
                type="button"
                aria-haspopup="dialog"
                onClick={openSuggestions}
                className="inline-flex shrink-0 items-center gap-1 text-[11.5px] font-medium leading-4 cursor-pointer hover:underline"
                style={{ color: "var(--text-secondary)" }}
              >
                <Sparkles aria-hidden="true" className="h-3 w-3" />
                Suggestions
              </button>
            )}
            <p
              id="chat-model-hint"
              className="min-w-0 flex-1 truncate text-right text-[11.5px] leading-4"
              style={{ color: "var(--text-muted)" }}
            >
              {starting !== null
                ? `Starting ${starting}…`
                : chatModel !== undefined
                  ? `Choosing a different model starts a new chat with ${DOOR_ROUTE_META[route].label}.`
                  : activeChoice?.detail}
            </p>
          </div>
        </header>

        {/* Main Split: Transcript + Active Guarantees Rail. Narrow, the rail sits below and the area scrolls. */}
        <div className="grid min-h-0 flex-1 grid-rows-[100%_auto] gap-4 overflow-y-auto overscroll-contain @3xl:grid-cols-[1fr_256px] @3xl:grid-rows-1">
          {/* Left: Transcript & Composer */}
          <div className="flex min-h-0 flex-col gap-3">
            <div
              className="cloak-card flex-1 overflow-y-auto overscroll-contain p-4 space-y-3"
              aria-label="Conversation transcript"
            >
              {chat.continuedFrom && (
                <LinkedNote
                  link={chat.continuedFrom}
                  onOpen={
                    history.chats.some((c) => c.id === chat.continuedFrom?.id)
                      ? () => chat.continuedFrom && history.select(chat.continuedFrom.id)
                      : null
                  }
                />
              )}
              {!chatStarted ? (
                <div
                  className={`flex flex-col items-center justify-center py-8 text-center space-y-4 ${chat.continuedFrom ? "" : "h-full"}`}
                >
                  <CloakTileLogo size={40} />
                  <div className="space-y-1 max-w-md">
                    <h1 className="text-[17px] font-semibold tracking-tight">
                      Private Chat · {DOOR_ROUTE_META[route].label}
                    </h1>
                    <p className="text-[12.5px]" style={{ color: "var(--text-secondary)" }}>
                      {route === "local"
                        ? `Local on this ${deviceNoun(state.platform)}.`
                        : `Privacy Shield checks every message on this ${deviceNoun(state.platform)} before it is sent.`}
                    </p>
                  </div>
                  <div className="flex flex-wrap justify-center gap-2 max-w-lg">
                    {starterPromptsFor(state.platform).map((item) => (
                      <button
                        key={item.label}
                        type="button"
                        onClick={() => setPrompt(item.prompt)}
                        className="cloak-btn-secondary text-[12px]"
                      >
                        {item.label}
                      </button>
                    ))}
                  </div>
                </div>
              ) : (
                <>
                  {agentChat ? messages.map((msg, i) => {
                    // Each task shows with the reply that ended it.
                    if (msg.role !== "user") return null;
                    const next = messages[i + 1];
                    const reply = next?.role === "assistant" ? next : null;
                    const newest = i === lastTask;
                    return (
                      <TaskCard
                        key={msg.id}
                        task={msg}
                        reply={reply}
                        running={newest && reply === null && chat.pending?.steps ? chat.pending : null}
                        newest={newest}
                        block={runBlock}
                        busy={busy}
                        answerTools={
                          reply && (
                            <ReadAloudButton
                              reading={readingId === reply.id}
                              onClick={() =>
                                toggleReading(reply.id, reply.text).catch((err) =>
                                  setError({ chat: chat.id, text: String(err) }),
                                )
                              }
                            />
                          )
                        }
                        onStop={stopTurn}
                        onRunAgain={() => {
                          if (hasAgent(msg.route)) void runAgain(msg.route, msg.model, msg.text);
                        }}
                      />
                    );
                  }) : messages.map((msg, i) => msg.failure ? (
                    <FailedReply
                      key={msg.id}
                      msg={msg}
                      failure={msg.failure}
                      newest={i === messages.length - 1}
                      busy={busy}
                      onRetry={(failure) => void retry(msg.id, failure)}
                      onDismiss={() => history.dismiss(chat.id, msg.id)}
                      onShowSent={() => setSentFor(msg.sentRequest?.turnId ?? null)}
                    />
                  ) : (
                    <article
                      key={msg.id}
                      aria-label={msg.role === "user" ? "Your message" : "Assistant reply"}
                      className={`rounded-[9px] p-3.5 space-y-2 ${
                        msg.role === "user" ? "ml-10" : "mr-6"
                      }`}
                      style={
                        msg.blocked
                          ? {
                              background: "var(--status-red-bg)",
                              border: "1px solid var(--status-red-border)",
                            }
                          : msg.role === "user"
                            ? {
                                background: "var(--bg-card-subtle)",
                                border: "1px solid var(--border-strong)",
                              }
                            : {
                                background: "var(--bg-card)",
                                border: msg.nearSignature
                                  ? signatureBorder(msg.nearSignature)
                                  : "1px solid var(--border-hairline)",
                              }
                      }
                    >
                      <div className="flex flex-wrap items-center justify-between gap-2 text-[11.5px]">
                        <span className="font-semibold">
                          {msg.role === "user" ? "You" : `${DOOR_ROUTE_META[msg.route].label} · ${msg.model}`}
                        </span>
                        {msg.role === "assistant" && (
                          <div className="flex flex-wrap items-center gap-1.5">
                            {msg.route === "local" && !msg.blocked && continueOptions.length > 0 && (
                              <button
                                type="button"
                                title="Open a linked cloud chat and review the exact outgoing request before sending. Local files and notes stay on this PC."
                                onClick={() => tryCloud(i)}
                                className="inline-flex items-center gap-1 rounded-full px-2 py-0.5 text-[11px] font-medium cursor-pointer transition-colors duration-150 hover:bg-[var(--bg-active)]"
                                style={{ background: "var(--bg-hover)", color: "var(--text-secondary)" }}
                              >
                                <Cloud aria-hidden="true" className="h-3 w-3" />
                                Try a cloud model…
                              </button>
                            )}
                            {msg.sentRequest && (
                              <SentButton onClick={() => setSentFor(msg.sentRequest?.turnId ?? null)} />
                            )}
                            {msg.restoredCount !== undefined && msg.restoredCount > 0 && (
                              <span
                                className="inline-flex items-center gap-1 font-medium"
                                style={{ color: "var(--text-muted)" }}
                                title={`Cloak restored ${msg.restoredCount} recognized ${msg.restoredCount === 1 ? "placeholder" : "placeholders"} on this PC in this reply.`}
                              >
                                <Undo2 aria-hidden="true" className="h-3 w-3" />
                                Names restored
                              </span>
                            )}
                            {!msg.blocked && (
                              <ReadAloudButton
                                reading={readingId === msg.id}
                                onClick={() =>
                                  toggleReading(msg.id, msg.text).catch((err) =>
                                    setError({ chat: chat.id, text: String(err) }),
                                  )
                                }
                              />
                            )}
                            {msg.blocked ? (
                              <StatusPill
                                tone="red"
                                icon={<ShieldAlert aria-hidden="true" className="h-3 w-3" />}
                              >
                                Blocked before send
                              </StatusPill>
                            ) : msg.degradedPrivacyReason ? (
                              <StatusPill
                                tone="amber"
                                icon={<TriangleAlert aria-hidden="true" className="h-3 w-3" />}
                              >
                                Regex-only
                              </StatusPill>
                            ) : (
                              <StatusPill
                                tone="green"
                                icon={<ShieldCheck aria-hidden="true" className="h-3 w-3" />}
                              >
                                {msg.route === "local" ? "On-device" : "Scrubbed"}
                              </StatusPill>
                            )}
                            {msg.costMicroUsd !== undefined && msg.costMicroUsd > 0 && (
                              <span
                                className="tabular-nums"
                                style={{ color: "var(--text-muted)" }}
                              >
                                {formatMicroUsd(msg.costMicroUsd)}
                              </span>
                            )}
                            {msg.tokens && <TokenMark tokens={msg.tokens} />}
                          </div>
                        )}
                      </div>

                      {msg.role === "assistant" ? (
                        <AnswerText text={msg.text} />
                      ) : msg.reworded !== undefined ? (
                        <WordingPanes original={msg.text} rewritten={<MessageText text={msg.reworded} />} />
                      ) : (
                        <MessageText text={msg.text} />
                      )}

                      {msg.attachments && msg.attachments.length > 0 && (
                        <div className="flex flex-wrap gap-1.5">
                          {msg.attachments.map((file) => (
                            <AttachmentChip
                              key={file.id}
                              name={file.name}
                              truncated={file.truncated}
                              kind={file.kind}
                              detail={file.detail}
                              file={heldAttachment(file.id)}
                            />
                          ))}
                        </div>
                      )}

                      {msg.nearSignature && <SignatureLine signature={msg.nearSignature} answer={msg.text} />}
                      {msg.surplusReceipt && (
                        <SurplusReceiptLine receipt={msg.surplusReceipt} onAnnounce={onAnnounce} />
                      )}

                      {msg.attestationSummary && (
                        <div
                          className="flex items-center gap-1.5 rounded-[6px] px-2.5 py-1.5 text-[11.5px]"
                          style={{
                            background: "var(--status-green-bg)",
                            border: "1px solid var(--status-green-border)",
                            color: "var(--status-green)",
                          }}
                        >
                          <ShieldCheck aria-hidden="true" className="h-3.5 w-3.5 shrink-0" />
                          <span className="font-medium">{msg.attestationSummary}</span>
                        </div>
                      )}

                      {msg.citations && msg.citations.length > 0 && (
                        <div className="space-y-1.5 pt-1">
                          <div className="flex flex-wrap items-center gap-1.5">
                            <span
                              className="inline-flex items-center gap-1 text-[11px] font-medium"
                              style={{ color: "var(--text-muted)" }}
                            >
                              <BookOpen aria-hidden="true" className="h-3 w-3" />
                              Sources:
                            </span>
                            {msg.citations.map((cit, i) => {
                              const key = `${msg.id}-cit-${i}`;
                              const isOpen = Boolean(expandedCitations[key]);
                              return (
                                <button
                                  key={key}
                                  type="button"
                                  aria-expanded={isOpen}
                                  onClick={() =>
                                    setExpandedCitations((prev) => ({
                                      ...prev,
                                      [key]: !prev[key],
                                    }))
                                  }
                                  className="font-mono-cloak inline-flex items-center gap-1 rounded-full px-2.5 py-0.5 text-[11px] font-medium cursor-pointer transition-colors duration-150"
                                  style={{
                                    background: isOpen
                                      ? "var(--bg-active)"
                                      : "var(--bg-card-subtle)",
                                    border: "1px solid var(--border-strong)",
                                    color: "var(--text-primary)",
                                  }}
                                >
                                  <span>
                                    {cit.relativePath}#{cit.citation}
                                  </span>
                                  <ChevronDown
                                    aria-hidden="true"
                                    className="h-3 w-3 transition-transform duration-150 ease-[var(--ease-out)] cloak-reduce-no-transform"
                                    style={{
                                      transform: isOpen ? "rotate(180deg)" : "rotate(0deg)",
                                    }}
                                  />
                                </button>
                              );
                            })}
                          </div>

                          {msg.citations.map((cit, i) => {
                            const key = `${msg.id}-cit-${i}`;
                            if (!expandedCitations[key]) return null;
                            return (
                              <div
                                key={`${key}-snippet`}
                                className="rounded-[7px] px-3 py-2 text-[12px] space-y-1"
                                style={{
                                  background: "var(--bg-card-subtle)",
                                  border: "1px solid var(--border-hairline)",
                                }}
                              >
                                <p
                                  className="font-mono-cloak text-[11px] font-semibold"
                                  style={{ color: "var(--text-muted)" }}
                                >
                                  {cit.relativePath} · {cit.citation}
                                </p>
                                <p style={{ color: "var(--text-secondary)" }}>
                                  {cit.snippet}
                                </p>
                              </div>
                            );
                          })}
                        </div>
                      )}

                      {msg.guarantees && msg.guarantees.length > 0 && (
                        <div className="flex flex-wrap gap-1.5 pt-1">
                          {msg.guarantees.map((g) => (
                            <span
                              key={g}
                              className="rounded-full px-2 py-0.5 text-[11px]"
                              style={{
                                background: "var(--bg-hover)",
                                color: "var(--text-secondary)",
                              }}
                            >
                              {g}
                            </span>
                          ))}
                        </div>
                      )}
                    </article>
                  ))}
                  {chat.pending && !chat.pending.steps && chat.pending.text !== "" && (
                    <article
                      aria-label="Assistant reply"
                      aria-busy="true"
                      className="mr-6 rounded-[9px] p-3.5 space-y-2"
                      style={{ background: "var(--bg-card)", border: "1px solid var(--border-hairline)" }}
                    >
                      <div className="text-[11.5px] font-semibold">
                        {DOOR_ROUTE_META[chat.pending.route].label} · {chat.pending.model}
                      </div>
                      <AnswerText text={chat.pending.text} />
                    </article>
                  )}
                  {chat.pending && !chat.pending.steps && (
                    <PendingTurnRow
                      key={chat.pending.turnId}
                      pending={chat.pending}
                      cloakStarted={cloakStart?.chat === chat.id ? cloakStart.started : null}
                      onShowSent={() => setSentFor(chat.pending?.turnId ?? null)}
                    />
                  )}
                  {/* A new message while it is reworded on this PC (`PendingCard`, `ChatView.swift:2053`). */}
                  {chat.rewording && !chat.rewording.again && (
                    <article
                      aria-label="Your message"
                      aria-busy="true"
                      className="ml-10 rounded-[9px] p-3.5 space-y-2"
                      style={{ background: "var(--bg-card-subtle)", border: "1px solid var(--border-strong)" }}
                    >
                      <div className="text-[11.5px] font-semibold">You</div>
                      <Pane title="Original">
                        <MessageText text={chat.rewording.original} />
                      </Pane>
                      <RewritingRow started={chat.rewording.started} onCancel={() => cancelRewrite(chat.rewording?.id)} />
                    </article>
                  )}
                  {/* The message reworded and waiting for its own Send, the rewritten text editable until then (`TurnCard`, `ChatView.swift:1306`). */}
                  {chat.unsent && (
                    <article
                      aria-label="Your message, not sent"
                      className="ml-10 rounded-[9px] p-3.5 space-y-3"
                      style={{ background: "var(--bg-card-subtle)", border: "1px solid var(--border-strong)" }}
                    >
                      <div className="flex items-center justify-between gap-2 text-[11.5px]">
                        <span className="font-semibold">You</span>
                        <div className="flex items-center gap-1.5">
                          <StatusPill tone="amber" icon={<PencilLine aria-hidden="true" className="h-3 w-3" />}>
                            Not sent
                          </StatusPill>
                          <button
                            type="button"
                            aria-label="Discard"
                            title="Discard"
                            disabled={chat.rewording !== null}
                            onClick={() => history.reword(chat.id, { unsent: null, stop: null })}
                            className="inline-flex h-6 w-6 items-center justify-center rounded-[6px] cursor-pointer transition-colors duration-150 hover:bg-[var(--bg-active)] disabled:cursor-not-allowed disabled:opacity-45"
                            style={{ color: "var(--text-muted)" }}
                          >
                            <X aria-hidden="true" className="h-3.5 w-3.5" />
                          </button>
                        </div>
                      </div>
                      <WordingPanes
                        original={chat.unsent.question.text}
                        rewritten={
                          <textarea
                            aria-label="Rewritten"
                            rows={4}
                            value={chat.unsent.reworded}
                            readOnly={chat.rewording !== null || sending}
                            onChange={(e) => {
                              const unsent = chat.unsent;
                              if (unsent) history.reword(chat.id, { unsent: { ...unsent, reworded: e.target.value } });
                            }}
                            className="cloak-input w-full resize-y text-[13px] leading-relaxed"
                          />
                        }
                      />
                      {chat.unsent.question.attachments && chat.unsent.question.attachments.length > 0 && (
                        <div className="flex flex-wrap gap-1.5">
                          {chat.unsent.question.attachments.map((file) => (
                            <AttachmentChip
                              key={file.id}
                              name={file.name}
                              truncated={file.truncated}
                              kind={file.kind}
                              detail={file.detail}
                              file={heldAttachment(file.id)}
                            />
                          ))}
                        </div>
                      )}
                      {chat.stop?.again && (
                        <RewordNotice stop={chat.stop} onDismiss={() => history.reword(chat.id, { stop: null })} />
                      )}
                      {chat.rewording?.again ? (
                        <RewritingRow started={chat.rewording.started} onCancel={() => cancelRewrite(chat.rewording?.id)} />
                      ) : (
                        <div className="flex flex-wrap items-center gap-2">
                          <button
                            type="button"
                            aria-label="Rewrite"
                            title="Rewrite"
                            disabled={rewordingChat !== undefined || !canReword || busy}
                            onClick={() => {
                              const unsent = chat.unsent;
                              if (unsent) void rewordAgain(chat.id, unsent);
                            }}
                            className="cloak-btn-secondary inline-flex items-center justify-center px-2"
                          >
                            <PencilLine aria-hidden="true" className="h-3.5 w-3.5" />
                          </button>
                          <button
                            type="button"
                            aria-label="Review cloud request"
                            title="Review cloud request"
                            disabled={busy || reviewBusy}
                            onClick={() => void openReview("unsent")}
                            className="cloak-btn-secondary inline-flex items-center justify-center px-2"
                          >
                            <Eye aria-hidden="true" className="h-3.5 w-3.5" />
                          </button>
                          {(rewordLocked || chat.unsent.reworded.trim() === "") && (
                            <span className="ml-auto text-[12px]" style={{ color: "var(--text-secondary)" }}>
                              {rewordLocked ? lockWords : "Reword it to send."}
                            </span>
                          )}
                          <div className={`flex items-stretch ${rewordLocked || chat.unsent.reworded.trim() === "" ? "" : "ml-auto"}`}>
                            <button
                              type="button"
                              disabled={chat.unsent.reworded.trim() === "" || busy}
                              onClick={() => {
                                const unsent = chat.unsent;
                                if (unsent) sendUnsent({ kind: "reworded", text: unsent.reworded });
                              }}
                              className="cloak-btn-primary inline-flex items-center gap-1.5"
                              style={rewordLocked ? undefined : { borderTopRightRadius: 0, borderBottomRightRadius: 0 }}
                            >
                              <Send aria-hidden="true" className="h-3.5 w-3.5" />
                              Send
                            </button>
                            {!rewordLocked && (
                              <SendOptions
                                blocked={busy}
                                neverReword={neverReword}
                                onSendOriginal={() => sendUnsent({ kind: "original" })}
                                onNeverReword={(on) => void onUpdateRule({ rewriteMode: on ? "off" : "automatic" })}
                              />
                            )}
                          </div>
                        </div>
                      )}
                    </article>
                  )}
                  <div ref={endRef} />
                </>
              )}
            </div>

            {preview && (preview.secretCount > 0 || preview.entityCount > 0) && (
              <div
                role="status"
                className="rounded-[9px] p-3 space-y-2 text-[12px]"
                style={
                  preview.secretCount > 0
                    ? {
                        background: "var(--status-red-bg)",
                        border: "1px solid var(--status-red-border)",
                      }
                    : {
                        background: "var(--status-amber-bg)",
                        border: "1px solid var(--status-amber-border)",
                      }
                }
              >
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="flex items-center gap-1.5 font-semibold">
                    {preview.secretCount > 0 ? (
                      <ShieldAlert
                        aria-hidden="true"
                        className="h-4 w-4 shrink-0"
                        style={{ color: "var(--status-red)" }}
                      />
                    ) : (
                      <Sparkles
                        aria-hidden="true"
                        className="h-4 w-4 shrink-0"
                        style={{ color: "var(--status-amber)" }}
                      />
                    )}
                    <span>
                      {preview.secretCount > 0
                        ? `Live Privacy Shield: ${plural(preview.secretCount, "secret", "secrets")} detected (${preview.secretKinds.join(", ")})`
                        : `Live Privacy Shield: ${plural(preview.entityCount, "personal detail", "personal details")} will be masked`}
                    </span>
                  </div>
                  <button
                    type="button"
                    onClick={() => {
                      setPrompt(preview.scrubbed);
                      onAnnounce("Scrubbed prompt in place");
                    }}
                    className="cloak-btn-secondary inline-flex items-center gap-1 text-[11.5px]"
                  >
                    <Eraser aria-hidden="true" className="h-3 w-3" />
                    Apply scrub
                  </button>
                </div>
                <p
                  className="font-mono-cloak rounded-[6px] px-2.5 py-1.5 text-[11.5px] break-words"
                  style={{
                    background: "var(--bg-card)",
                    border: "1px solid var(--border-hairline)",
                  }}
                >
                  {preview.scrubbed}
                </p>
              </div>
            )}

            {/* A local model that could not start, with its one fix (the Mac's waiting row). */}
            {modelStop && (
              <div
                className="flex items-center gap-2 rounded-[8px] px-3 py-2 text-[12.5px]"
                style={{ background: "var(--bg-card-subtle)", border: "1px solid var(--border-hairline)" }}
              >
                <TriangleAlert aria-hidden="true" className="h-3.5 w-3.5 shrink-0" style={{ color: "var(--status-amber)" }} />
                <p className="min-w-0 flex-1 truncate" title={modelStopWords(modelStop)}>
                  {modelStopWords(modelStop)}
                </p>
                <button
                  type="button"
                  onClick={() => {
                    // Download Model, and a download under way, open Local Models, where it runs.
                    if (modelStop.fix === "download" || downloading.has(modelStop.modelId)) {
                      onOpenLocalModels();
                      return;
                    }
                    void cloakIpc
                      .downloadGgufModel(modelStop.modelId)
                      .catch((err) => setError({ chat: chat.id, text: String(err) }));
                  }}
                  className="cloak-btn-primary shrink-0"
                >
                  {modelFixTitle(modelStop.fix, downloading.has(modelStop.modelId))}
                </button>
              </div>
            )}

            {/* A new message whose rewrite stopped, now back in the box (`ChatView.swift:2223`). */}
            {chat.stop && !chat.stop.again && (
              <RewordNotice stop={chat.stop} onDismiss={() => history.reword(chat.id, { stop: null })} />
            )}

            {/* Cloak starting for a send or a run, in whichever chat is open, with Stop (`ChatView.swift:2231`). */}
            {cloakStart && (
              <div
                className="flex items-center gap-2 rounded-[8px] px-3 py-2 text-[12.5px]"
                style={{ background: "var(--bg-card-subtle)", border: "1px solid var(--border-hairline)" }}
              >
                <LoaderCircle aria-hidden="true" className="h-3.5 w-3.5 shrink-0 animate-spin" style={{ color: "var(--text-secondary)" }} />
                <span role="status" className="font-medium">
                  Starting Cloak…
                </span>
                <Elapsed since={cloakStart.started} />
                <button type="button" onClick={() => cloakStart.stop.abort()} className="cloak-btn-secondary ml-auto shrink-0">
                  Stop
                </button>
              </div>
            )}

            {/* One model on this PC rewords one message at a time (`RewordingElsewhere`, `ChatView.swift:4477`). */}
            {rewordsElsewhere && (
              <div
                className="flex items-center gap-2 rounded-[8px] px-3 py-2 text-[12.5px]"
                style={{ background: "var(--bg-card-subtle)", border: "1px solid var(--border-hairline)" }}
              >
                <PencilLine aria-hidden="true" className="h-3.5 w-3.5 shrink-0" style={{ color: "var(--text-secondary)" }} />
                <p className="min-w-0 flex-1">Another chat is rewriting a prompt.</p>
                <button
                  type="button"
                  title="Cancel the other chat's prompt rewrite"
                  onClick={() => cancelRewrite(rewordingChat?.rewording?.id)}
                  className="cloak-btn-secondary shrink-0"
                >
                  Cancel
                </button>
              </div>
            )}

            {/* Rewording is on and the model can't reword here: nothing goes as written, and Local Models is the fix. */}
            {rewordNeed !== null && (
              <div
                role="status"
                className="flex items-center gap-2 rounded-[8px] px-3 py-2 text-[12.5px]"
                style={{ background: "var(--status-amber-bg)", border: "1px solid var(--status-amber-border)" }}
              >
                <TriangleAlert aria-hidden="true" className="h-3.5 w-3.5 shrink-0" style={{ color: "var(--status-amber)" }} />
                <p className="min-w-0 flex-1">{rewordNeed}</p>
                <button type="button" onClick={onOpenLocalModels} className="cloak-btn-primary shrink-0">
                  Local Models…
                </button>
              </div>
            )}

            {error?.chat === chat.id && (
              <p role="alert" className="text-[12.5px]" style={{ color: "var(--status-red)" }}>
                {error.text}
              </p>
            )}

            <form
              ref={composerFormRef}
              onSubmit={(e) => {
                e.preventDefault();
                void (agentChat ? submitTask() : sendTurn(false));
              }}
              className="cloak-card relative p-3 space-y-2.5"
              style={dropping ? { borderColor: "var(--status-blue)", boxShadow: "0 0 0 1px var(--status-blue)" } : undefined}
            >
              {dropping && (
                <div
                  className="pointer-events-none absolute inset-0 z-10 flex items-center justify-center rounded-[10px]"
                  style={{ background: "color-mix(in srgb, var(--bg-card) 85%, transparent)" }}
                >
                  <span
                    className="inline-flex items-center gap-1.5 rounded-full px-3 py-1 text-[12px] font-medium"
                    style={{ background: "var(--bg-card)", border: "1px solid var(--border-strong)" }}
                  >
                    <Paperclip aria-hidden="true" className="h-3.5 w-3.5" />
                    Drop files to attach
                  </span>
                </div>
              )}
              {draftFiles.length > 0 && (
                <div className="flex flex-wrap gap-1.5">
                  {draftFiles.map((file) => (
                    <AttachmentChip
                      key={file.name}
                      name={file.name}
                      truncated={file.truncated}
                      kind={file.kind}
                      detail={file.detail}
                      file={file}
                      onRemove={() => removeDraft(file.name)}
                    />
                  ))}
                </div>
              )}
              {stoppedBuiltIn && starting === null && (
                <div
                  role="status"
                  className="flex flex-wrap items-center justify-between gap-2 rounded-[7px] px-3 py-2 text-[12px]"
                  style={{
                    background: "var(--bg-card-subtle)",
                    border: "1px solid var(--border-hairline)",
                    color: "var(--text-secondary)",
                  }}
                >
                  <span>
                    <strong>{stoppedBuiltIn.name}</strong> is installed on this PC and stopped. Cloak starts it automatically when you send, or start it now.
                  </span>
                  <button
                    type="button"
                    onClick={() => void handleModelChange(`builtin::${stoppedBuiltIn.id}`)}
                    className="cloak-btn-secondary shrink-0 text-[11.5px]"
                  >
                    Start model
                  </button>
                </div>
              )}
              {visionBlocked && (
                <div
                  role="status"
                  className="flex flex-wrap items-center justify-between gap-2 rounded-[7px] px-3 py-2 text-[12px]"
                  style={{
                    background: "var(--status-amber-bg)",
                    border: "1px solid var(--status-amber-border)",
                  }}
                >
                  <span>
                    <strong>{localModelName(activeModel)}</strong> can’t see photos, and Cloak found no text in one you attached. Switch to a Vision model to send it.
                  </span>
                  <div className="flex shrink-0 items-center gap-1.5">
                    {installedVisionBuiltIn && (
                      <button
                        type="button"
                        onClick={() => void handleModelChange(`builtin::${installedVisionBuiltIn.id}`)}
                        className="cloak-btn-primary text-[11.5px]"
                      >
                        Switch to {installedVisionBuiltIn.name.split(" (")[0]}
                      </button>
                    )}
                    <button
                      type="button"
                      onClick={onOpenLocalModels}
                      className="cloak-btn-secondary text-[11.5px]"
                    >
                      Models…
                    </button>
                  </div>
                </div>
              )}
              {photoTextOnly && (
                <div
                  role="status"
                  className="flex flex-wrap items-center justify-between gap-2 rounded-[7px] px-3 py-2 text-[12px]"
                  style={{
                    background: "var(--bg-card-subtle)",
                    border: "1px solid var(--border-hairline)",
                    color: "var(--text-muted)",
                  }}
                >
                  <span>
                    <strong style={{ color: "var(--text-primary)" }}>{localModelName(activeModel)}</strong> gets the text Cloak read in your photos, not the pictures.
                  </span>
                  <button
                    type="button"
                    onClick={() =>
                      installedVisionBuiltIn
                        ? void handleModelChange(`builtin::${installedVisionBuiltIn.id}`)
                        : onOpenLocalModels()
                    }
                    className="cloak-btn-secondary shrink-0 text-[11.5px]"
                  >
                    {installedVisionBuiltIn ? `Use ${installedVisionBuiltIn.name.split(" (")[0]}` : "Models…"}
                  </button>
                </div>
              )}
              {(dictating || transcribing) && (
                <div
                  role="status"
                  className="flex items-center justify-between gap-2 rounded-[7px] px-2.5 py-1.5 text-[12px]"
                  style={{
                    background: "var(--status-green-bg)",
                    border: "1px solid var(--status-green-border)",
                    color: "var(--status-green)",
                  }}
                >
                  <span className="font-medium">
                    {dictating ? "Listening offline on this PC…" : "Transcribing locally…"}
                  </span>
                  {dictating && (
                    <button
                      type="button"
                      onClick={() => void toggleDictation()}
                      className="cloak-btn-secondary text-[11.5px]"
                    >
                      Finish
                    </button>
                  )}
                </div>
              )}
              {draftNotice !== null && (
                <div
                  role="status"
                  className="flex items-start justify-between gap-2 rounded-[7px] px-2.5 py-1.5 text-[12px]"
                  style={{ background: "var(--status-amber-bg)", border: "1px solid var(--status-amber-border)" }}
                >
                  <span>{draftNotice}</span>
                  <button
                    type="button"
                    aria-label="Dismiss"
                    title="Dismiss"
                    onClick={() => setDrafts((d) => ({ ...d, notice: null }))}
                    className="inline-flex h-5 w-5 shrink-0 items-center justify-center rounded-[5px] cursor-pointer transition-colors duration-150 hover:bg-[var(--bg-active)]"
                    style={{ color: "var(--text-muted)" }}
                  >
                    <X aria-hidden="true" className="h-3.5 w-3.5" />
                  </button>
                </div>
              )}
              <label htmlFor="chat-composer" className="sr-only">
                {agentChat ? "Task" : "Message prompt"}
              </label>
              <textarea
                id="chat-composer"
                ref={composerRef}
                rows={3}
                value={prompt}
                onChange={(e) => setPrompt(e.target.value)}
                onKeyDown={(e) => {
                  if ((e.ctrlKey || e.metaKey) && e.key === "Enter") {
                    e.preventDefault();
                    void (agentChat ? submitTask() : sendTurn(false));
                  }
                }}
                placeholder={
                  agentChat
                    ? "Give the agent a task… (Ctrl+Enter to run)"
                    : route === "local"
                      ? "Ask anything locally on this PC… (Ctrl+Enter to send)"
                      : `Message ${DOOR_ROUTE_META[route].label} behind Cloak Privacy Shield… (Ctrl+Enter to send)`
                }
                className="cloak-input w-full resize-none"
              />
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="flex flex-wrap items-center gap-2">
                  {!chatStarted && hasAgent(route) && (
                    <AgentSwitch on={history.agentOn} onToggle={() => history.setAgentOn(!history.agentOn)} />
                  )}
                  {agentChat && chatStarted && vmRunning && chat.pending === null && !ranChats.has(chat.id) && (
                    <span
                      title={STARTS_FRESH}
                      className="inline-flex items-center gap-1 text-[11.5px]"
                      style={{ color: "var(--text-muted)" }}
                    >
                      <Info aria-hidden="true" className="h-3.5 w-3.5" />
                      Starts fresh
                      <span className="sr-only">. {STARTS_FRESH}</span>
                    </span>
                  )}
                  {route === "local" && activeChoice?.effort && (
                    <EffortMenu effort={state.responseEffort} onChange={(effort) => void onSetResponseEffort(effort)} />
                  )}
                  {route === "local" && (
                    <button
                      type="button"
                      onClick={() => void pickFiles()}
                      title="Attach text, PDF, DOCX, ODT, RTF, photo, audio or video files (or drop them here)."
                      className="inline-flex items-center gap-1.5 rounded-full px-2.5 py-1 text-[11.5px] font-medium cursor-pointer transition-colors duration-150 hover:bg-[var(--bg-hover)]"
                      style={{
                        background: "var(--bg-card-subtle)",
                        border: "1px solid var(--border-hairline)",
                        color: "var(--text-secondary)",
                      }}
                    >
                      <Paperclip aria-hidden="true" className="h-3.5 w-3.5" />
                      {attachingRecordings > 0 ? "Transcribing…" : attaching > 0 ? "Reading…" : "Attach"}
                    </button>
                  )}
                  <button
                    type="button"
                    disabled={sending || transcribing}
                    aria-pressed={dictating}
                    aria-label={dictating ? "Stop dictating" : "Dictate offline"}
                    title="Dictate offline on this PC (Ctrl+Shift+D)"
                    onClick={() => void toggleDictation()}
                    className="inline-flex items-center gap-1.5 rounded-full px-2.5 py-1 text-[11.5px] font-medium cursor-pointer transition-colors duration-150 hover:bg-[var(--bg-hover)] disabled:opacity-45"
                    style={
                      dictating
                        ? {
                            background: "var(--status-red-bg)",
                            border: "1px solid var(--status-red-border)",
                            color: "var(--status-red)",
                          }
                        : {
                            background: "var(--bg-card-subtle)",
                            border: "1px solid var(--border-hairline)",
                            color: "var(--text-secondary)",
                          }
                    }
                  >
                    {dictating ? (
                      <Square aria-hidden="true" className="h-3.5 w-3.5" />
                    ) : (
                      <Mic aria-hidden="true" className="h-3.5 w-3.5" />
                    )}
                    {dictating ? "Stop" : transcribing ? "…" : "Dictate"}
                  </button>
                  {!agentChat && ragFolders.length > 0 && chat.continuedFrom === null && (
                    <button
                      type="button"
                      aria-pressed={useRag}
                      onClick={() => setUseRag((v) => !v)}
                      title="Add matching passages from your Library folders. They stay on this PC."
                      className="inline-flex items-center gap-1.5 rounded-full px-2.5 py-1 text-[11.5px] font-medium cursor-pointer transition-colors duration-150"
                      style={
                        useRag
                          ? {
                              background: "var(--status-green-bg)",
                              border: "1px solid var(--status-green-border)",
                              color: "var(--status-green)",
                            }
                          : {
                              background: "var(--bg-card-subtle)",
                              border: "1px solid var(--border-hairline)",
                              color: "var(--text-secondary)",
                            }
                      }
                    >
                      <BookOpen aria-hidden="true" className="h-3.5 w-3.5" />
                      <span>Local notes ({ragFolders.length})</span>
                    </button>
                  )}
                  {!agentChat && torRule !== null && (
                    <PrivacyToggle
                      label="Tor"
                      on={torOn}
                      busy={torOn && phase3Status?.torState === "bootstrapping"}
                      tip={torTip}
                      icon={<Waypoints aria-hidden="true" className="h-3.5 w-3.5" />}
                      onToggle={() => void onUpdateRule({ [torRule]: !torOn })}
                    />
                  )}
                  {route === "zkapi" && (
                    <PrivacyToggle
                      label="Cover Traffic"
                      on
                      tip="Cover Traffic is always on for zkAPI. The Sealed VM visits random public pages over Tor, so your timing is hard to read."
                      icon={<AudioWaveform aria-hidden="true" className="h-3.5 w-3.5" />}
                    />
                  )}
                </div>

                <div className="flex items-center gap-2">
                  {agentChat && runBlock !== null && cloakStart === null && (
                    <span className="whitespace-nowrap text-[12px]" style={{ color: "var(--text-secondary)" }}>
                      {runBlock}
                    </span>
                  )}
                  {!agentChat && chat.unsent !== null && (
                    <span className="whitespace-nowrap text-[12px]" style={{ color: "var(--text-secondary)" }}>
                      Send or discard the message above.
                    </span>
                  )}
                  {/* In a chat that rewords, the reworded message is reviewed, on its card. */}
                  {!agentChat && route !== "local" && !rewordsHere && prompt.trim() !== "" && (
                    <button
                      type="button"
                      aria-label="Review cloud request"
                      title="Review cloud request"
                      disabled={busy || reviewBusy}
                      onClick={() => void openReview("box")}
                      className="cloak-btn-secondary inline-flex items-center justify-center px-2"
                    >
                      <Eye aria-hidden="true" className="h-3.5 w-3.5" />
                    </button>
                  )}
                  {!agentChat && hasCloudSecrets && (
                    <button
                      type="button"
                      disabled={busy || boxHeld}
                      onClick={() => sendTurn(true)}
                      className="cloak-btn-secondary inline-flex items-center gap-1.5"
                    >
                      <Eraser aria-hidden="true" className="h-3.5 w-3.5" />
                      Scrub &amp; Send
                    </button>
                  )}
                  {stoppable ? (
                    <button
                      type="button"
                      title="Stop (Ctrl+.)"
                      onClick={stopTurn}
                      className="cloak-btn-primary inline-flex items-center gap-1.5"
                    >
                      <CircleStop aria-hidden="true" className="h-3.5 w-3.5" />
                      Stop
                    </button>
                  ) : agentChat ? (
                    <button
                      type="submit"
                      disabled={busy || runBlock !== null || !prompt.trim()}
                      className="cloak-btn-primary inline-flex items-center gap-1.5"
                    >
                      <Send aria-hidden="true" className="h-3.5 w-3.5" />
                      Run
                    </button>
                  ) : (
                    <button
                      type="submit"
                      disabled={
                        busy ||
                        boxHeld ||
                        attaching > 0 ||
                        visionBlocked ||
                        (!prompt.trim() && draftFiles.length === 0)
                      }
                      className="cloak-btn-primary inline-flex items-center gap-1.5"
                    >
                      {rewordsHere && reviewsRewrites ? (
                        <PencilLine aria-hidden="true" className="h-3.5 w-3.5" />
                      ) : (
                        <Send aria-hidden="true" className="h-3.5 w-3.5" />
                      )}
                      {sending
                        ? "Sending…"
                        : rewordsHere && reviewsRewrites
                          ? "Rewrite"
                          : hasCloudSecrets
                            ? "Test Block"
                            : "Send"}
                    </button>
                  )}
                </div>
              </div>
            </form>
          </div>

          {/* Right: Active Guarantees Rail */}
          <aside
            aria-label="Active privacy guarantees"
            className="cloak-card flex flex-col justify-between p-4 space-y-4 self-start"
          >
            <div className="space-y-3">
              <div className="flex items-center justify-between gap-2">
                <h2 className="text-[13px] font-semibold tracking-tight">
                  Active Guarantees
                </h2>
                <Lock aria-hidden="true" className="h-3.5 w-3.5" style={{ color: "var(--status-green)" }} />
              </div>

              <ul className="space-y-2.5">
                {guarantees.map((item) => (
                  <li
                    key={item.label}
                    className="rounded-[7px] p-2.5 space-y-0.5"
                    style={{
                      background: "var(--bg-card-subtle)",
                      border: "1px solid var(--border-hairline)",
                    }}
                  >
                    <div className="flex items-center gap-1.5 text-[11px] font-medium" style={{ color: "var(--text-muted)" }}>
                      <CheckCircle2
                        aria-hidden="true"
                        className="h-3 w-3 shrink-0"
                        style={{
                          color: item.ok ? "var(--status-green)" : "var(--status-amber)",
                        }}
                      />
                      <span>{item.label}</span>
                    </div>
                    <p className="text-[12px] font-medium pl-4.5 break-words">{item.value}</p>
                  </li>
                ))}
              </ul>
            </div>

            {state.securityProfile === "localOnly" ? (
              <div
                className="rounded-[7px] p-2.5 space-y-2 text-[11.5px]"
                style={{
                  background: "var(--bg-card-subtle)",
                  border: "1px solid var(--border-hairline)",
                }}
              >
                <p style={{ color: "var(--text-secondary)" }}>
                  Cloud routes are locked off by <strong>Local PC only</strong>.
                </p>
                <button
                  type="button"
                  onClick={onOpenGeneral}
                  className="cloak-btn-secondary w-full"
                >
                  Change in General
                </button>
              </div>
            ) : (
              !cloakRunning && (
                <div
                  className="rounded-[7px] p-2.5 space-y-2 text-[11.5px]"
                  style={{
                    background: "var(--bg-card-subtle)",
                    border: "1px solid var(--border-hairline)",
                  }}
                >
                  {/* Four lines kept free, so the box keeps its height whatever it says. */}
                  <p className="h-16 leading-4 line-clamp-4" style={{ color: "var(--text-secondary)" }}>
                    {cloudStop
                      ? waitingWords(cloudStop.part, cloudStop.stop)
                      : "Cloak isn't running. It starts when you send over Tor."}
                  </p>
                  {cloudStop?.stop.startAgain ? (
                    <button
                      type="button"
                      disabled={startingAgain}
                      onClick={() => {
                        setStartingAgain(true);
                        void onStartAgain(cloudStop.part).finally(() => setStartingAgain(false));
                      }}
                      className="cloak-btn-secondary inline-flex w-full items-center justify-center gap-1.5"
                    >
                      <Play aria-hidden="true" className="h-3 w-3" />
                      {startingAgain ? "Starting…" : "Start Again"}
                    </button>
                  ) : (
                    <button
                      type="button"
                      onClick={onOpenPrivateCloud}
                      className="cloak-btn-secondary w-full"
                    >
                      Open Private Cloud
                    </button>
                  )}
                </div>
              )
            )}
          </aside>
        </div>
      </div>

      <Modal open={deleting !== null} title="Delete chat?" onClose={closeDelete} maxWidth="max-w-sm">
        <p className="text-[13px]" style={{ color: "var(--text-secondary)" }}>
          It's removed from this PC and can't be brought back.
        </p>
        <div className="mt-4 flex justify-end gap-2">
          <button type="button" className="cloak-btn-secondary" onClick={closeDelete}>
            Cancel
          </button>
          <button type="button" className="cloak-btn-danger" onClick={() => void deleteChat()}>
            Delete
          </button>
        </div>
      </Modal>

      {/* The Mac's provider switch alert, in its words (`ChatView.swift:107`). */}
      <Modal open={switching !== null} title={`Switch provider to ${switchTo}?`} onClose={closeSwitch}>
        <p className="text-[13px]" style={{ color: "var(--text-secondary)" }}>
          This thread has {switching?.turns === 1 ? "1 earlier message" : `${switching?.turns} earlier messages`} from{" "}
          {switchFrom}. Sending here shares the full conversation context with {switchTo}, or you can start a new
          thread on {switchTo} with only this message.
        </p>
        <div className="mt-4 flex flex-wrap justify-end gap-2">
          <button type="button" className="cloak-btn-secondary" onClick={closeSwitch}>
            Cancel
          </button>
          <button type="button" className="cloak-btn-secondary" onClick={shareThread}>
            Send All Thread Context
          </button>
          <button type="button" data-autofocus className="cloak-btn-primary" onClick={startThread}>
            Start New Thread
          </button>
        </div>
      </Modal>

      {/* The Mac's Suggestions in its model picker, shown only for Private Cloud (`ChatView.swift:3640`). */}
      <Modal
        open={suggesting && state.securityProfile === "privateCloud"}
        title="Suggestions"
        onClose={() => setSuggesting(false)}
        maxWidth="max-w-xl"
      >
        <div className="space-y-1.5">
          {PRESETS.map(({ preset, label, Icon }) => {
            const suggestion = suggestions?.find((s) => s.preset === preset);
            const line =
              suggestion === undefined
                ? "Checking…"
                : suggestion.ready
                  ? suggestion.route === "venice"
                    ? SUGGESTED_VENICE[state.venicePays]
                    : SUGGESTED_PROVIDER[suggestion.route]
                  : `Add funds or a NEAR API key to use ${label.toLowerCase()} cloud routing.`;
            return (
              <button
                key={preset}
                type="button"
                disabled={suggestion === undefined}
                onClick={() => suggestion && applySuggestion(suggestion)}
                className="flex w-full items-center gap-3 rounded-[10px] bg-[var(--bg-card)] px-3 py-2.5 text-left cursor-pointer transition-colors duration-150 hover:bg-[var(--bg-hover)] disabled:cursor-default disabled:hover:bg-[var(--bg-card)]"
                style={{ border: "1px solid var(--border-hairline)" }}
              >
                <span
                  className="inline-flex h-8 w-8 shrink-0 items-center justify-center rounded-[8px]"
                  style={{ background: "var(--bg-hover)", color: "var(--text-secondary)" }}
                >
                  <Icon aria-hidden="true" className="h-4 w-4" />
                </span>
                <span className="min-w-0 flex-1">
                  <span className="block text-[13px] font-medium">{label}</span>
                  {/* One fixed line, so the row keeps its height while the providers are checked. */}
                  <span
                    className="block h-[18px] truncate text-[12px] leading-[18px]"
                    style={{ color: "var(--text-secondary)" }}
                    title={line}
                  >
                    {line}
                  </span>
                </span>
              </button>
            );
          })}
        </div>
      </Modal>

      <ReviewDialog
        review={review?.ready ?? null}
        stale={review?.stale ?? false}
        busy={reviewBusy}
        onRefresh={() => void openReview(review?.of ?? "box")}
        onSend={() => void sendReviewed()}
        onClose={closeReview}
      />

      <ContinueDialog
        source={continuing}
        options={continueOptions}
        nearKey={Boolean(credentialsStatus?.hasNearKey)}
        onAddNearKey={() => {
          setContinuing(null);
          onOpenPrivateCloud();
        }}
        onContinue={continueInCloud}
        onClose={closeContinue}
      />

      <SentDialog
        key={sentFor}
        request={sentShown}
        signature={sentReply?.nearSignature}
        surplusReceipt={sentReply?.surplusReceipt}
        restoredCount={sentReply?.restoredCount}
        waiting={sentReply === undefined}
        onClose={closeSent}
      />

      <ProjectsModal
        open={projectsOpen}
        state={state}
        ragFolders={ragFolders}
        onStateUpdated={onStateUpdated}
        onAnnounce={onAnnounce}
        onClose={() => setProjectsOpen(false)}
      />

      <CodingAgentQuickstartModal
        open={quickstartOpen}
        state={state}
        onStateUpdated={onStateUpdated}
        onOpenConnectedApps={onOpenConnectedApps}
        onOpenLiveTraffic={onOpenLiveTraffic}
        onAnnounce={onAnnounce}
        onClose={() => setQuickstartOpen(false)}
      />
    </div>
  );
}
