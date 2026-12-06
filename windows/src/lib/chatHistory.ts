import { useEffect, useRef, useState } from "react";
import type {
  AgentStep,
  AgentTaskEnd,
  ChatAttachment,
  ChatTurnFailure,
  ChatTurnRequest,
  DoorRoute,
  NearSignature,
  RagCitationDto,
  SentRequest,
  SurplusTurnReceipt,
  TokenCounts,
  CloudUsageReceipt,
  VenicePays,
} from "../types/cloak";
import { cloakIpc } from "./ipc";

/** What a failed turn needs to ask the same question again. */
export type ChatResend = Pick<
  ChatTurnRequest,
  "route" | "model" | "prompt" | "wording" | "allowScrubAndSend" | "allowDegradedNeural" | "attachments" | "pays"
>;

/** A file or image attached to a sent message, as saved: metadata only, never its text or pixels. */
export interface SentAttachment {
  id: string;
  name: string;
  /** Only the first part of the file was sent. */
  truncated: boolean;
  kind?: ChatAttachment["kind"];
  detail?: string | null;
}

// Sent files' text and image payloads, by id, held in memory only and cleared when Cloak closes, as on the Mac.
const attachmentTexts = new Map<string, ChatAttachment>();

/** Holds a sent file's text/pixels in memory and returns only the metadata saved to history. */
export function holdAttachment(file: ChatAttachment): SentAttachment {
  const id = crypto.randomUUID();
  attachmentTexts.set(id, file);
  return {
    id,
    name: file.name,
    truncated: file.truncated,
    kind: file.kind,
    detail: file.detail ?? null,
  };
}

/** A sent file with its text, while Cloak still holds it. */
export function heldAttachment(id: string): ChatAttachment | undefined {
  return attachmentTexts.get(id);
}

/** Lets go of the text of every file sent in `chats`. */
function forgetAttachments(chats: Chat[]) {
  for (const chat of chats) {
    for (const message of chat.messages) message.attachments?.forEach((file) => attachmentTexts.delete(file.id));
  }
}

/** Why a reply failed, and the question to ask again. */
export interface ChatFailure {
  kind: ChatTurnFailure;
  /** The person stopped it. */
  stopped: boolean;
  question: ChatMessage;
  resend: ChatResend;
}

export interface ChatMessage {
  id: string;
  role: "user" | "assistant";
  /** A message of yours as you wrote it. */
  text: string;
  /**
   * On a message of yours reworded on this PC, the text sent in its place (`Chat.Turn.reworded`). On
   * the reply that ends a task, kept with its steps, the task as the door reworded it.
   */
  reworded?: string;
  route: DoorRoute;
  model: string;
  /** How a Venice message was paid; the chat keeps what its first Venice turn used. */
  pays?: VenicePays;
  blocked?: boolean;
  /** True when blocked because Smart masking (`NewmeanPII`) is unavailable in Block mode. */
  neuralPiiBlocked?: boolean;
  /** Non-empty when Smart masking was unavailable and this reply ran regex-only. */
  degradedPrivacyReason?: string | null;
  secretKinds?: string[];
  entitiesMasked?: number;
  costMicroUsd?: number;
  /** The NEAR response signature result, on NEAR replies and blocked NEAR notices. */
  nearSignature?: NearSignature;
  /** What Cloak sent for this reply. */
  sentRequest?: SentRequest;
  attestationSummary?: string | null;
  citations?: RagCitationDto[];
  guarantees?: string[];
  /** The files attached to a message. */
  attachments?: SentAttachment[];
  /** What the provider counted for a reply. */
  tokens?: TokenCounts;
  /** Surplus Intelligence marketplace receipt (served_by, discount, cost). */
  surplusReceipt?: SurplusTurnReceipt | null;
  /** Unified cloud usage & cost receipt. */
  usageReceipt?: CloudUsageReceipt | null;
  /** Placeholders Cloak put back into a reply on this PC. */
  restoredCount?: number;
  /** Set only on a failed reply, which is never saved. */
  failure?: ChatFailure;
  /** Set on a task for the agent; a chat whose first message is one is the agent's. */
  agent?: true;
  /** On the reply that ends a task: the steps the agent took, in order. Its text is the answer, or empty without one. */
  steps?: AgentStep[];
  /** How a task without an answer ended; in memory only, so a reopened chat has none (`Agent.ends`). */
  end?: Exclude<AgentTaskEnd, { kind: "answered" }>;
}

/** The local chat a cloud chat was continued from, as it was titled then. */
export interface ChatLink {
  id: string;
  title: string;
}

