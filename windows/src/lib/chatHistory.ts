import { useEffect, useRef, useState } from "react";
import type {
  AgentStep, AgentTaskEnd, ChatAttachment, ChatTurnFailure, ChatTurnRequest, CloudUsageReceipt,
  DoorRoute, NearSignature, RagCitationDto, SentRequest, SurplusTurnReceipt, TokenCounts, VenicePays,
} from "../types/cloak";
import { cloakIpc } from "./ipc";

export type ChatResend = Pick<ChatTurnRequest, "route" | "model" | "prompt" | "wording" | "allowScrubAndSend" | "allowDegradedNeural" | "attachments" | "pays">;

export interface SentAttachment { id: string; name: string; truncated: boolean; kind?: ChatAttachment["kind"]; detail?: string | null; }

const attachmentTexts = new Map<string, ChatAttachment>();

export function holdAttachment(file: ChatAttachment): SentAttachment {
  const id = crypto.randomUUID();
  attachmentTexts.set(id, file);
  return { id, name: file.name, truncated: file.truncated, kind: file.kind, detail: file.detail ?? null };
}

export const heldAttachment = (id: string): ChatAttachment | undefined => attachmentTexts.get(id);

function forgetAttachments(chats: Chat[]) {
  for (const c of chats) for (const m of c.messages) m.attachments?.forEach((f) => attachmentTexts.delete(f.id));
}

export interface ChatFailure { kind: ChatTurnFailure; stopped: boolean; question: ChatMessage; resend: ChatResend; }

export interface ChatMessage {
  id: string; role: "user" | "assistant"; text: string; reworded?: string;
  route: DoorRoute; model: string; pays?: VenicePays; blocked?: boolean;
  neuralPiiBlocked?: boolean; degradedPrivacyReason?: string | null;
  secretKinds?: string[]; entitiesMasked?: number; costMicroUsd?: number;
  nearSignature?: NearSignature; sentRequest?: SentRequest; attestationSummary?: string | null;
  citations?: RagCitationDto[]; guarantees?: string[]; attachments?: SentAttachment[];
  tokens?: TokenCounts; surplusReceipt?: SurplusTurnReceipt | null; usageReceipt?: CloudUsageReceipt | null;
  restoredCount?: number; failure?: ChatFailure; agent?: true;
  steps?: AgentStep[]; end?: Exclude<AgentTaskEnd, { kind: "answered" }>;
}

export interface ChatLink { id: string; title: string; }

export interface SavedChat {
  id: string; created: number; messages: ChatMessage[];
  continuedFrom: ChatLink | null; unreadable: boolean;
}

export interface SavedChats { saving: boolean; chats: SavedChat[]; }

export interface Chat extends SavedChat {
  stored: boolean; memoryOnly: boolean; pending: PendingTurn | null;
  rewording: RewordingTurn | null; unsent: UnsentTurn | null; stop: RewordStop | null;
}

export interface RewordingTurn { id: string; route: DoorRoute; original: string; started: number; again: boolean; }
export interface UnsentTurn { question: ChatMessage; resend: ChatResend; reworded: string; }
export interface RewordStop { title: string; detail: string; back: { text: string; files: ChatAttachment[] } | null; again: boolean; }
export interface PendingTurn { turnId: string; route: DoorRoute; model: string; started: number; sentRequest?: SentRequest; text: string; steps?: AgentStep[]; reworded?: string; }

interface Chats { list: Chat[]; openId: string; saving: boolean; busy: boolean; }

export function chatTitle(chat: Chat): string {
  const first = chat.messages[0]?.text ?? chat.unsent?.question.text ?? chat.rewording?.original;
  return first ? first.split(/\s+/).filter(Boolean).slice(0, 16).join(" ") : "New chat";
}

export function isEmptyChat(c: Chat): boolean {
  return !c.unreadable && c.messages.length === 0 && c.continuedFrom === null && c.rewording === null && c.unsent === null;
}

