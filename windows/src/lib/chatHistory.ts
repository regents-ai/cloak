import { useEffect, useRef, useState } from "react";
import type { AgentStep, AgentTaskEnd, ChatAttachment, ChatTurnFailure, ChatTurnRequest, CloudUsageReceipt, DoorRoute, NearSignature, NearTraceTurnInput, PhalaProof, PhalaReceipt, RagCitationDto, SentRequest, SurplusTurnReceipt, TokenCounts, VenicePays } from "../types/cloak";
import { useTauriEvent } from "./hooks";
import { cloakIpc } from "./ipc";

export type ChatResend = Pick<ChatTurnRequest, "route" | "model" | "prompt" | "wording" | "allowScrubAndSend" | "allowDegradedNeural" | "attachments" | "pays">;
export interface ChatFailure { kind: ChatTurnFailure; stopped: boolean; question: ChatMessage; resend: ChatResend; }
export interface ChatMessage {
  id: string; role: "user" | "assistant"; text: string; reworded?: string; route: DoorRoute; model: string; pays?: VenicePays;
  blocked?: boolean; neuralPiiBlocked?: boolean; degradedPrivacyReason?: string | null; secretKinds?: string[]; entitiesMasked?: number;
  costMicroUsd?: number; nearSignature?: NearSignature; sentRequest?: SentRequest; attestationSummary?: string | null;
  citations?: RagCitationDto[]; guarantees?: string[]; attachments?: Array<{ id: string; name: string; truncated: boolean; kind?: ChatAttachment["kind"]; detail?: string | null }>;
  tokens?: TokenCounts; surplusReceipt?: SurplusTurnReceipt | null; usageReceipt?: CloudUsageReceipt | null; restoredCount?: number;
  phalaReceipt?: PhalaReceipt | null; phalaProof?: PhalaProof | null;
  failure?: ChatFailure; agent?: true; steps?: AgentStep[]; end?: Exclude<AgentTaskEnd, { kind: "answered" }>;
}
export interface ChatLink { id: string; title: string; }
export interface SavedChats { saving: boolean; chats: Array<{ id: string; created: number; messages: ChatMessage[]; continuedFrom: ChatLink | null; unreadable: boolean }>; }
export interface UnsentTurn { question: ChatMessage; resend: ChatResend; reworded: string; }
export interface RewordStop { title: string; detail: string; back: { text: string; files: ChatAttachment[] } | null; again: boolean; }
export interface PendingTurn { turnId: string; route: DoorRoute; model: string; started: number; sentRequest?: SentRequest; text: string; steps?: AgentStep[]; reworded?: string; }
export interface Chat { id: string; created: number; messages: ChatMessage[]; continuedFrom: ChatLink | null; unreadable: boolean; stored: boolean; memoryOnly: boolean; pending: PendingTurn | null; rewording: { id: string; route: DoorRoute; original: string; started: number; again: boolean } | null; unsent: UnsentTurn | null; stop: RewordStop | null; }
interface Chats { list: Chat[]; openId: string; saving: boolean; busy: boolean; }

const MAX_HELD_ATTACHMENTS = 24;
const attachmentTexts = new Map<string, ChatAttachment>();
export function holdAttachment(file: ChatAttachment) {
  const id = crypto.randomUUID();
  attachmentTexts.set(id, file);
  while (attachmentTexts.size > MAX_HELD_ATTACHMENTS) attachmentTexts.delete(attachmentTexts.keys().next().value!);
  return { id, name: file.name, truncated: file.truncated, kind: file.kind, detail: file.detail ?? null };
}
export const heldAttachment = (id: string) => attachmentTexts.get(id);
const forgetAttachments = (chats: Chat[]) => chats.forEach((c) => c.messages.forEach((m) => m.attachments?.forEach((f) => attachmentTexts.delete(f.id))));

