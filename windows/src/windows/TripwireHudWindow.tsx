import { useCallback, useEffect, useRef, useState } from "react";
import { Eraser, Hand, Laptop, ShieldAlert } from "lucide-react";
import type { TripwireDecision, TripwirePromptEvent } from "../types/cloak";
import { cloakIpc, isTauriRuntime } from "../lib/ipc";

const DEFAULT_SAMPLE_PROMPT: TripwirePromptEvent = {
  id: "preview-sample",
  appName: "Claude Code",
  destination: "Direct Venice",
  secretKinds: ["OpenAI API Key", "Env Secret"],
  canRerouteLocal: true,
  timeoutSeconds: 8,
};

interface TripwireHudWindowProps {
  initialPrompt?: TripwirePromptEvent;
  onResolvedBrowserPreview?: (decision: TripwireDecision) => void;
}

export function TripwireHudWindow({
  initialPrompt,
  onResolvedBrowserPreview,
}: TripwireHudWindowProps) {
  const [prompt, setPrompt] = useState<TripwirePromptEvent | null>(
    () => initialPrompt ?? (isTauriRuntime() ? null : DEFAULT_SAMPLE_PROMPT)
  );
  const [secondsLeft, setSecondsLeft] = useState(
    Math.max(2, initialPrompt?.timeoutSeconds ?? DEFAULT_SAMPLE_PROMPT.timeoutSeconds)
  );
  const resolvedRef = useRef(false);
  const onResolvedRef = useRef(onResolvedBrowserPreview);
  onResolvedRef.current = onResolvedBrowserPreview;

  const decide = useCallback(
    async (decision: TripwireDecision) => {
      if (!prompt || resolvedRef.current) return;
      resolvedRef.current = true;
      try {
        await cloakIpc.resolveTripwireDecision(prompt.id, decision);
        if (isTauriRuntime()) {
          setPrompt(null);
        }
        onResolvedRef.current?.(decision);
      } catch {
        resolvedRef.current = false;
      }
    },
    [prompt]
  );

  // Listen for new live Tripwire prompts emitted from Rust
  useEffect(() => {
    let active = true;
    let unlisten: (() => void) | undefined;
    void cloakIpc
      .onTripwirePrompt((incoming) => {
        if (!active) return;
        resolvedRef.current = false;
        setPrompt(incoming);
        setSecondsLeft(Math.max(2, incoming.timeoutSeconds));
      })
      .then((fn) => {
        if (active) unlisten = fn;
        else fn();
      });
    return () => {
      active = false;
      unlisten?.();
    };
  }, []);

  // Fail-closed Escape handler -> always resolves to Block
  useEffect(() => {
    if (!prompt) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        void decide("block");
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [prompt, decide]);

  // Fail-closed countdown timer (only updates React state once per whole second;
  // the progress bar runs off-main-thread via GPU-composited `.cloak-countdown-bar`).
  useEffect(() => {
    if (!prompt) return;
    const startedAt = performance.now();
    const totalMs = Math.max(2, prompt.timeoutSeconds) * 1000;
    resolvedRef.current = false;
    setSecondsLeft(Math.ceil(totalMs / 1000));

    const interval = window.setInterval(() => {
      const left = Math.max(0, totalMs - (performance.now() - startedAt));
      const nextSec = Math.ceil(left / 1000);
      setSecondsLeft((prev) => (prev === nextSec ? prev : nextSec));
      if (left <= 0) {
        window.clearInterval(interval);
        void decide("block");
      }
    }, 200);

    return () => window.clearInterval(interval);
  }, [prompt, decide]);

  if (!prompt) return null;

  const totalMs = Math.max(2, prompt.timeoutSeconds) * 1000;

  return (
    <div
      role="alertdialog"
      aria-label={`Secret detected in ${prompt.appName}`}
      className="flex h-full w-full flex-col justify-between rounded-[12px] p-3.5 select-none"
      style={{
        background: "var(--bg-card)",
        border: "1px solid var(--status-amber-border)",
        boxShadow: "var(--shadow-float)",
      }}
    >
      {/* Top Row: Alert Title + Countdown */}
      <div className="flex items-start justify-between gap-2">
        <div className="flex items-start gap-2.5 min-w-0">
          <ShieldAlert
            aria-hidden="true"
            className="mt-0.5 h-4.5 w-4.5 shrink-0"
            style={{ color: "var(--status-amber)" }}
          />
          <div className="min-w-0">
            <p className="truncate text-[13px] font-semibold leading-tight">
              Secret Detected · {prompt.appName}
            </p>
            <p
              className="truncate text-[11.5px]"
              style={{ color: "var(--text-secondary)" }}
            >
              Outbound to {prompt.destination} paused by Cloak Privacy Shield
            </p>
          </div>
        </div>
        <span
          className="tabular-nums shrink-0 rounded-full px-2 py-0.5 text-[11.5px] font-semibold"
          style={{
            color: "var(--status-amber)",
            background: "var(--status-amber-bg)",
          }}
        >
          {secondsLeft}s
        </span>
      </div>

      {/* Secret Kind Pills (never displays raw secret value) */}
      <div className="flex flex-wrap items-center gap-1.5">
        {prompt.secretKinds.slice(0, 3).map((kind) => (
          <span
            key={kind}
            className="rounded-full px-2 py-0.5 text-[11px] font-semibold"
            style={{
              color: "var(--status-red)",
              background: "var(--status-red-bg)",
              border: "1px solid var(--status-red-border)",
            }}
          >
            {kind}
          </span>
        ))}
        {prompt.secretKinds.length > 3 && (
          <span className="text-[11px]" style={{ color: "var(--text-muted)" }}>
            +{prompt.secretKinds.length - 3}
          </span>
        )}
      </div>

      {/* Smooth Fail-Closed Progress Bar */}
      <div
        className="h-[3px] w-full overflow-hidden rounded-full"
        style={{ background: "var(--bg-hover)" }}
        aria-hidden="true"
      >
        <div
          key={prompt.id}
          className="cloak-countdown-bar h-full rounded-full"
          style={{
            animationDuration: `${totalMs}ms`,
            background: "var(--status-amber)",
          }}
        />
      </div>

      {/* Actions: Block (default fail-closed), Scrub & Send, Reroute Local */}
      <div className="flex items-center gap-2">
        <button
          type="button"
          onClick={() => void decide("block")}
          className="inline-flex items-center gap-1.5 rounded-[7px] px-3 py-1.5 text-[12px] font-semibold text-white cursor-pointer"
          style={{ background: "#c92a2a" }}
        >
          <Hand aria-hidden="true" className="h-3.5 w-3.5" />
          Block
        </button>
        <button
          type="button"
          onClick={() => void decide("scrubAndSend")}
          className="cloak-btn-secondary inline-flex items-center gap-1.5 text-[12px]"
        >
          <Eraser aria-hidden="true" className="h-3.5 w-3.5" />
          Scrub &amp; Send
        </button>
        {prompt.canRerouteLocal && (
          <button
            type="button"
            onClick={() => void decide("rerouteLocal")}
            className="inline-flex items-center gap-1.5 rounded-[7px] px-2.5 py-1.5 text-[12px] font-semibold cursor-pointer"
            style={{
              color: "var(--status-green)",
              background: "var(--status-green-bg)",
              border: "1px solid var(--status-green-border)",
            }}
          >
            <Laptop aria-hidden="true" className="h-3.5 w-3.5" />
            Reroute Local
          </button>
        )}
      </div>
    </div>
  );
}
