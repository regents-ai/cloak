/// <reference types="vite/client" />
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

declare global { interface Window { __TAURI_INTERNALS__?: unknown; } }

export const isTauriRuntime = (): boolean => typeof window !== "undefined" && typeof window.__TAURI_INTERNALS__ !== "undefined";

export async function rpc<T>(cmd: string, args?: Record<string, unknown>, devFallback?: () => T | Promise<T>): Promise<T> {
  if (isTauriRuntime()) return args !== undefined ? invoke<T>(cmd, args) : invoke<T>(cmd);
  if (devFallback) return devFallback();
  if (import.meta.env.DEV) return (await import("./previewFixtures")).previewRpc<T>(cmd, args);
  throw new Error(`Command ${cmd} requires the Regents Cloak desktop runtime.`);
}

export const onEvent = async <T>(eventName: string, handler: (payload: T) => void): Promise<UnlistenFn> => {
  if (isTauriRuntime()) return listen<T>(eventName, (e) => handler(e.payload));
  if (import.meta.env.DEV) return (await import("./previewFixtures")).subscribePreviewEvent<T>(eventName, handler);
  return () => {};
};

export const onSignal = async (eventName: string, handler: () => void): Promise<UnlistenFn> =>
  isTauriRuntime() ? listen(eventName, () => handler()) : () => {};
