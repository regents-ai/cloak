import { useCallback, useEffect, useRef, useState } from "react";
import type { UnlistenFn } from "@tauri-apps/api/event";
import { errText } from "./format";

export function useAsyncAction<TArgs extends unknown[], TRes>(fn: (...args: TArgs) => Promise<TRes>, onError?: (msg: string) => void) {
  const [busy, setBusy] = useState(false), [error, setError] = useState<string | null>(null);
  const fnRef = useRef(fn); fnRef.current = fn;
  const run = useCallback(async (...args: TArgs): Promise<TRes | undefined> => {
    setBusy(true); setError(null);
    try { return await fnRef.current(...args); }
    catch (err) { const msg = errText(err); setError(msg); onError?.(msg); return undefined; }
    finally { setBusy(false); }
  }, [onError]);
  return { busy, error, setError, clearError: useCallback(() => setError(null), []), run };
}

export function useTauriEvent<TArgs extends unknown[]>(subscribe: (handler: (...args: TArgs) => void) => Promise<UnlistenFn>, handler: (...args: TArgs) => void) {
  const ref = useRef(handler); ref.current = handler;
  useEffect(() => {
    let active = true, stop: UnlistenFn | undefined;
    void subscribe((...args) => { if (active) ref.current(...args); }).then((fn) => { if (active) stop = fn; else fn(); }, () => {});
    return () => { active = false; stop?.(); };
  }, [subscribe]);
}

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

export function useKeyedAsync(onError?: (msg: string) => void) {
  const [busyKey, setBusyKey] = useState<string | null>(null), [error, setError] = useState<string | null>(null);
  const run = useCallback(async <T,>(key: string, fn: () => Promise<T>): Promise<T | undefined> => {
    setBusyKey(key); setError(null);
    try { return await fn(); }
    catch (err) { const msg = errText(err); setError(msg); onError?.(msg); return undefined; }
    finally { setBusyKey((cur) => (cur === key ? null : cur)); }
  }, [onError]);
  return { busyKey, busy: busyKey !== null, error, setError, clearError: useCallback(() => setError(null), []), run };
}

export function usePolling(enabled: boolean, intervalMs: number, fn: () => void | Promise<void>) {
  const ref = useRef(fn); ref.current = fn;
  useEffect(() => {
    if (!enabled) return;
    const id = window.setInterval(() => { void ref.current(); }, intervalMs);
    return () => window.clearInterval(id);
  }, [enabled, intervalMs]);
}
