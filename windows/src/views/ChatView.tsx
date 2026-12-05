import { useCallback, useEffect, useEffectEvent, useMemo, useRef, useState } from "react";
import {
  BookOpen,
  CheckCircle2,
  ChevronDown,
  Cpu,
  Eraser,
  Lock,
  Send,
  ShieldAlert,
  ShieldCheck,
  Sparkles,
  Trash2,
  TriangleAlert,
} from "lucide-react";
import {
  DOOR_ROUTE_META,
  formatMicroUsd,
  routeAllowedInProfile,
  type AppStateSnapshot,
  type ChatHistoryMessage,
  type ChatTurnFailure,
  type ChatTurnResponse,
  type DiscoveredLocalServerDto,
  type DoorRoute,
  type Phase3RuntimeStatusDto,
  type ProviderCredentialsStatusDto,
  type RagFolderDto,
  type ScrubPreviewResult,
} from "../types/cloak";
import { cloakIpc } from "../lib/ipc";
import { isEmptyChat, type ChatFailure, type ChatHistory, type ChatMessage, type ChatResend } from "../lib/chatHistory";
import { AnswerText } from "../components/AnswerText";
import { CloakTileLogo } from "../components/BrandMark";
import { ChatList } from "../components/ChatList";
import { PendingTurnRow, SentButton, SentDialog, SignatureLine, signatureBorder } from "../components/ChatTurnDetails";
import { Modal, StatusPill } from "../components/Controls";

interface ChatViewProps {
  history: ChatHistory;
  state: AppStateSnapshot;
  localServers: DiscoveredLocalServerDto[];
  ragFolders: RagFolderDto[];
  credentialsStatus: ProviderCredentialsStatusDto | null;
  phase3Status: Phase3RuntimeStatusDto | null;
  onRefreshState: () => Promise<void>;
  onOpenGeneral: () => void;
  onOpenPrivateCloud: () => void;
  onAnnounce: (msg: string) => void;
}

const BUILTIN_LOCAL_MODELS = [
  "Inkling 2 Mini (2.6 bpw GGUF)",
  "Qwen 3.5 4B (Fast + Vision GGUF)",
  "Qwen 3.8 27B (Coding + Vision GGUF)",
];

const NEAR_MODELS = [
  "Qwen/Qwen3.8-27B",
  "deepseek-ai/DeepSeek-V3.1",
  "z-ai/glm-5.3-flash",
  "Qwen/Qwen3.6-35B-A3B-FP8",
];

const VENICE_MODELS = [
  "qwen3-235b-a22b",
  "llama-3.3-70b",
  "deepseek-r1-671b",
];

const TEMPO_MODELS = [
  "qwen3-235b-a22b",
  "llama-3.3-70b",
  "deepseek-r1-671b",
];

const ZKAPI_MODELS = [
  "zkapi-default",
  "Qwen/Qwen3.8-27B",
];

const STARTER_PROMPTS = [
  {
    label: "Ask local notes",
    prompt: "Summarize how Windows DPAPI and .cloakvault backups protect keys in my local notes.",
  },
  {
    label: "Test Privacy Shield secret block",
    prompt: "Check why this deploy failed with key sk-proj-test99887766554433221100 and email dev@acme-labs.example",
  },
  {
    label: "Test path & wallet masking",
    prompt: "Review C:\\Users\\dev\\repos\\vault\\config.ts for 0x71C7656EC7ab88b098defB751B7401B5f6d8976F before shipping.",
  },
];

interface ModelChoice {
  key: string;
  label: string;
  model: string;
  serverBaseUrl?: string | null;
}

