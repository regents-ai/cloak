import { useEffect, useEffectEvent, useRef, useState } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  Check,
  CircleStop,
  Cloud,
  Copy,
  Eraser,
  Laptop,
  MessageSquare,
  Send,
  ShieldAlert,
  ShieldCheck,
  X,
} from "lucide-react";
import {
  routeAllowedInProfile,
  type AppStateSnapshot,
  type ChatTurnResponse,
  type DoorRoute,
  type ScrubPreviewResult,
} from "../types/cloak";
import { cloakIpc, isTauriRuntime } from "../lib/ipc";
import { NEAR_DEFAULT_MODEL } from "../lib/models";
import { CloakTileLogo } from "../components/BrandMark";
import { AnswerText } from "../components/AnswerText";
import { StatusPill } from "../components/Controls";

interface QuickBarWindowProps {
  onCloseBrowserPreview?: () => void;
}

export function QuickBarWindow({ onCloseBrowserPreview }: QuickBarWindowProps) {
  const [state, setState] = useState<AppStateSnapshot | null>(null);
  const [route, setRoute] = useState<DoorRoute>("local");
  const [input, setInput] = useState("");
  const [preview, setPreview] = useState<ScrubPreviewResult | null>(null);
  const [reply, setReply] = useState<ChatTurnResponse | null>(null);
  /** The turn being answered, with the model it was asked of. */
  const [turn, setTurn] = useState<{ id: string; model: string } | null>(null);
  /** Reply text as it arrives. */
  const [answer, setAnswer] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [scrubCopied, setScrubCopied] = useState(false);
  // Pieces and results of a turn that was stopped by closing are dropped.
  const currentTurn = useRef<string | null>(null);

  /** Hides the Quick Bar, stopping its answer and clearing it, as on the Mac (`QuickPrompt.swift:219`). */
  const dismiss = async () => {
    const running = currentTurn.current;
    currentTurn.current = null;
    if (running !== null) cloakIpc.stopChatTurn(running).catch((err) => setError(String(err)));
    setTurn(null);
    setInput("");
    setReply(null);
    setAnswer("");
    setError(null);
    if (isTauriRuntime()) {
      await getCurrentWindow().hide();
    } else {
      onCloseBrowserPreview?.();
    }
  };

  const onKeyDown = useEffectEvent((e: KeyboardEvent) => {
    if (e.key === "Escape") {
      e.preventDefault();
      void dismiss();
    }
  });

  useEffect(() => {
    let unlisten: (() => void) | undefined;
    void cloakIpc.getAppState().then(setState);
    void cloakIpc.onStateChanged(setState).then((fn) => {
      unlisten = fn;
    });

    const onKey = (e: KeyboardEvent) => onKeyDown(e);
    window.addEventListener("keydown", onKey);
    return () => {
      unlisten?.();
      window.removeEventListener("keydown", onKey);
    };
  }, []);

  useEffect(() => {
    if (state && !routeAllowedInProfile(route, state.securityProfile)) {
      setRoute("local");
    }
  }, [state, route]);

  useEffect(() => {
    const trimmed = input.trim();
    if (!trimmed) {
      setPreview(null);
      return;
    }
    const timer = window.setTimeout(() => {
      void cloakIpc
        .scrubPreview(trimmed, state?.firewallSnapshot.maskEntities ?? true)
        .then(setPreview);
    }, 80);
    return () => window.clearTimeout(timer);
  }, [input, state?.firewallSnapshot.maskEntities]);

  const cloudAllowed = state ? routeAllowedInProfile("near", state.securityProfile) : false;

  const handleInstantScrub = async () => {
    const trimmed = input.trim();
    if (!trimmed) return;
    const res = await cloakIpc.scrubPreview(
      trimmed,
      state?.firewallSnapshot.maskEntities ?? true
    );
    setInput(res.scrubbed);
    setPreview(res);
    try {
      await navigator.clipboard.writeText(res.scrubbed);
    } catch {
      // Clipboard write may be denied in unprivileged browser preview
    }
    setScrubCopied(true);
    window.setTimeout(() => setScrubCopied(false), 1500);
  };

  const handleSubmit = async (e?: React.FormEvent) => {
    e?.preventDefault();
    const trimmed = input.trim();
    if (!trimmed || turn !== null || !state) return;
    const id = crypto.randomUUID();
    const model = route === "local" ? state.defaultModel : (state.chatModels.near ?? NEAR_DEFAULT_MODEL);
    const current = () => currentTurn.current === id;
    currentTurn.current = id;
    setTurn({ id, model });
    setReply(null);
    setAnswer("");
    setError(null);
    try {
      const response = await cloakIpc.sendChatTurn(
        { turnId: id, route, model, prompt: trimmed, history: [], attachments: [], allowScrubAndSend: false },
        (piece) => {
          if (current()) setAnswer((text) => text + piece);
        },
      );
      if (current()) setReply(response);
    } catch (err) {
      if (current()) setError(String(err));
    } finally {
      if (current()) {
        currentTurn.current = null;
        setTurn(null);
      }
    }
  };

  /** Stop, as on the Mac (`QuickPrompt.swift:696`): what has arrived stays. */
  const stopAnswer = () => {
    if (turn) cloakIpc.stopChatTurn(turn.id).catch((err) => setError(String(err)));
  };

  // The answer as it arrives, what had arrived when it was stopped, or the whole answer.
  const answerText =
    reply === null || reply.stopped ? answer : reply.blocked || reply.failure ? "" : reply.reply;

  /** Copy Answer copies the answer and hides the Quick Bar (`QuickPrompt.swift:460`). */
  const copyAnswer = async () => {
    const text = answerText.trim();
    if (!text) return;
    try {
      await navigator.clipboard.writeText(text);
    } catch (err) {
      setError(String(err));
      return;
    }
    await dismiss();
  };

  /** Open in Chat: the text goes to a new chat's message box, unsent (`QuickPrompt.swift:325`). */
  const openInChat = async () => {
    const text = input.trim();
    if (!text) return;
    await dismiss();
    await cloakIpc.openChatWithDraft(text);
  };

  return (
    <div
      className="flex h-full w-full flex-col overflow-hidden rounded-[12px]"
      style={{
        background: "var(--bg-card)",
        border: "1px solid var(--border-strong)",
        boxShadow: "var(--shadow-float)",
      }}
    >
      {/* Draggable Header */}
      <div
        data-tauri-drag-region
        className="flex items-center justify-between gap-2 px-4 py-2.5 select-none"
        style={{
          background: "var(--bg-mica)",
          borderBottom: "1px solid var(--border-hairline)",
        }}
      >
        <div data-tauri-drag-region className="flex items-center gap-2 min-w-0">
          <CloakTileLogo size={22} />
          <span className="text-[13px] font-semibold tracking-tight">
            Cloak Quick Bar
          </span>
          <kbd
            className="font-mono-cloak rounded px-1.5 py-0.5 text-[10.5px]"
            style={{
              background: "var(--bg-card)",
              border: "1px solid var(--border-hairline)",
              color: "var(--text-muted)",
            }}
          >
            Alt+Space
          </kbd>
        </div>

        <div className="flex items-center gap-1.5">
          {/* Local / Private Cloud Toggle */}
          <div
            role="group"
            aria-label="Quick Bar route"
            className="inline-flex rounded-[6px] p-0.5"
            style={{
              background: "var(--bg-card)",
              border: "1px solid var(--border-hairline)",
            }}
          >
            <button
              type="button"
              aria-pressed={route === "local"}
              onClick={() => setRoute("local")}
              className="inline-flex items-center gap-1 rounded-[5px] px-2 py-1 text-[11.5px] font-medium cursor-pointer"
              style={
                route === "local"
                  ? { background: "var(--cta-bg)", color: "var(--cta-text)" }
                  : { color: "var(--text-secondary)" }
              }
            >
              <Laptop aria-hidden="true" className="h-3 w-3" />
              Local
            </button>
            <button
              type="button"
              disabled={!cloudAllowed}
              aria-pressed={route === "near"}
              onClick={() => cloudAllowed && setRoute("near")}
              title={
                cloudAllowed
                  ? "Send scrubbed prompt to NEAR TEE"
                  : "Blocked by current Security Profile"
              }
              className="inline-flex items-center gap-1 rounded-[5px] px-2 py-1 text-[11.5px] font-medium cursor-pointer disabled:opacity-40 disabled:cursor-not-allowed"
              style={
                route === "near"
                  ? { background: "var(--cta-bg)", color: "var(--cta-text)" }
                  : { color: "var(--text-secondary)" }
              }
            >
              <Cloud aria-hidden="true" className="h-3 w-3" />
              Cloud
            </button>
          </div>

          <button
            type="button"
            onClick={() => void dismiss()}
            aria-label="Close Quick Bar"
            className="inline-flex h-7 w-7 items-center justify-center rounded-[6px] cursor-pointer"
            style={{ color: "var(--text-secondary)", background: "var(--bg-hover)" }}
          >
            <X aria-hidden="true" className="h-4 w-4" />
          </button>
        </div>
      </div>

      {/* Composer */}
      <form onSubmit={(e) => void handleSubmit(e)} className="p-3.5 space-y-2.5">
        <label htmlFor="quickbar-prompt" className="sr-only">
          Quick prompt or paste text to scrub secrets
        </label>
        <textarea
          id="quickbar-prompt"
          autoFocus
          rows={3}
          value={input}
          onChange={(e) => setInput(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" && !e.shiftKey) {
              e.preventDefault();
              void handleSubmit();
            }
          }}
          placeholder="Ask locally or paste text to scrub API keys, private keys & emails in 0ms… (Enter to ask)"
          className="cloak-input w-full resize-none"
        />

        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex items-center gap-2 min-w-0">
            {preview && preview.secretCount > 0 ? (
              <StatusPill
                tone="red"
                icon={<ShieldAlert aria-hidden="true" className="h-3 w-3" />}
              >
                {preview.secretCount} secret(s): {preview.secretKinds.join(", ")}
              </StatusPill>
            ) : preview && preview.entityCount > 0 ? (
              <StatusPill tone="amber">
                {preview.entityCount} personal detail(s)
              </StatusPill>
            ) : (
              <span className="inline-flex items-center gap-1 text-[11.5px]" style={{ color: "var(--text-muted)" }}>
                <ShieldCheck aria-hidden="true" className="h-3.5 w-3.5" style={{ color: "var(--status-green)" }} />
                0ms local secret scan active
              </span>
            )}
          </div>

          <div className="flex items-center gap-2">
            <button
              type="button"
              disabled={!input.trim()}
              onClick={() => void openInChat().catch((err) => setError(String(err)))}
              title="Open this text in a new chat"
              className="cloak-btn-secondary inline-flex items-center gap-1.5"
            >
              <MessageSquare aria-hidden="true" className="h-3.5 w-3.5" />
              Open in Chat
            </button>
            <button
              type="button"
              disabled={!input.trim()}
              onClick={() => void handleInstantScrub()}
              className="cloak-btn-secondary inline-flex items-center gap-1.5"
            >
              {scrubCopied ? (
                <>
                  <Check aria-hidden="true" className="h-3.5 w-3.5" style={{ color: "var(--status-green)" }} />
                  Scrubbed &amp; Copied
                </>
              ) : (
                <>
                  <Eraser aria-hidden="true" className="h-3.5 w-3.5" />
                  Scrub Secrets
                </>
              )}
            </button>
            {turn ? (
              <button
                type="button"
                onClick={stopAnswer}
                className="cloak-btn-primary inline-flex items-center gap-1.5"
              >
                <CircleStop aria-hidden="true" className="h-3.5 w-3.5" />
                Stop
              </button>
            ) : (
              <button
                type="submit"
                disabled={!input.trim()}
                className="cloak-btn-primary inline-flex items-center gap-1.5"
              >
                <Send aria-hidden="true" className="h-3.5 w-3.5" />
                Ask
              </button>
            )}
          </div>
        </div>
      </form>

      {/* Output Area */}
      <div
        className="flex-1 overflow-y-auto px-4 py-3 text-[12.5px]"
        style={{
          background: "var(--bg-card-subtle)",
          borderTop: "1px solid var(--border-hairline)",
        }}
      >
        {error !== null && (
          <p role="alert" className="mb-2" style={{ color: "var(--status-red)" }}>
            {error}
          </p>
        )}
        {turn ? (
          <div className="space-y-1.5">
            <div className="flex items-center justify-between gap-2">
              <span className="text-[11.5px] font-semibold">{turn.model}</span>
              <StatusPill tone="neutral">Answering</StatusPill>
            </div>
            {answer !== "" && <AnswerText text={answer} />}
          </div>
        ) : reply ? (
          <div className="space-y-1.5">
            <div className="flex items-center justify-between gap-2">
              <span className="text-[11.5px] font-semibold">
                {reply.model}
              </span>
              <StatusPill tone={reply.blocked ? "red" : reply.failure ? "amber" : "green"}>
                {reply.blocked
                  ? "Blocked"
                  : reply.stopped
                    ? "Stopped"
                    : reply.failure
                      ? "Not answered"
                      : reply.route === "local" ? "On-device" : "Scrubbed"}
              </StatusPill>
            </div>
            {reply.stopped ? (
              answer !== "" ? (
                <AnswerText text={answer} />
              ) : (
                <p style={{ color: "var(--text-secondary)" }}>{reply.reply || "Nothing left this PC."}</p>
              )
            ) : (
              <div
                role={reply.failure ? "alert" : undefined}
                style={{ color: reply.failure ? "var(--status-red)" : "var(--text-primary)" }}
              >
                <AnswerText text={reply.reply} />
              </div>
            )}
          </div>
        ) : error === null ? (
          <p style={{ color: "var(--text-muted)" }}>
            Press <kbd className="font-mono-cloak">Esc</kbd> to hide. Use <strong>Scrub Secrets</strong> to clean pasted credentials locally before sharing in Slack, tickets, or browsers.
          </p>
        ) : null}
        {answerText.trim() !== "" && (
          <div className="mt-2.5 flex justify-end">
            <button
              type="button"
              onClick={() => void copyAnswer()}
              className="cloak-btn-secondary inline-flex items-center gap-1.5"
            >
              <Copy aria-hidden="true" className="h-3.5 w-3.5" />
              Copy Answer
            </button>
          </div>
        )}
      </div>
    </div>
  );
}
