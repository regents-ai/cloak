import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { isTauriRuntime } from "../lib/ipc";
import { useTauriEvent } from "../lib/hooks";

/** Shared state machine for fail-closed HUD windows (single-decision latch + Tauri event wiring). */
export function useHudPrompt<P extends { id?: string; promptId?: string }, D>({
  initialPrompt, samplePrompt, subscribe, resolveIpc, failClosedDecision, onIncoming, onResolvedBrowserPreview,
}: {
  initialPrompt?: P; samplePrompt: P; subscribe: (cb: (p: P) => void) => Promise<() => void>;
  resolveIpc: (p: P, decision: D) => Promise<void>; failClosedDecision: D;
  onIncoming?: (p: P) => void; onResolvedBrowserPreview?: (decision: D) => void;
}) {
  const [prompt, setPrompt] = useState<P | null>(() => initialPrompt ?? (isTauriRuntime() ? null : samplePrompt));
  const resolvedRef = useRef(false);
  const onResolvedRef = useRef(onResolvedBrowserPreview);
  onResolvedRef.current = onResolvedBrowserPreview;

  const acceptPrompt = useCallback((incoming: P) => {
    resolvedRef.current = false;
    setPrompt(incoming);
    onIncoming?.(incoming);
  }, [onIncoming]);

  const decide = useCallback(async (decision: D) => {
    if (!prompt || resolvedRef.current) return;
    resolvedRef.current = true;
    try {
      await resolveIpc(prompt, decision);
      if (isTauriRuntime()) setPrompt(null);
      onResolvedRef.current?.(decision);
    } catch { resolvedRef.current = false; }
  }, [prompt, resolveIpc]);

  useTauriEvent(subscribe, acceptPrompt);
  const failClosed = useCallback(() => { void decide(failClosedDecision); }, [decide, failClosedDecision]);

  return { prompt, acceptPrompt, decide, failClosed };
}

/** Shared fail-closed floating HUD frame for Tripwire & Permission prompts (Escape + timeout always fail closed). */
export function FailClosedHudShell({
  promptKey, ariaLabel, timeoutSeconds, minSeconds = 2, borderClass, barColorVar,
  icon, title, subtitle, subtitleClass = "text-[11.5px] text-sec", paddingClass = "p-3.5",
  onFailClosed, body, actions,
}: {
  promptKey: string; ariaLabel: string; timeoutSeconds: number; minSeconds?: number;
  borderClass: string; barColorVar: string; icon: ReactNode; title: ReactNode; subtitle: ReactNode;
  subtitleClass?: string; paddingClass?: string; onFailClosed: () => void; body?: ReactNode; actions: ReactNode;
}) {
  const totalMs = Math.max(minSeconds, timeoutSeconds) * 1000;
  const [secondsLeft, setSecondsLeft] = useState(() => Math.ceil(totalMs / 1000));

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => { if (e.key === "Escape") { e.preventDefault(); onFailClosed(); } };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [onFailClosed]);

  useEffect(() => {
    const startedAt = performance.now();
    setSecondsLeft(Math.ceil(totalMs / 1000));
    const timer = window.setInterval(() => {
      const left = Math.max(0, totalMs - (performance.now() - startedAt));
      const next = Math.ceil(left / 1000);
      setSecondsLeft((prev) => (prev === next ? prev : next));
      if (left <= 0) { window.clearInterval(timer); onFailClosed(); }
    }, 200);
    return () => window.clearInterval(timer);
  }, [promptKey, totalMs, onFailClosed]);

  return (
    <div role="alertdialog" aria-label={ariaLabel}
      className={`flex h-full w-full flex-col justify-between rounded-[12px] ${paddingClass} select-none bg-card border ${borderClass} shadow-[var(--shadow-float)]`}>
      <div className="space-y-2.5">
        <div className="flex items-start justify-between gap-2">
          <div className="flex items-start gap-2.5 min-w-0">
            {icon}
            <div className="min-w-0">
              <p className="truncate text-[13px] font-semibold leading-tight">{title}</p>
              <p className={`truncate ${subtitleClass}`}>{subtitle}</p>
            </div>
          </div>
          <span className="tabular-nums shrink-0 rounded-full px-2 py-0.5 text-[11.5px] font-semibold text-warn bg-warn-bg">{secondsLeft}s</span>
        </div>
        {body}
      </div>
      <div className="space-y-2.5">
        <div className="h-[3px] w-full overflow-hidden rounded-full bg-hover" aria-hidden="true">
          <div key={promptKey} className="cloak-countdown-bar h-full rounded-full" style={{ animationDuration: `${totalMs}ms`, background: barColorVar }} />
        </div>
        <div className="flex flex-wrap items-center gap-2">{actions}</div>
      </div>
    </div>
  );
}
