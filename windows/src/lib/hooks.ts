import { useCallback, useEffect, useRef, useState } from "react";
import type { UnlistenFn } from "@tauri-apps/api/event";
import { errText } from "./format";
import { createInFlightCounter, createKeyedBusyTracker } from "./stateHelpers";

export function useAsyncAction<TArgs extends unknown[], TRes>(fn: (...args: TArgs) => Promise<TRes>, onError?: (msg: string) => void) {
  const [busy, setBusy] = useState(false), [error, setError] = useState<string | null>(null);
  const fnRef = useRef(fn), onErrorRef = useRef(onError), inFlightRef = useRef(createInFlightCounter()), mountedRef = useRef(true);
  fnRef.current = fn; onErrorRef.current = onError;
  useEffect(() => { mountedRef.current = true; return () => { mountedRef.current = false; }; }, []);
  const run = useCallback(async (...args: TArgs): Promise<TRes | undefined> => {
    inFlightRef.current.enter();
    if (mountedRef.current) { setBusy(true); setError(null); }
    try { return await fnRef.current(...args); }
    catch (err) { const msg = errText(err); if (mountedRef.current) setError(msg); onErrorRef.current?.(msg); return undefined; }
    finally { const stillBusy = inFlightRef.current.leave(); if (mountedRef.current) setBusy(stillBusy); }
  }, []);
  return { busy, error, setError, clearError: useCallback(() => setError(null), []), run };
}

export function useTauriEvent<TArgs extends unknown[]>(
  subscribe: (handler: (...args: TArgs) => void) => Promise<UnlistenFn>,
  handler: (...args: TArgs) => void,
  onSubscribed?: () => void,
) {
  const ref = useRef(handler), readyRef = useRef(onSubscribed);
  ref.current = handler; readyRef.current = onSubscribed;
  useEffect(() => {
    let active = true, stop: UnlistenFn | undefined;
    void subscribe((...args) => { if (active) ref.current(...args); }).then(
      (fn) => { if (active) { stop = fn; readyRef.current?.(); } else fn(); },
      () => { if (active) readyRef.current?.(); },
    );
    return () => { active = false; stop?.(); };
  }, [subscribe]);
}

/** Fires `signal(label)` once after all `expectedListeners` Tauri event subscriptions attach. */
export function useWindowReady(label: string | undefined, expectedListeners: number, signal: (lbl: string) => Promise<void>) {
  const remainingRef = useRef(expectedListeners), signaledRef = useRef(false), signalRef = useRef(signal);
  signalRef.current = signal;
  useEffect(() => {
    remainingRef.current = expectedListeners; signaledRef.current = false;
    if (label && expectedListeners <= 0) { signaledRef.current = true; void signalRef.current(label); }
  }, [label, expectedListeners]);
  return useCallback(() => {
    if (!label || signaledRef.current) return;
    remainingRef.current -= 1;
    if (remainingRef.current <= 0) { signaledRef.current = true; void signalRef.current(label); }
  }, [label]);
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
  const timerRef = useRef<number | null>(null), mountedRef = useRef(true), onAnnounceRef = useRef(onAnnounce);
  onAnnounceRef.current = onAnnounce;
  useEffect(() => {
    mountedRef.current = true;
    return () => { mountedRef.current = false; if (timerRef.current !== null) { window.clearTimeout(timerRef.current); timerRef.current = null; } };
  }, []);
  const copy = useCallback(async (text: string, label?: string, key = label ?? "default") => {
    try {
      await navigator.clipboard.writeText(text);
      if (!mountedRef.current) return false;
      setCopiedKey(key);
      onAnnounceRef.current?.(label ? `Copied ${label}` : "Copied to clipboard");
      if (timerRef.current !== null) window.clearTimeout(timerRef.current);
      timerRef.current = window.setTimeout(() => { timerRef.current = null; if (mountedRef.current) setCopiedKey((cur) => (cur === key ? null : cur)); }, 1600);
      return true;
    } catch {
      onAnnounceRef.current?.(label ? `Couldn't copy ${label}. Select text to copy manually.` : "Select text to copy manually");
      return false;
    }
  }, []);
  return { copiedKey, copy };
}

export function useKeyedAsync(onError?: (msg: string) => void) {
  const [busyKeys, setBusyKeys] = useState<ReadonlySet<string>>(() => new Set()), [error, setError] = useState<string | null>(null);
  const trackerRef = useRef(createKeyedBusyTracker()), mountedRef = useRef(true), onErrorRef = useRef(onError);
  onErrorRef.current = onError;
  useEffect(() => { mountedRef.current = true; return () => { mountedRef.current = false; }; }, []);
  const run = useCallback(async <T,>(key: string, fn: () => Promise<T>): Promise<T | undefined> => {
    const next = trackerRef.current.enter(key);
    if (mountedRef.current) { setBusyKeys(next); setError(null); }
    try { return await fn(); }
    catch (err) { const msg = errText(err); if (mountedRef.current) setError(msg); onErrorRef.current?.(msg); return undefined; }
    finally { const after = trackerRef.current.leave(key); if (mountedRef.current) setBusyKeys(after); }
  }, []);
  const isBusy = useCallback((key: string) => busyKeys.has(key), [busyKeys]);
  const hasBusyPrefix = useCallback((prefix: string) => { for (const k of busyKeys) if (k.startsWith(prefix)) return true; return false; }, [busyKeys]);
  const busyKey = busyKeys.size > 0 ? Array.from(busyKeys).at(-1)! : null;
  return { busyKey, busyKeys, isBusy, hasBusyPrefix, busy: busyKeys.size > 0, error, setError, clearError: useCallback(() => setError(null), []), run };
}

export function usePolling(enabled: boolean, intervalMs: number, fn: () => void | Promise<void>) {
  const ref = useRef(fn); ref.current = fn;
  useEffect(() => {
    if (!enabled) return;
    const id = window.setInterval(() => { void ref.current(); }, intervalMs);
    return () => window.clearInterval(id);
  }, [enabled, intervalMs]);
}