const blankChat = (continuedFrom: ChatLink | null): Chat => ({
  id: crypto.randomUUID(), created: Date.now(), messages: [], continuedFrom,
  unreadable: false, stored: false, memoryOnly: false, pending: null, rewording: null, unsent: null, stop: null,
});

function openEmpty(chats: Chats): Chats {
  const empty = chats.list.find(isEmptyChat);
  if (empty) return { ...chats, openId: empty.id };
  const chat = blankChat(null);
  return { ...chats, list: [chat, ...chats.list], openId: chat.id };
}

function keepOnly(chats: Chats, stay: (chat: Chat) => boolean): Chats {
  const list = chats.list.filter(stay);
  return list.some((c) => c.id === chats.openId) ? { ...chats, list } : openEmpty({ ...chats, list });
}

function without(chats: Chats, id: string): Chats {
  if (chats.openId !== id) return keepOnly(chats, (c) => c.id !== id);
  const listed = chats.list.filter((c) => !isEmptyChat(c));
  const at = listed.findIndex((c) => c.id === id);
  const next = listed[at + 1] ?? listed[at - 1];
  const list = chats.list.filter((c) => c.id !== id);
  return next ? { ...chats, list, openId: next.id } : openEmpty({ ...chats, list });
}

const receiptTurnIds = (chat: Chat): string[] => [
  ...chat.messages.flatMap((m) => (m.sentRequest?.turnId ? [m.sentRequest.turnId] : [])),
  ...(chat.pending?.turnId ? [chat.pending.turnId] : []),
];

