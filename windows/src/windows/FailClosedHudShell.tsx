import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { formatCountdown } from "../lib/format";
import { cloakIpc, isTauriRuntime } from "../lib/ipc";
import { useTauriEvent, useWindowReady } from "../lib/hooks";
import { createHudPromptTracker } from "../lib/stateHelpers";

const getPromptId = (p: { id?: string; promptId?: string }): string => p.id ?? p.promptId ?? "";

/** Shared state machine for fail-closed HUD windows (ID-deduped single-decision latch + Tauri handshake). */
export function useHudPrompt<P extends { id?: string; promptId?: string }, D>({
  initialPrompt, samplePrompt, subscribe, resolveIpc, failClosedDecision, windowLabel, onIncoming, onResolvedBrowserPreview,
}: {
  initialPrompt?: P; samplePrompt: P; subscribe: (cb: (p: P) => void) => Promise<() => void>; resolveIpc: (p: P, decision: D) => Promise<void>;
  failClosedDecision: D; windowLabel?: string; onIncoming?: (p: P) => void; onResolvedBrowserPreview?: (decision: D) => void;
}) {
  const initPrompt = initialPrompt ?? (isTauriRuntime() ? null : samplePrompt);
  const [prompt, setPrompt] = useState<P | null>(() => initPrompt);
  const promptRef = useRef<P | null>(initPrompt);
  promptRef.current = prompt;
  const trackerRef = useRef(createHudPromptTracker(initPrompt ? getPromptId(initPrompt) : null));
  const onIncomingRef = useRef(onIncoming), onResolvedRef = useRef(onResolvedBrowserPreview);
  onIncomingRef.current = onIncoming; onResolvedRef.current = onResolvedBrowserPreview;

  const acceptPrompt = useCallback((incoming: P) => {
    const id = getPromptId(incoming);
    if (!trackerRef.current.accept(id)) return;
    promptRef.current = incoming;
    setPrompt(incoming);
    onIncomingRef.current?.(incoming);
  }, []);

  const decide = useCallback(async (decision: D) => {
    const target = promptRef.current;
    if (!target) return;
    const targetId = getPromptId(target);
    if (!trackerRef.current.beginResolve(targetId)) return;
    try {
      await resolveIpc(target, decision);
      const { shouldClearActive } = trackerRef.current.finishResolve(targetId, true);
      if (isTauriRuntime() && shouldClearActive) {
        promptRef.current = null;
        setPrompt((cur) => (cur && getPromptId(cur) === targetId ? null : cur));
      }
      onResolvedRef.current?.(decision);
    } catch {
      trackerRef.current.finishResolve(targetId, false);
    }
  }, [resolveIpc]);

  const onListenerReady = useWindowReady(windowLabel, 1, cloakIpc.windowReady);
  useTauriEvent(subscribe, acceptPrompt, onListenerReady);
  const failClosed = useCallback(() => { void decide(failClosedDecision); }, [decide, failClosedDecision]);
  return { prompt, acceptPrompt, decide, failClosed };
}

/** Shared fail-closed floating HUD frame for Tripwire & Permission prompts (Escape + timeout always fail closed). */
export function FailClosedHudShell({
  promptKey, ariaLabel, timeoutSeconds, minSeconds = 2, borderClass, barColorVar, icon, title, subtitle,
  subtitleClass = "text-[11.5px] text-sec", paddingClass = "p-3.5", onFailClosed, body, actions,
}: {
  promptKey: string; ariaLabel: string; timeoutSeconds: number; minSeconds?: number; borderClass: string; barColorVar: string;
  icon: ReactNode; title: ReactNode; subtitle: ReactNode; subtitleClass?: string; paddingClass?: string; onFailClosed: () => void; body?: ReactNode; actions: ReactNode;
}) {
  const totalMs = Math.max(minSeconds, timeoutSeconds) * 1000, [secondsLeft, setSecondsLeft] = useState(() => Math.ceil(totalMs / 1000));
  useEffect(() => { const onKey = (e: KeyboardEvent) => { if (e.key === "Escape") { e.preventDefault(); onFailClosed(); } }; window.addEventListener("keydown", onKey); return () => window.removeEventListener("keydown", onKey); }, [onFailClosed]);
  useEffect(() => {
    const startedAt = performance.now(); setSecondsLeft(Math.ceil(totalMs / 1000));
    const timer = window.setInterval(() => {
      const left = Math.max(0, totalMs - (performance.now() - startedAt)), next = Math.ceil(left / 1000);
      setSecondsLeft((prev) => (prev === next ? prev : next));
      if (left <= 0) { window.clearInterval(timer); onFailClosed(); }
    }, 200);
    return () => window.clearInterval(timer);
  }, [promptKey, totalMs, onFailClosed]);

  return (
    <div role="alertdialog" aria-label={ariaLabel} className={`flex max-h-[calc(100vh-1rem)] w-full flex-col rounded-[12px] ${paddingClass} select-none bg-card border ${borderClass} shadow-[var(--shadow-float)]`}>
      <div className="flex shrink-0 items-start justify-between gap-2">
        <div className="flex items-start gap-2.5 min-w-0 flex-1">{icon}<div className="min-w-0 flex-1"><p className="truncate text-[13px] font-semibold leading-tight" title={typeof title === "string" ? title : undefined}>{title}</p><p className={`truncate ${subtitleClass}`} title={typeof subtitle === "string" ? subtitle : undefined}>{subtitle}</p></div></div>
        <span className="tabular-nums shrink-0 rounded-full px-2 py-0.5 text-[11.5px] font-semibold text-warn bg-warn-bg">{formatCountdown(secondsLeft)}</span>
      </div>
      {body && <div className="min-h-0 flex-1 overflow-y-auto overscroll-contain mt-2.5 space-y-2.5">{body}</div>}
      <div className="shrink-0 mt-2.5 space-y-2.5">
        <div className="h-[3px] w-full overflow-hidden rounded-full bg-hover" aria-hidden="true"><div key={promptKey} className="cloak-countdown-bar h-full rounded-full" style={{ animationDuration: `${totalMs}ms`, background: barColorVar }} /></div>
        <div className="flex flex-wrap items-center gap-2">{actions}</div>
      </div>
    </div>
  );
}