export const chatTitle = (chat: Chat): string => {
  const first = chat.messages[0]?.text ?? chat.unsent?.question.text ?? chat.rewording?.original;
  const joined = first ? first.split(/\s+/).filter(Boolean).slice(0, 16).join(" ") : "";
  return joined || "New chat";
};
export const isEmptyChat = (c: Chat) => !c.unreadable && c.messages.length === 0 && c.continuedFrom === null && c.rewording === null && c.unsent === null;
export function extractNearTraceTurns(chat: Chat): NearTraceTurnInput[] {
  if (!chat.stored) return [];
  const turns: NearTraceTurnInput[] = [];
  for (let i = 0; i < chat.messages.length; i++) {
    const msg = chat.messages[i], reply = chat.messages[i + 1], sent = reply?.sentRequest?.message ?? "";
    if (msg.role === "user" && reply?.role === "assistant" && !reply.blocked && !reply.failure && sent.trim() && reply.text.trim()) turns.push({ sent, answer: reply.text });
  }
  return turns;
}
const liveChat = (base: SavedChats["chats"][number], stored: boolean): Chat => ({ ...base, stored, memoryOnly: false, pending: null, rewording: null, unsent: null, stop: null });
const blankChat = (continuedFrom: ChatLink | null): Chat => liveChat({ id: crypto.randomUUID(), created: Date.now(), messages: [], continuedFrom, unreadable: false }, false);
const openEmpty = (chats: Chats): Chats => {
  const empty = chats.list.find(isEmptyChat);
  if (empty) return { ...chats, openId: empty.id };
  const chat = blankChat(null);
  return { ...chats, list: [chat, ...chats.list], openId: chat.id };
};
const keepOnly = (chats: Chats, stay: (c: Chat) => boolean): Chats => { const list = chats.list.filter(stay); return list.some((c) => c.id === chats.openId) ? { ...chats, list } : openEmpty({ ...chats, list }); };
function without(chats: Chats, id: string): Chats {
  if (chats.openId !== id) return keepOnly(chats, (c) => c.id !== id);
  const listed = chats.list.filter((c) => !isEmptyChat(c)), at = listed.findIndex((c) => c.id === id), next = listed[at + 1] ?? listed[at - 1], list = chats.list.filter((c) => c.id !== id);
  return next ? { ...chats, list, openId: next.id } : openEmpty({ ...chats, list });
}
const receiptTurnIds = (c: Chat): string[] => [...c.messages.flatMap((m) => (m.sentRequest?.turnId ? [m.sentRequest.turnId] : [])), ...(c.pending?.turnId ? [c.pending.turnId] : [])];