/** A chat as saved on this PC. */
export interface SavedChat {
  id: string;
  /** Milliseconds since the epoch. */
  created: number;
  messages: ChatMessage[];
  /** Set on a cloud chat continued from a local chat. */
  continuedFrom: ChatLink | null;
  /** Windows couldn’t open its messages, so it carries none and can only be deleted. */
  unreadable: boolean;
}

export interface SavedChats {
  saving: boolean;
  chats: SavedChat[];
}

export interface Chat extends SavedChat {
  /** Written to this PC, so its new turns are saved. */
  stored: boolean;
  /** A turn was sent here while saving was off, so the chat stays in memory until Cloak closes. */
  memoryOnly: boolean;
  /** The request waiting for its reply, if any. */
  pending: PendingTurn | null;
  /** The rewrite under way in this chat, if any. In memory only, as every field below. */
  rewording: RewordingTurn | null;
  /** The message reworded and waiting for Send, the chat's one open message (`Chat.isOpen`). */
  unsent: UnsentTurn | null;
  /** Why the last rewrite stopped, until the next one starts or the notice is dismissed. */
  stop: RewordStop | null;
}

/** A message being reworded on this PC (`Chat.Rewording`). */
export interface RewordingTurn {
  /** The rewrite's id, which Cancel takes. */
  id: string;
  /** The provider the message was written for. */
  route: DoorRoute;
  original: string;
  /** Milliseconds since the epoch. */
  started: number;
  /** Reword again on the waiting message, rather than a new message from the box. */
  again: boolean;
}

/** A message reworded on this PC and not sent yet. */
export interface UnsentTurn {
  /** The message as written. */
  question: ChatMessage;
  resend: ChatResend;
  /** The reworded text, which can be edited until it is sent. */
  reworded: string;
}

/** Why a rewrite stopped, in the Mac's words (`Chat.Stop`). */
export interface RewordStop {
  title: string;
  detail: string;
  /** A new message whose rewrite stopped, its text and files as written, until they are back in the message box. */
  back: { text: string; files: ChatAttachment[] } | null;
  /** Reword again on the waiting message stopped, so the notice shows on that message. */
  again: boolean;
}

/** A turn sent from a chat and not yet answered. */
export interface PendingTurn {
  turnId: string;
  route: DoorRoute;
  model: string;
  /** Milliseconds since the epoch. */
  started: number;
  /** What Cloak is sending, once a cloud request starts going out. */
  sentRequest?: SentRequest;
  /** The reply as written so far. */
  text: string;
  /** The steps the agent has taken so far; set only on a task. */
  steps?: AgentStep[];
  /** The task as the door reworded it, once it has. */
  reworded?: string;
}

interface Chats {
  /** Newest first. */
  list: Chat[];
  openId: string;
  saving: boolean;
  busy: boolean;
}

/** The first message's first 16 words, on one line. */
export function chatTitle(chat: Chat): string {
  const first = chat.messages[0]?.text ?? chat.unsent?.question.text ?? chat.rewording?.original;
  return first ? first.split(/\s+/).filter(Boolean).slice(0, 16).join(" ") : "New chat";
}

/** A new chat with nothing in it; a continued chat is listed even before its first message. */
export function isEmptyChat(chat: Chat): boolean {
  return (
    !chat.unreadable &&
    chat.messages.length === 0 &&
    chat.continuedFrom === null &&
    chat.rewording === null &&
    chat.unsent === null
  );
}

function blankChat(continuedFrom: ChatLink | null): Chat {
  return {
    id: crypto.randomUUID(),
    created: Date.now(),
    messages: [],
    continuedFrom,
    unreadable: false,
    stored: false,
    memoryOnly: false,
    pending: null,
    rewording: null,
    unsent: null,
    stop: null,
  };
}

/** Opens the empty chat, made if there is none. */
function openEmpty(chats: Chats): Chats {
  const empty = chats.list.find(isEmptyChat);
  if (empty) return { ...chats, openId: empty.id };
  const chat = blankChat(null);
  return { ...chats, list: [chat, ...chats.list], openId: chat.id };
}

/** Keeps the chats `stay` accepts, opening the empty chat if the open one went. */
function keepOnly(chats: Chats, stay: (chat: Chat) => boolean): Chats {
  const list = chats.list.filter(stay);
  return list.some(c => c.id === chats.openId) ? { ...chats, list } : openEmpty({ ...chats, list });
}

/**
 * Removes one chat. If it was open, the chat that takes its place in the list opens,
 * else the one above it (`Chat.swift:1342`), else the empty chat.
 */