/** Answered exchanges the model sees again. Blocked, failed or unanswered prompts stay out. */
function earlierMessages(messages: ChatMessage[]): ChatHistoryMessage[] {
  return messages.flatMap((msg, i): ChatHistoryMessage[] => {
    const reply = messages[i + 1];
    return msg.role === "user" && reply?.role === "assistant" && !reply.blocked && !reply.failure
      ? [
          { role: "user", content: msg.text },
          { role: "assistant", content: reply.text },
        ]
      : [];
  });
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

/** A turn that ended without an answer. It is never saved and never sent back to the model. */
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
      aria-label="Failed request"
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
          <StatusPill tone="amber" icon={<TriangleAlert aria-hidden="true" className="h-3 w-3" />}>
            Not answered
          </StatusPill>
        </div>
      </div>
      <AnswerText text={msg.text} />
      {msg.nearSignature && <SignatureLine signature={msg.nearSignature} />}
      <p className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
        {sentLine(msg.route, failure.kind)}
      </p>
      <div className="flex flex-wrap gap-2">
        {/* Only the newest failure can be asked again, so its answer lands right after its question. */}
        {newest && (
          <button
            type="button"
            className="cloak-btn-primary"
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

export function ChatView({
  history,
  state,
  localServers,
  ragFolders,
  credentialsStatus,
  phase3Status,
  onRefreshState,
  onOpenGeneral,
  onOpenPrivateCloud,
  onAnnounce,
}: ChatViewProps) {
  const zkapiReady = Boolean(phase3Status?.zkapiReady);
  const tempoAvailable = Boolean(credentialsStatus?.senderSidecarAvailable);

  const [pickedRoute, setPickedRoute] = useState<DoorRoute>(() => {
    const def = state.defaultRoute;
    if (!routeAllowedInProfile(def, state.securityProfile)) return "local";
    if (def === "zkapi" && !zkapiReady) return "local";
    if (def === "tempo" && !tempoAvailable) return "local";
    return def;
  });
  const chat = history.openChat;
  const { messages } = chat;
  const sending = chat.pending !== null;
  // A chat keeps the provider it started with, also after saved history loads.
  // The picker only chooses the provider for an empty chat; in a started chat
  // another provider or cloud model opens the empty chat instead.
  const chatStarted = messages.length > 0;
  const route = messages[0]?.route ?? pickedRoute;
  // A cloud chat also keeps its model. Local AI can change model mid-chat.
  const chatModel = route === "local" ? undefined : messages[0]?.model;

  const [selectedModels, setSelectedModels] = useState<Record<string, string>>({
    local: state.defaultModel,
    near: NEAR_MODELS[0],
    venice: VENICE_MODELS[0],
    tempo: TEMPO_MODELS[0],
    zkapi: ZKAPI_MODELS[0],
  });
  const [useRag, setUseRag] = useState(true);
  const [expandedCitations, setExpandedCitations] = useState<Record<string, boolean>>({});
  const [prompt, setPrompt] = useState("");
  const [deleting, setDeleting] = useState<string | null>(null);
  /** The turn whose sent request is open. */
  const [sentFor, setSentFor] = useState<string | null>(null);
  const [modelFocus, setModelFocus] = useState(0);
  const [preview, setPreview] = useState<ScrubPreviewResult | null>(null);
  const [error, setError] = useState<{ chat: string; text: string } | null>(null);
  const endRef = useRef<HTMLDivElement | null>(null);
  const modelSelectRef = useRef<HTMLSelectElement | null>(null);

  useEffect(() => {
    setSelectedModels((prev) => ({
      ...prev,
      local: state.defaultModel,
    }));
  }, [state.defaultModel]);

  useEffect(() => {
    if (!routeAllowedInProfile(pickedRoute, state.securityProfile)) {
      setPickedRoute("local");
    } else if (pickedRoute === "zkapi" && !zkapiReady) {
      setPickedRoute("local");
    }
  }, [pickedRoute, state.securityProfile, zkapiReady]);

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
        tooltip: "100% on-device llama.cpp / loopback local server ($0)",
      },
      {
        route: "near",
        label: "NEAR TEE",
        enabled: routeAllowedInProfile("near", state.securityProfile),
        tooltip: routeAllowedInProfile("near", state.securityProfile)
          ? "Confidential Intel TDX + GPU enclave (E2EE v4)"
          : "Disabled by current Security Profile",
      },
      {
        route: "venice",
        label: "Direct Venice",
        enabled: routeAllowedInProfile("venice", state.securityProfile),
        tooltip: routeAllowedInProfile("venice", state.securityProfile)
          ? "Zero-retention Venice inference"
          : "Disabled by current Security Profile",
      },
    ];

    if (tempoAvailable) {
      const tempoAllowed = routeAllowedInProfile("tempo", state.securityProfile);
      modes.push({
        route: "tempo",
        label: "Boundless",
        enabled: tempoAllowed,
        tooltip: tempoAllowed
          ? "Boundless Tempo USDC.e (MPP pay-per-prompt via cloak-sender)"
          : "Disabled by current Security Profile",
      });
    }

    const zkAllowed = routeAllowedInProfile("zkapi", state.securityProfile);
    modes.push({
      route: "zkapi",
      label: "zkAPI",
      enabled: zkAllowed && zkapiReady,
      badge: zkapiReady ? "Live" : "VM stopped",
      tooltip: !zkAllowed
        ? "Disabled by Local PC only profile"
        : zkapiReady
          ? "Anonymous inference via Tor + Sealed Hyper-V MicroVM"
          : "Start Tor + Sealed Hyper-V MicroVM in Private Cloud to unlock zkAPI",
    });

    return modes;
  }, [state.securityProfile, tempoAvailable, zkapiReady]);

  const modelChoices = useMemo<ModelChoice[]>(() => {
    if (route !== "local") {
      const models = { near: NEAR_MODELS, venice: VENICE_MODELS, tempo: TEMPO_MODELS, zkapi: ZKAPI_MODELS }[route];
      // A started chat lists its own model even when it is no longer offered.
      const list = chatModel === undefined || models.includes(chatModel) ? models : [chatModel, ...models];
      return list.map((m) => ({ key: `${route}::${m}`, label: m, model: m }));
    }
    const list: ModelChoice[] = [];
    for (const srv of localServers) {
      for (const m of srv.models) {
        list.push({
          key: `srv::${srv.baseUrl}::${m}`,
          label: `${srv.kind} · ${m}`,
          model: m,
          serverBaseUrl: srv.baseUrl,
        });
      }
    }
    for (const m of BUILTIN_LOCAL_MODELS) {
      if (!list.some((x) => x.model === m)) {
        list.push({
          key: `builtin::${m}`,
          label: m,
          model: m,
          serverBaseUrl: null,
        });
      }
    }
    if (state.defaultModel && !list.some((x) => x.model === state.defaultModel)) {
      list.unshift({
        key: `active::${state.defaultModel}`,
        label: state.defaultModel,
        model: state.defaultModel,
      });
    }
    return list;
  }, [route, chatModel, localServers, state.defaultModel]);

  const activeModel = useMemo(() => {
    if (chatModel !== undefined) return chatModel;
    const picked = selectedModels[route];
    if (picked && modelChoices.some((c) => c.model === picked)) {
      return picked;
    }
    return modelChoices[0]?.model ?? state.defaultModel;
  }, [chatModel, selectedModels, route, modelChoices, state.defaultModel]);

  /** Opens the empty chat on `nextRoute`. The open chat keeps its history. */
  const openNewChat = (nextRoute: DoorRoute, nextModel?: string) => {
    if (history.busy) return;
    history.newChat();
    setPickedRoute(nextRoute);
    if (nextModel !== undefined) {
      setSelectedModels((prev) => ({ ...prev, [nextRoute]: nextModel }));
    }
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

  const onShortcut = useEffectEvent((e: KeyboardEvent) => {
    if (e.ctrlKey && !e.altKey && !e.shiftKey && !e.metaKey && e.key.toLowerCase() === "n" && deleting === null) {
      e.preventDefault();
      startNewChat();
    }
  });

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => onShortcut(e);
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, []);

  const handleModelChange = async (nextModel: string) => {
    if (chatModel !== undefined) {
      if (nextModel !== chatModel) openNewChat(route, nextModel);
      return;
    }
    setSelectedModels((prev) => ({ ...prev, [route]: nextModel }));
    if (route === "local") {
      const choice = modelChoices.find((c) => c.model === nextModel);
      if (choice && choice.serverBaseUrl !== undefined) {
        try {
          await cloakIpc.setLocalServer(choice.serverBaseUrl, choice.model);
          await onRefreshState();
        } catch (err) {
          setError({ chat: chat.id, text: String(err) });
        }
      }
    }
  };

  const closeDelete = useCallback(() => setDeleting(null), []);
  const closeSent = useCallback(() => setSentFor(null), []);
  // The dialog follows its turn from waiting to the reply that answers it.
  const sentReply = sentFor === null ? undefined : messages.find((m) => m.sentRequest?.turnId === sentFor);
  const sentShown =
    sentReply?.sentRequest ?? (chat.pending?.turnId === sentFor ? chat.pending.sentRequest : undefined);

  const deleteChat = async () => {
    if (deleting === null) return;
    const id = deleting;
    setDeleting(null);
    if (await history.remove(id)) onAnnounce("Chat deleted");
  };

  useEffect(() => {
    const trimmed = prompt.trim();
    if (!trimmed) {
      setPreview(null);
      return;
    }
    const timer = window.setTimeout(() => {
      void cloakIpc
        .scrubPreview(trimmed, state.firewallSnapshot.maskEntities)
        .then(setPreview)
        .catch(() => setPreview(null));
    }, 120);
    return () => window.clearTimeout(timer);
  }, [prompt, state.firewallSnapshot.maskEntities, state.privateWords]);

  useEffect(() => {
    // "nearest" scrolls the transcript only, never the area around it.
    endRef.current?.scrollIntoView({ behavior: "smooth", block: "nearest" });
  }, [chat.id, messages.length, sending]);

  const guarantees = useMemo(() => {
    const fw = state.firewallSnapshot;
    if (route === "local") {
      const activeServer = localServers.find((s) => s.active);
      return [
        { label: "Network egress", value: "0 bytes leave this PC", ok: true },
        {
          label: "Engine",
          value: activeServer
            ? `${activeServer.kind} (${activeServer.baseUrl})`
            : "llama.cpp b12858 (CUDA / Vulkan / CPU)",
          ok: true,
        },
        {
          label: "Local notes RAG",
          value:
            ragFolders.length > 0 && useRag
              ? `Active (${ragFolders.length} folder${ragFolders.length === 1 ? "" : "s"} · SQLite FTS5)`
              : ragFolders.length > 0
                ? "Paused for this turn"
                : "No folders attached",
          ok: true,
        },
        { label: "Cost", value: "$0.00 (offline)", ok: true },
      ];
    }
    if (route === "zkapi") {
      return [
        { label: "Guest isolation", value: "NIC-less Hyper-V microVM (AF_HYPERV)", ok: true },
        { label: "Anonymity", value: "Fresh 1-time ZK key · Tor + Cover Traffic locked ON", ok: true },
        { label: "Prompt rewriting", value: "Local on-device rewriter locked ON", ok: true },
        { label: "Payment ledger", value: "Sealed LUKS2 payment-disk.vhdx", ok: true },
      ];
    }
    if (route === "near") {
      return [
        { label: "Encryption", value: "NEAR E2EE v4 whole-request encryption", ok: true },
        {
          label: "Attestation",
          value: fw.nearRequireSignature
            ? "Intel TDX + Ed25519 signature required"
            : "Intel TDX + GPU enclave verified",
          ok: true,
        },
        {
          label: "Transport",
          value: fw.nearTor ? "Routed through Tor" : "Direct HTTPS (fast)",
          ok: true,
        },
        {
          label: "Privacy Shield",
          value: fw.blockSecrets
            ? fw.maskEntities
              ? "Blocks secrets + masks details"
              : "Blocks secrets"
            : "Secret blocking off",
          ok: fw.blockSecrets,
        },
        {
          label: "Daily spend cap",
          value: state.spendPolicy.enabled
            ? `${formatMicroUsd(state.spendSnapshot.spentTodayMicroUsd)} / ${formatMicroUsd(state.spendPolicy.dailyLimitMicroUsd)}`
            : "Spend cap off",
          ok: state.spendPolicy.enabled,
        },
      ];
    }
    return [
      {
        label: "Provider",
        value:
          route === "tempo"
            ? "Boundless Tempo USDC.e (MPP pay-per-prompt)"
            : "Venice zero-retention inference",
        ok: true,
      },
      {
        label: "Transport",
        value: fw.tokenTor ? "Routed through Tor (IP hidden)" : "Direct HTTPS",
        ok: fw.tokenTor,
      },
      {
        label: "Privacy Shield",
        value: fw.blockSecrets
          ? fw.maskEntities
            ? "Blocks secrets + masks details"
            : "Blocks secrets"
          : "Secret blocking off",
        ok: fw.blockSecrets,
      },
      {
        label: "Prompt rewriting",
        value:
          fw.rewriteMode === "automatic"
            ? "Automatic on-device"
            : fw.rewriteMode === "review"
              ? "Review before send"
              : "Off",
        ok: fw.rewriteMode !== "off",
      },
      {
        label: "Daily spend cap",
        value: state.spendPolicy.enabled
          ? `${formatMicroUsd(state.spendSnapshot.spentTodayMicroUsd)} / ${formatMicroUsd(state.spendPolicy.dailyLimitMicroUsd)}`
          : "Spend cap off",
        ok: state.spendPolicy.enabled,
      },
    ];
  }, [route, state, localServers, ragFolders.length, useRag]);

  /** One request for `question` in `chatId`. `before` is the transcript the model may see again. */
  const ask = async (
    chatId: string,
    resend: ChatResend,
    question: ChatMessage,
    before: ChatMessage[],
    fresh: boolean,
  ) => {
    const turnId = crypto.randomUUID();
    const turn = history.beginTurn(chatId, turnId, resend.route);
    setError(null);
    if (fresh) turn.show(question);

    try {
      const resp: ChatTurnResponse = await cloakIpc.sendChatTurn({
        ...resend,
        turnId,
        history: earlierMessages(before),
        useRag: ragFolders.length > 0 ? useRag : false,
      });

      const reply: ChatMessage = {
        id: resp.id,
        role: "assistant",
        text: resp.reply,
        route: resp.route,
        model: resp.model,
        blocked: resp.blocked,
        secretKinds: resp.secretKinds,
        entitiesMasked: resp.entitiesMasked,
        costMicroUsd: resp.costMicroUsd,
        nearSignature: resp.nearSignature ?? undefined,
        sentRequest: resp.sentRequest ?? undefined,
        attestationSummary: resp.attestationSummary,
        citations: resp.citations,
        guarantees: resp.guarantees,
        failure: resp.failure ? { kind: resp.failure, question, resend } : undefined,
      };
      turn.show(reply);
      // The firewall verdict covers the full request, including attached notes.
      // Keep a refused cloud exchange entirely in memory. Any other question is
      // saved (again on retry, which keeps one copy); a failed reply never is.
      if (!resp.blocked) {
        await turn.save(question);
        if (!resp.failure) await turn.save(reply);
      }
      await onRefreshState();
      if (resp.blocked) {
        onAnnounce("Secret blocked before cloud dispatch");
      } else if (resp.failure) {
        onAnnounce("Request failed");
      }
    } catch (err) {
      setError({ chat: chatId, text: String(err) });
    } finally {
      turn.end();
    }
  };

  const sendTurn = async (allowScrubAndSend: boolean) => {
    const trimmed = prompt.trim();
    if (!trimmed || sending || history.busy) return;
    const question: ChatMessage = {
      id: crypto.randomUUID(),
      role: "user",
      text: allowScrubAndSend && preview ? preview.scrubbed : trimmed,
      route,
      model: activeModel,
    };
    setPrompt("");
    setPreview(null);
    await ask(chat.id, { route, model: activeModel, prompt: trimmed, allowScrubAndSend }, question, messages, true);
  };

  /** Asks a failed question again in place: the notice goes, the question stays once. */
  const retry = async (failedId: string, failure: ChatFailure) => {
    history.dismiss(chat.id, failedId);
    await ask(chat.id, failure.resend, failure.question, messages.filter((m) => m.id !== failedId), false);
  };

  const hasCloudSecrets =
    route !== "local" &&
    state.firewallSnapshot.blockSecrets &&
    (preview?.secretCount ?? 0) > 0;

  return (
    <div className="flex h-full min-h-0 gap-4">
      <ChatList
        chats={history.chats.filter((c) => !isEmptyChat(c))}
        openId={chat.id}
        newChatOpen={isEmptyChat(chat)}
        busy={history.busy}
        onNewChat={startNewChat}
        onSelect={history.select}
        onDelete={setDeleting}
      />

      <div className="@container flex min-w-0 flex-1 flex-col gap-4">
        {/* Top Mode & Model Selector Bar */}
        <header className="pb-1.5" style={{ borderBottom: "1px solid var(--border-hairline)" }}>
          <div className="flex flex-wrap items-center justify-between gap-3">
            <div className="flex flex-wrap items-center gap-1.5" role="group" aria-label="Chat execution route">
              {chatModes.map((m) => {
                const selected = route === m.route;
                const opensChat = chatStarted && !selected;
                return (
                  <button
                    key={m.route}
                    type="button"
                    disabled={!m.enabled}
                    aria-pressed={selected}
                    title={m.enabled && opensChat ? "Opens a new chat" : m.tooltip}
                    onClick={() => {
                      if (opensChat) openNewChat(m.route);
                      else if (!chatStarted) setPickedRoute(m.route);
                    }}
                    className="inline-flex items-center gap-1.5 rounded-[7px] px-3 py-1.5 text-[12.5px] font-medium cursor-pointer transition-colors duration-150 disabled:opacity-45 disabled:cursor-not-allowed"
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

            <div className="flex items-center gap-2">
              <Cpu aria-hidden="true" className="h-3.5 w-3.5 shrink-0" style={{ color: "var(--text-muted)" }} />
              <label htmlFor="chat-model-select" className="sr-only">
                Active model
              </label>
              <select
                ref={modelSelectRef}
                id="chat-model-select"
                value={activeModel}
                aria-describedby={chatModel === undefined ? undefined : "chat-model-hint"}
                onChange={(e) => void handleModelChange(e.target.value)}
                className="cloak-input max-w-[260px] py-1 text-[12px]"
              >
                {modelChoices.map((c) => (
                  <option key={c.key} value={c.model}>
                    {c.label}
                  </option>
                ))}
              </select>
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
          {/* One line kept for the hint, so the transcript never moves when it shows. */}
          <p
            id="chat-model-hint"
            className="mt-1 h-4 truncate text-right text-[11.5px] leading-4"
            style={{ color: "var(--text-muted)" }}
          >
            {chatModel !== undefined && `Choosing a different model starts a new chat with ${DOOR_ROUTE_META[route].label}.`}
          </p>
        </header>

        {/* Main Split: Transcript + Active Guarantees Rail. Narrow, the rail sits below and the area scrolls. */}
        <div className="grid min-h-0 flex-1 grid-rows-[100%_auto] gap-4 overflow-y-auto overscroll-contain @3xl:grid-cols-[1fr_256px] @3xl:grid-rows-1">
          {/* Left: Transcript & Composer */}
          <div className="flex min-h-0 flex-col gap-3">
            <div
              className="cloak-card flex-1 overflow-y-auto overscroll-contain p-4 space-y-3"
              aria-label="Conversation transcript"
            >
              {messages.length === 0 ? (
                <div className="flex h-full flex-col items-center justify-center py-8 text-center space-y-4">
                  <CloakTileLogo size={40} />
                  <div className="space-y-1 max-w-md">
                    <h1 className="text-[17px] font-semibold tracking-tight">
                      Private Chat · {DOOR_ROUTE_META[route].label}
                    </h1>
                    <p className="text-[12.5px]" style={{ color: "var(--text-secondary)" }}>
                      {route === "local"
                        ? "Runs 100% locally on this PC. Zero bytes leave your machine."
                        : "Cloak Privacy Shield scans every prompt locally before cloud dispatch."}
                    </p>
                  </div>
                  <div className="flex flex-wrap justify-center gap-2 max-w-lg">
                    {STARTER_PROMPTS.map((item) => (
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
                  {messages.map((msg, i) => msg.failure ? (
                    <FailedReply
                      key={msg.id}
                      msg={msg}
                      failure={msg.failure}
                      newest={i === messages.length - 1}
                      busy={sending || history.busy}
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
                            {msg.sentRequest && (
                              <SentButton onClick={() => setSentFor(msg.sentRequest?.turnId ?? null)} />
                            )}
                            {msg.blocked ? (
                              <StatusPill
                                tone="red"
                                icon={<ShieldAlert aria-hidden="true" className="h-3 w-3" />}
                              >
                                Blocked before send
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
                          </div>
                        )}
                      </div>

                      {msg.role === "user" ? (
                        <p className="whitespace-pre-wrap text-[13px] leading-relaxed">
                          {msg.text}
                        </p>
                      ) : (
                        <AnswerText text={msg.text} />
                      )}

                      {msg.nearSignature && <SignatureLine signature={msg.nearSignature} answer={msg.text} />}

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
                                    className="h-3 w-3 transition-transform duration-150"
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
                  {chat.pending && (
                    <PendingTurnRow
                      key={chat.pending.turnId}
                      pending={chat.pending}
                      onShowSent={() => setSentFor(chat.pending?.turnId ?? null)}
                    />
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
                        ? `Live Privacy Shield: ${preview.secretCount} secret(s) detected (${preview.secretKinds.join(", ")})`
                        : `Live Privacy Shield: ${preview.entityCount} personal detail(s) will be masked`}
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

            {error?.chat === chat.id && (
              <p role="alert" className="text-[12.5px]" style={{ color: "var(--status-red)" }}>
                {error.text}
              </p>
            )}

            <form
              onSubmit={(e) => {
                e.preventDefault();
                void sendTurn(false);
              }}
              className="cloak-card p-3 space-y-2.5"
            >
              <label htmlFor="chat-composer" className="sr-only">
                Message prompt
              </label>
              <textarea
                id="chat-composer"
                rows={3}
                value={prompt}
                onChange={(e) => setPrompt(e.target.value)}
                onKeyDown={(e) => {
                  if ((e.ctrlKey || e.metaKey) && e.key === "Enter") {
                    e.preventDefault();
                    void sendTurn(false);
                  }
                }}
                placeholder={
                  route === "local"
                    ? "Ask anything locally on this PC… (Ctrl+Enter to send)"
                    : `Message ${DOOR_ROUTE_META[route].label} behind Cloak Privacy Shield… (Ctrl+Enter to send)`
                }
                className="cloak-input w-full resize-none"
              />
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="flex flex-wrap items-center gap-2">
                  {ragFolders.length > 0 && (
                    <button
                      type="button"
                      aria-pressed={useRag}
                      onClick={() => setUseRag((v) => !v)}
                      title="Attach local SQLite FTS5 excerpts from your indexed folders (local only)"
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
                  <span className="text-[11.5px]" style={{ color: "var(--text-muted)" }}>
                    Pre-send secret scan runs 100% locally in 0ms.
                  </span>
                </div>

                <div className="flex items-center gap-2">
                  {hasCloudSecrets && (
                    <button
                      type="button"
                      disabled={sending || history.busy}
                      onClick={() => void sendTurn(true)}
                      className="cloak-btn-secondary inline-flex items-center gap-1.5"
                    >
                      <Eraser aria-hidden="true" className="h-3.5 w-3.5" />
                      Scrub &amp; Send
                    </button>
                  )}
                  <button
                    type="submit"
                    disabled={sending || history.busy || !prompt.trim()}
                    className="cloak-btn-primary inline-flex items-center gap-1.5"
                  >
                    <Send aria-hidden="true" className="h-3.5 w-3.5" />
                    {sending ? "Sending…" : hasCloudSecrets ? "Test Block" : "Send"}
                  </button>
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
              !zkapiReady && (
                <div
                  className="rounded-[7px] p-2.5 space-y-2 text-[11.5px]"
                  style={{
                    background: "var(--bg-card-subtle)",
                    border: "1px solid var(--border-hairline)",
                  }}
                >
                  <p style={{ color: "var(--text-secondary)" }}>
                    Start Tor and the Sealed Hyper-V VM in <strong>Private Cloud</strong> to unlock <code className="font-mono-cloak">zkAPI</code>.
                  </p>
                  <button
                    type="button"
                    onClick={onOpenPrivateCloud}
                    className="cloak-btn-secondary w-full"
                  >
                    Open Private Cloud
                  </button>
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

      <SentDialog
        key={sentFor}
        request={sentShown}
        signature={sentReply?.nearSignature}
        waiting={sentReply === undefined}
        onClose={closeSent}
      />
    </div>
  );
}