export function useChatHistory() {
  const [chats, setChats] = useState(() => openEmpty({ list: [], openId: "", saving: false, busy: true }));
  const [error, setError] = useState(""), [agentOn, setAgentOn] = useState(false);
  const latest = useRef(chats), writes = useRef<Promise<unknown>>(Promise.resolve());
  const commit = (change: (c: Chats) => Chats) => { latest.current = change(latest.current); setChats(latest.current); };
  const updateChat = (id: string, change: (c: Chat) => Chat) => commit((s) => ({ ...s, list: s.list.map((c) => (c.id === id ? change(c) : c)) }));
  const find = (id: string) => latest.current.list.find((c) => c.id === id);
  const write = <T,>(run: () => Promise<T>): Promise<T> => { const next = writes.current.then(run); writes.current = next.catch(() => undefined); return next; };

  useEffect(() => {
    let alive = true;
    cloakIpc.readChats().then((saved) => { if (alive) commit((s) => openEmpty({ ...s, saving: saved.saving, list: saved.chats.map((c) => liveChat(c, true)) })); })
      .catch(() => { if (alive) setError("Cloak couldn’t open saved chat history. New messages will stay in memory."); })
      .finally(() => { if (alive) commit((s) => ({ ...s, busy: false })); });
    return () => { alive = false; };
  }, []);

  useTauriEvent(cloakIpc.onChatOutgoing, (sent) => {
    const w = latest.current.list.find((c) => c.pending?.turnId === sent.turnId);
    if (w) updateChat(w.id, (c) => (c.pending ? { ...c, pending: { ...c.pending, sentRequest: sent } } : c));
  });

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
    updateChat(chatId, (c) => ({ ...c, pending: { turnId, route, model, started: Date.now(), text: "", ...(task ? { steps: [] } : {}) }, memoryOnly: c.memoryOnly || !saving }));
    const patch = (fn: (p: PendingTurn) => PendingTurn) => updateChat(chatId, (c) => (c.pending?.turnId === turnId ? { ...c, pending: fn(c.pending) } : c));
    return {
      show: (m: ChatMessage) => updateChat(chatId, (c) => ({ ...c, messages: [...c.messages, m] })),
      write: (piece: string) => patch((p) => ({ ...p, text: p.text + piece })),
      step: (step: AgentStep) => patch((p) => (p.steps ? { ...p, steps: [...p.steps, step] } : p)),
      reworded: (text: string) => patch((p) => ({ ...p, reworded: text })),
      answer: (m: ChatMessage) => updateChat(chatId, (c) => ({ ...c, messages: [...c.messages, m], pending: c.pending?.turnId === turnId ? { ...c.pending, text: "" } : c.pending })),
      async save(m: ChatMessage) { if (saving) try { if (await keep(chatId)) await write(() => cloakIpc.saveChatMessage(chatId, m)); } catch { if (find(chatId)) setError("Cloak couldn’t save this message. It will stay in memory."); } },
      end: () => updateChat(chatId, (c) => (c.pending?.turnId === turnId ? { ...c, pending: null } : c)),
    };
  }

  async function remove(id: string): Promise<boolean> {
    const chat = find(id);
    if (!chat || latest.current.busy) return false;
    if (chat.pending) void cloakIpc.stopChatTurn(chat.pending.turnId).catch(() => {});
    if (chat.pending?.steps) void cloakIpc.stopAgentTask(chat.id).catch(() => {});
    if (chat.rewording) void cloakIpc.cancelReword(chat.rewording.id).catch(() => {});
    const prevOpenId = latest.current.openId, turnIds = receiptTurnIds(chat);
    commit((s) => without(s, id));
    try { await write(() => cloakIpc.deleteChat(id, turnIds)); forgetAttachments([chat]); return true; }
    catch {
      commit((s) => {
        const list = s.list.some((c) => c.id === id) ? s.list : [...s.list, { ...chat, pending: null, rewording: null }].sort((a, b) => b.created - a.created);
        return { ...s, list, openId: prevOpenId === id ? id : s.openId };
      });
      setError("Cloak couldn’t delete this chat. Try again.");
      return false;
    }
  }

  async function change(saving: boolean): Promise<boolean> {
    commit((s) => ({ ...s, busy: true }));
    const stored = saving ? [] : latest.current.list.filter((c) => c.stored), turnIds = stored.flatMap(receiptTurnIds);
    stored.forEach((c) => {
      if (c.pending) void cloakIpc.stopChatTurn(c.pending.turnId).catch(() => {});
      if (c.pending?.steps) void cloakIpc.stopAgentTask(c.id).catch(() => {});
      if (c.rewording) void cloakIpc.cancelReword(c.rewording.id).catch(() => {});
    });
    try {
      await write(() => cloakIpc.setChatSaving(saving, turnIds));
      if (!saving) forgetAttachments(stored);
      commit((s) => (saving ? { ...s, saving } : keepOnly({ ...s, saving }, (c) => !c.stored)));
      setError(""); return true;
    } catch { setError("Cloak couldn’t change chat history. Try again."); return false; }
    finally { commit((s) => ({ ...s, busy: false })); }
  }

  return {
    chats: chats.list, openChat: chats.list.find((c) => c.id === chats.openId) as Chat,
    saving: chats.saving, busy: chats.busy, error, agentOn, setAgentOn, beginTurn, current: find, remove, change,
    newChat: (): string | null => (latest.current.busy ? null : (commit(openEmpty), latest.current.openId)),
    continueChat: (from: ChatLink): string | null => { if (latest.current.busy) return null; const c = blankChat(from); commit((s) => ({ ...s, list: [c, ...s.list], openId: c.id })); return c.id; },
    select: (id: string) => commit((s) => ({ ...s, openId: id })),
    dismiss: (chatId: string, msgId: string) => updateChat(chatId, (c) => ({ ...c, messages: c.messages.filter((m) => m.id !== msgId) })),
    reword: (chatId: string, patch: Partial<Pick<Chat, "rewording" | "unsent" | "stop">>) => updateChat(chatId, (c) => ({ ...c, ...patch })),
  };
}
export type ChatHistory = ReturnType<typeof useChatHistory>;