function without(chats: Chats, id: string): Chats {
  if (chats.openId !== id) return keepOnly(chats, c => c.id !== id);
  const listed = chats.list.filter(c => !isEmptyChat(c));
  const at = listed.findIndex(c => c.id === id);
  const next = listed[at + 1] ?? listed[at - 1];
  const list = chats.list.filter(c => c.id !== id);
  return next ? { ...chats, list, openId: next.id } : openEmpty({ ...chats, list });
}

export function useChatHistory() {
  const [chats, setChats] = useState(() => openEmpty({ list: [], openId: "", saving: false, busy: true }));
  const [error, setError] = useState("");
  /** The Agent switch: the empty chat's first message is a task, in a zkAPI or Boundless chat. In memory only, off at each launch (`Chat.agentOn`). */
  const [agentOn, setAgentOn] = useState(false);
  // The latest chats for replies that land after the person moved on.
  const latest = useRef(chats);
  const writes = useRef<Promise<unknown>>(Promise.resolve());

  function commit(change: (chats: Chats) => Chats) {
    latest.current = change(latest.current);
    setChats(latest.current);
  }

  function updateChat(id: string, change: (chat: Chat) => Chat) {
    commit(s => ({ ...s, list: s.list.map(c => (c.id === id ? change(c) : c)) }));
  }

  function find(id: string): Chat | undefined {
    return latest.current.list.find(c => c.id === id);
  }

  // Writes reach the disk one at a time, in the order the person acted, so a
  // delete always lands after the chat's own write.
  function write<T>(run: () => Promise<T>): Promise<T> {
    const next = writes.current.then(run);
    writes.current = next.catch(() => undefined);
    return next;
  }

  useEffect(() => {
    let current = true;
    cloakIpc.readChats().then(saved => {
      if (!current) return;
      commit(s => openEmpty({
        ...s,
        saving: saved.saving,
        list: saved.chats.map(chat => ({
          ...chat,
          stored: true,
          memoryOnly: false,
          pending: null,
          rewording: null,
          unsent: null,
          stop: null,
        })),
      }));
    }).catch(() => {
      if (current) setError("Cloak couldn’t open saved chat history. New messages will stay in memory.");
    }).finally(() => { if (current) commit(s => ({ ...s, busy: false })); });
    return () => { current = false; };
  }, []);

  // A cloud request's details reach the chat that is waiting on that turn.
  useEffect(() => {
    let current = true;
    let stop = () => {};
    void cloakIpc.onChatOutgoing(sent => {
      const waiting = latest.current.list.find(c => c.pending?.turnId === sent.turnId);
      if (waiting) updateChat(waiting.id, c => (c.pending ? { ...c, pending: { ...c.pending, sentRequest: sent } } : c));
    }).then(unlisten => {
      if (current) stop = unlisten;
      else unlisten();
    });
    return () => {
      current = false;
      stop();
    };
  }, []);

  /** Writes the chat with its first saved message, while saving is on. */
  async function keep(chatId: string): Promise<boolean> {
    const chat = find(chatId);
    if (!chat || chat.memoryOnly || !latest.current.saving) return false;
    if (chat.stored) return true;
    const kept = await write(() => cloakIpc.createChat(chat.id, chat.created, chat.continuedFrom));
    if (kept) updateChat(chatId, c => ({ ...c, stored: true }));
    return kept;
  }

  // A reply lands in the chat it was asked in, and only a turn sent while
  // saving is on is saved. Once the chat is deleted, both stop. A chat that
  // took a turn while saving was off is never saved in part. A task's turn
  // gathers the agent's steps.
  function beginTurn(chatId: string, turnId: string, route: DoorRoute, model: string, task = false) {
    const saving = latest.current.saving;
    const pending: PendingTurn = { turnId, route, model, started: Date.now(), text: "", ...(task ? { steps: [] } : {}) };
    updateChat(chatId, c => ({ ...c, pending, memoryOnly: c.memoryOnly || !saving }));
    return {
      show(message: ChatMessage) {
        updateChat(chatId, c => ({ ...c, messages: [...c.messages, message] }));
      },
      /** Adds a piece of the reply as it is written. */
      write(piece: string) {
        updateChat(chatId, c =>
          c.pending?.turnId === turnId ? { ...c, pending: { ...c.pending, text: c.pending.text + piece } } : c,
        );
      },
      /** Adds a step the agent took. */
      step(step: AgentStep) {
        updateChat(chatId, c =>
          c.pending?.turnId === turnId && c.pending.steps
            ? { ...c, pending: { ...c.pending, steps: [...c.pending.steps, step] } }
            : c,
        );
      },
      /** Shows the task as the door reworded it. */
      reworded(text: string) {
        updateChat(chatId, c =>
          c.pending?.turnId === turnId ? { ...c, pending: { ...c.pending, reworded: text } } : c,
        );
      },
      /** Shows the turn's whole result in place of the reply written so far. */
      answer(message: ChatMessage) {
        updateChat(chatId, c => ({
          ...c,
          messages: [...c.messages, message],
          pending: c.pending?.turnId === turnId ? { ...c.pending, text: "" } : c.pending,
        }));
      },
      async save(message: ChatMessage) {
        if (!saving) return;
        try {
          if (await keep(chatId)) await write(() => cloakIpc.saveChatMessage(chatId, message));
        } catch {
          if (find(chatId)) setError("Cloak couldn’t save this message. It will stay in memory.");
        }
      },
      end() {
        updateChat(chatId, c => ({ ...c, pending: null }));
      },
    };
  }

  /** Opens the empty chat, and gives its id. */
  function newChat(): string | null {
    if (latest.current.busy) return null;
    commit(openEmpty);
    return latest.current.openId;
  }

  /** Opens a new chat continued from a local chat, and gives its id. */
  function continueChat(from: ChatLink): string | null {
    if (latest.current.busy) return null;
    const chat = blankChat(from);
    commit(s => ({ ...s, list: [chat, ...s.list], openId: chat.id }));
    return chat.id;
  }

  function select(id: string) {
    commit(s => ({ ...s, openId: id }));
  }

  function dismiss(chatId: string, messageId: string) {
    updateChat(chatId, c => ({ ...c, messages: c.messages.filter(m => m.id !== messageId) }));
  }

  /** Changes a chat's rewrite, its waiting message or its stop. A chat deleted meanwhile takes them with it. */
  function reword(chatId: string, change: Partial<Pick<Chat, "rewording" | "unsent" | "stop">>) {
    updateChat(chatId, c => ({ ...c, ...change }));
  }

  /** The chat as it is now, for work that ends after the person moved on. */
  function current(chatId: string): Chat | undefined {
    return find(chatId);
  }

  /** Collects session receipt turn IDs associated with a chat so deleting it prunes its receipts. */
  function receiptTurnIds(chat: Chat): string[] {
    const ids: string[] = [];
    for (const m of chat.messages) {
      if (m.sentRequest?.turnId) ids.push(m.sentRequest.turnId);
    }
    if (chat.pending?.turnId) ids.push(chat.pending.turnId);
    return ids;
  }

  /** Removes the chat at once, then from this PC. A chat still being written is deleted after it. */
  async function remove(id: string): Promise<boolean> {
    const chat = find(id);
    if (!chat || latest.current.busy) return false;
    if (chat.pending) {
      void cloakIpc.stopChatTurn(chat.pending.turnId).catch(() => {});
    }
    const turnIds = receiptTurnIds(chat);
    commit(s => without(s, id));
    try {
      await write(() => cloakIpc.deleteChat(id, turnIds));
      forgetAttachments([chat]);
      return true;
    } catch {
      commit(s => ({ ...s, list: [...s.list, { ...chat, pending: null }].sort((a, b) => b.created - a.created) }));
      setError("Cloak couldn’t delete this chat. Try again.");
      return false;
    }
  }

  /** Turning saving off deletes every saved chat, here and on this PC. */
  async function change(saving: boolean): Promise<boolean> {
    commit(s => ({ ...s, busy: true }));
    const storedChats = !saving ? latest.current.list.filter(c => c.stored) : [];
    const turnIds = storedChats.flatMap(receiptTurnIds);
    for (const chat of storedChats) {
      if (chat.pending) {
        void cloakIpc.stopChatTurn(chat.pending.turnId).catch(() => {});
      }
    }
    try {
      await write(() => cloakIpc.setChatSaving(saving, turnIds));
      if (!saving) forgetAttachments(storedChats);
      commit(s => (saving ? { ...s, saving } : keepOnly({ ...s, saving }, c => !c.stored)));
      setError("");
      return true;
    } catch {
      setError("Cloak couldn’t change chat history. Try again.");
      return false;
    } finally {
      commit(s => ({ ...s, busy: false }));
    }
  }

  const openChat = chats.list.find(c => c.id === chats.openId) as Chat;
  return {
    chats: chats.list,
    openChat,
    saving: chats.saving,
    busy: chats.busy,
    error,
    agentOn,
    setAgentOn,
    beginTurn,
    newChat,
    continueChat,
    select,
    dismiss,
    reword,
    current,
    remove,
    change,
  };
}

export type ChatHistory = ReturnType<typeof useChatHistory>;