export function useChatHistory() {
  const [chats, setChats] = useState(() => openEmpty({ list: [], openId: "", saving: false, busy: true }));
  const [error, setError] = useState("");
  const [agentOn, setAgentOn] = useState(false);
  const latest = useRef(chats);
  const writes = useRef<Promise<unknown>>(Promise.resolve());

  const commit = (change: (c: Chats) => Chats) => { latest.current = change(latest.current); setChats(latest.current); };
  const updateChat = (id: string, change: (c: Chat) => Chat) => commit((s) => ({ ...s, list: s.list.map((c) => (c.id === id ? change(c) : c)) }));
  const find = (id: string) => latest.current.list.find((c) => c.id === id);
  const write = <T,>(run: () => Promise<T>): Promise<T> => {
    const next = writes.current.then(run);
    writes.current = next.catch(() => undefined);
    return next;
  };

  useEffect(() => {
    let alive = true;
    cloakIpc.readChats().then((saved) => {
      if (!alive) return;
      commit((s) => openEmpty({
        ...s, saving: saved.saving,
        list: saved.chats.map((c) => ({ ...c, stored: true, memoryOnly: false, pending: null, rewording: null, unsent: null, stop: null })),
      }));
    }).catch(() => {
      if (alive) setError("Cloak couldn’t open saved chat history. New messages will stay in memory.");
    }).finally(() => { if (alive) commit((s) => ({ ...s, busy: false })); });
    return () => { alive = false; };
  }, []);

  useEffect(() => {
    let alive = true, stop = () => {};
    void cloakIpc.onChatOutgoing((sent) => {
      const w = latest.current.list.find((c) => c.pending?.turnId === sent.turnId);
      if (w) updateChat(w.id, (c) => (c.pending ? { ...c, pending: { ...c.pending, sentRequest: sent } } : c));
    }).then((u) => { if (alive) stop = u; else u(); });
    return () => { alive = false; stop(); };
  }, []);

  async function keep(chatId: string): Promise<boolean> {
    const chat = find(chatId);
    if (!chat || chat.memoryOnly || !latest.current.saving) return false;
    if (chat.stored) return true;
    const kept = await write(() => cloakIpc.createChat(chat.id, chat.created, chat.continuedFrom));
    if (kept) updateChat(chatId, (c) => ({ ...c, stored: true }));
    return kept;
  }

  function beginTurn(chatId: string, turnId: string, route: DoorRoute, model: string, task = false) {
    const saving = latest.current.saving;
    const pending: PendingTurn = { turnId, route, model, started: Date.now(), text: "", ...(task ? { steps: [] } : {}) };
    updateChat(chatId, (c) => ({ ...c, pending, memoryOnly: c.memoryOnly || !saving }));
    const patchPending = (fn: (p: PendingTurn) => PendingTurn) =>
      updateChat(chatId, (c) => (c.pending?.turnId === turnId ? { ...c, pending: fn(c.pending) } : c));
    return {
      show: (m: ChatMessage) => updateChat(chatId, (c) => ({ ...c, messages: [...c.messages, m] })),
      write: (piece: string) => patchPending((p) => ({ ...p, text: p.text + piece })),
      step: (step: AgentStep) => patchPending((p) => (p.steps ? { ...p, steps: [...p.steps, step] } : p)),
      reworded: (text: string) => patchPending((p) => ({ ...p, reworded: text })),
      answer: (m: ChatMessage) => updateChat(chatId, (c) => ({
        ...c, messages: [...c.messages, m], pending: c.pending?.turnId === turnId ? { ...c.pending, text: "" } : c.pending,
      })),
      async save(m: ChatMessage) {
        if (!saving) return;
        try { if (await keep(chatId)) await write(() => cloakIpc.saveChatMessage(chatId, m)); }
        catch { if (find(chatId)) setError("Cloak couldn’t save this message. It will stay in memory."); }
      },
      end: () => updateChat(chatId, (c) => ({ ...c, pending: null })),
    };
  }

  const newChat = (): string | null => {
    if (latest.current.busy) return null;
    commit(openEmpty);
    return latest.current.openId;
  };
  const continueChat = (from: ChatLink): string | null => {
    if (latest.current.busy) return null;
    const chat = blankChat(from);
    commit((s) => ({ ...s, list: [chat, ...s.list], openId: chat.id }));
    return chat.id;
  };
  const select = (id: string) => commit((s) => ({ ...s, openId: id }));
  const dismiss = (chatId: string, msgId: string) => updateChat(chatId, (c) => ({ ...c, messages: c.messages.filter((m) => m.id !== msgId) }));
  const reword = (chatId: string, patch: Partial<Pick<Chat, "rewording" | "unsent" | "stop">>) => updateChat(chatId, (c) => ({ ...c, ...patch }));

  async function remove(id: string): Promise<boolean> {
    const chat = find(id);
    if (!chat || latest.current.busy) return false;
    if (chat.pending) void cloakIpc.stopChatTurn(chat.pending.turnId).catch(() => {});
    const turnIds = receiptTurnIds(chat);
    commit((s) => without(s, id));
    try {
      await write(() => cloakIpc.deleteChat(id, turnIds));
      forgetAttachments([chat]);
      return true;
    } catch {
      commit((s) => ({ ...s, list: [...s.list, { ...chat, pending: null }].sort((a, b) => b.created - a.created) }));
      setError("Cloak couldn’t delete this chat. Try again.");
      return false;
    }
  }

  async function change(saving: boolean): Promise<boolean> {
    commit((s) => ({ ...s, busy: true }));
    const storedChats = saving ? [] : latest.current.list.filter((c) => c.stored);
    const turnIds = storedChats.flatMap(receiptTurnIds);
    for (const c of storedChats) if (c.pending) void cloakIpc.stopChatTurn(c.pending.turnId).catch(() => {});
    try {
      await write(() => cloakIpc.setChatSaving(saving, turnIds));
      if (!saving) forgetAttachments(storedChats);
      commit((s) => (saving ? { ...s, saving } : keepOnly({ ...s, saving }, (c) => !c.stored)));
      setError("");
      return true;
    } catch {
      setError("Cloak couldn’t change chat history. Try again.");
      return false;
    } finally {
      commit((s) => ({ ...s, busy: false }));
    }
  }

  return {
    chats: chats.list, openChat: chats.list.find((c) => c.id === chats.openId) as Chat,
    saving: chats.saving, busy: chats.busy, error, agentOn, setAgentOn,
    beginTurn, newChat, continueChat, select, dismiss, reword, current: find, remove, change,
  };
}

export type ChatHistory = ReturnType<typeof useChatHistory>;
