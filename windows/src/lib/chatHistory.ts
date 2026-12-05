import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import type { ChatTurnFailure, ChatTurnRequest, DoorRoute, RagCitationDto } from "../types/cloak";
import { isTauriRuntime } from "./ipc";

/** What a failed turn needs to ask the same question again. */
export type ChatResend = Pick<ChatTurnRequest, "route" | "model" | "prompt" | "allowScrubAndSend">;

/** Why a reply failed, and the question to ask again. */
export interface ChatFailure {
  kind: ChatTurnFailure;
  question: ChatMessage;
  resend: ChatResend;
}

export interface ChatMessage {
  id: string;
  role: "user" | "assistant";
  text: string;
  route: DoorRoute;
  model: string;
  blocked?: boolean;
  secretKinds?: string[];
  entitiesMasked?: number;
  costMicroUsd?: number;
  signatureStatus?: string | null;
  attestationSummary?: string | null;
  citations?: RagCitationDto[];
  guarantees?: string[];
  /** Set only on a failed reply, which is never saved. */
  failure?: ChatFailure;
}

interface StoredHistory {
  sessionId: string | null;
  messages: ChatMessage[];
  unreadable: boolean;
}

export function useChatHistory() {
  const native = isTauriRuntime();
  const [messages, setMessages] = useState<ChatMessage[]>([]);
  const [sessionId, setSessionId] = useState<string | null>(null);
  const [busy, setBusy] = useState(native);
  const [error, setError] = useState("");
  const cleared = useRef(0);

  useEffect(() => {
    if (!native) return;
    let current = true;
    invoke<StoredHistory>("read_chat_history").then(saved => {
      if (!current) return;
      setSessionId(saved.sessionId);
      setMessages(saved.messages);
      if (saved.unreadable) setError("Windows couldn’t open some saved messages for this account.");
    }).catch(() => {
      if (current) setError("Cloak couldn’t open saved chat history. New messages will stay in memory.");
    }).finally(() => { if (current) setBusy(false); });
    return () => { current = false; };
  }, [native]);

  // Each reply has the same consent and clear boundary as its originating prompt.
  function beginTurn() {
    const started = cleared.current;
    return {
      show(message: ChatMessage) {
        if (started === cleared.current) setMessages(prev => [...prev, message]);
      },
      async save(message: ChatMessage) {
        if (!sessionId || started !== cleared.current) return;
        try {
          await invoke("save_chat_message", { sessionId, message });
        } catch {
          if (started === cleared.current) setError("Cloak couldn’t save this message. It will stay in memory.");
        }
      },
    };
  }

  function dismiss(id: string) {
    setMessages(prev => prev.filter(m => m.id !== id));
  }

  async function change(saving: boolean | null): Promise<boolean> {
    setBusy(true);
    try {
      const next = native ? await invoke<string | null>("change_chat_history", { saving }) : null;
      if (saving !== true) {
        cleared.current++;
        setMessages([]);
      }
      setSessionId(next);
      setError("");
      return true;
    } catch {
      setError("Cloak couldn’t change chat history. Try again.");
      return false;
    } finally {
      setBusy(false);
    }
  }

  return { messages, saving: sessionId !== null, busy, error, beginTurn, dismiss, change };
}

export type ChatHistory = ReturnType<typeof useChatHistory>;
