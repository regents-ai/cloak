import { useCallback, useEffect, useRef, useState } from "react";
import type { UnlistenFn } from "@tauri-apps/api/event";
import { errText } from "./format";

/** Standardizes busy/error/run state for async UI actions without repetitive try/catch/finally blocks. */
export function useAsyncAction<TArgs extends unknown[], TRes>(
  fn: (...args: TArgs) => Promise<TRes>,
  onError?: (msg: string) => void,
) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const fnRef = useRef(fn);
  fnRef.current = fn;
  const run = useCallback(async (...args: TArgs): Promise<TRes | undefined> => {
    setBusy(true); setError(null);
    try { return await fnRef.current(...args); }
    catch (err) { const msg = errText(err); setError(msg); onError?.(msg); return undefined; }
    finally { setBusy(false); }
  }, [onError]);
  return { busy, error, setError, clearError: useCallback(() => setError(null), []), run };
}

/** Subscribes to a Tauri event safely across StrictMode double-mounts (supports 0-arg and 1-arg handlers). */
export function useTauriEvent<TArgs extends unknown[]>(
  subscribe: (handler: (...args: TArgs) => void) => Promise<UnlistenFn>,
  handler: (...args: TArgs) => void,
) {
  const handlerRef = useRef(handler);
  handlerRef.current = handler;
  useEffect(() => {
    let active = true;
    let stop: UnlistenFn | undefined;
    void subscribe((...args) => { if (active) handlerRef.current(...args); }).then((fn) => {
      if (active) stop = fn; else fn();
    });
    return () => { active = false; stop?.(); };
  }, [subscribe]);
}

/** Countdown seconds remaining until an epoch-ms deadline (`null` disables the timer). */
export function useCountdown(deadlineMs: number | null | undefined, intervalMs = 1000): number {
  const calc = () => (deadlineMs ? Math.max(0, Math.ceil((deadlineMs - Date.now()) / 1000)) : 0);
  const [left, setLeft] = useState(calc);
  useEffect(() => {
    if (!deadlineMs) { setLeft(0); return; }
    setLeft(calc());
    const id = window.setInterval(() => setLeft((prev) => { const next = calc(); return prev === next ? prev : next; }), intervalMs);
    return () => window.clearInterval(id);
  }, [deadlineMs, intervalMs]);
  return left;
}

/** Tracks remaining seconds and expiration against a Unix-seconds deadline. */
export function useQuoteCountdown(expiresAtUnix: number | null | undefined) {
  const [nowUnix, setNowUnix] = useState(() => Math.floor(Date.now() / 1000));
  useEffect(() => {
    if (!expiresAtUnix) return;
    setNowUnix(Math.floor(Date.now() / 1000));
    const timer = window.setInterval(() => setNowUnix(Math.floor(Date.now() / 1000)), 1000);
    return () => window.clearInterval(timer);
  }, [expiresAtUnix]);
  return { nowUnix, secondsLeft: expiresAtUnix ? Math.max(0, expiresAtUnix - nowUnix) : 0, expired: Boolean(expiresAtUnix && nowUnix >= expiresAtUnix) };
}

/** Clipboard write with temporary copied-key badge state and optional screen-reader announcement. */
export function useCopyText(onAnnounce?: (msg: string) => void) {
  const [copiedKey, setCopiedKey] = useState<string | null>(null);
  const copy = useCallback(async (text: string, label?: string, key = label ?? "default") => {
    try {
      await navigator.clipboard.writeText(text);
      setCopiedKey(key);
      onAnnounce?.(label ? `Copied ${label}` : "Copied to clipboard");
      window.setTimeout(() => setCopiedKey((cur) => (cur === key ? null : cur)), 1600);
      return true;
    } catch {
      onAnnounce?.(label ? `Couldn't copy ${label}. Select text to copy manually.` : "Select text to copy manually");
      return false;
    }
  }, [onAnnounce]);
  return { copiedKey, copy };
}
