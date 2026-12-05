import { useEffect, useState } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  Check,
  Cloud,
  Eraser,
  Laptop,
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
  const [sending, setSending] = useState(false);
  const [scrubCopied, setScrubCopied] = useState(false);

  const dismiss = async () => {
    if (isTauriRuntime()) {
      await getCurrentWindow().hide();
    } else {
      onCloseBrowserPreview?.();
    }
  };

  useEffect(() => {
    let unlisten: (() => void) | undefined;
    void cloakIpc.getAppState().then(setState);
    void cloakIpc.onStateChanged(setState).then((fn) => {
      unlisten = fn;
    });

    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        void dismiss();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => {
      unlisten?.();
      window.removeEventListener("keydown", onKeyDown);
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
    if (!trimmed || sending) return;
    setSending(true);
    try {
      const model =
        route === "local"
          ? state?.defaultModel ?? "Inkling 2 Mini (2.6 bpw GGUF)"
          : "Qwen/Qwen3.8-27B";
      const response = await cloakIpc.sendChatTurn({
        turnId: crypto.randomUUID(),
        route,
        model,
        prompt: trimmed,
        history: [],
        allowScrubAndSend: false,
      });
      setReply(response);
    } finally {
      setSending(false);
    }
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
            <button
              type="submit"
              disabled={sending || !input.trim()}
              className="cloak-btn-primary inline-flex items-center gap-1.5"
            >
              <Send aria-hidden="true" className="h-3.5 w-3.5" />
              {sending ? "Running…" : "Ask"}
            </button>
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
        {reply ? (
          <div className="space-y-1.5">
            <div className="flex items-center justify-between gap-2">
              <span className="text-[11.5px] font-semibold">
                {reply.model}
              </span>
              <StatusPill tone={reply.blocked ? "red" : reply.failure ? "amber" : "green"}>
                {reply.blocked
                  ? "Blocked"
                  : reply.failure
                    ? "Not answered"
                    : reply.route === "local" ? "On-device" : "Scrubbed"}
              </StatusPill>
            </div>
            <div
              role={reply.failure ? "alert" : undefined}
              style={{ color: reply.failure ? "var(--status-red)" : "var(--text-primary)" }}
            >
              <AnswerText text={reply.reply} />
            </div>
          </div>
        ) : (
          <p style={{ color: "var(--text-muted)" }}>
            Press <kbd className="font-mono-cloak">Esc</kbd> to hide. Use <strong>Scrub Secrets</strong> to clean pasted credentials locally before sharing in Slack, tickets, or browsers.
          </p>
        )}
      </div>
    </div>
  );
}
