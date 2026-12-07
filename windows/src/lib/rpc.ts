/// <reference types="vite/client" />
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

declare global {
  interface Window {
    __TAURI_INTERNALS__?: unknown;
  }
}

export function isTauriRuntime(): boolean {
  return typeof window !== "undefined" && typeof window.__TAURI_INTERNALS__ !== "undefined";
}

/**
 * Invokes a Tauri backend command in the desktop app, or delegates to the dev-only
 * preview fixture adapter when running standalone `pnpm dev` in a browser.
 * Production desktop bundles tree-shake the `import.meta.env.DEV` branch out completely.
 */
export async function rpc<T>(
  cmd: string,
  args?: Record<string, unknown>,
  devFallback?: () => T | Promise<T>
): Promise<T> {
  if (isTauriRuntime()) {
    return args !== undefined ? invoke<T>(cmd, args) : invoke<T>(cmd);
  }
  if (devFallback) {
    return devFallback();
  }
  if (import.meta.env.DEV) {
    const { previewRpc } = await import("./previewFixtures");
    return previewRpc<T>(cmd, args);
  }
  throw new Error(`Command ${cmd} requires the Regents Cloak desktop runtime.`);
}

export async function onEvent<T>(
  eventName: string,
  handler: (payload: T) => void
): Promise<UnlistenFn> {
  if (!isTauriRuntime()) return () => {};
  return listen<T>(eventName, (event) => handler(event.payload));
}

export async function onSignal(eventName: string, handler: () => void): Promise<UnlistenFn> {
  if (!isTauriRuntime()) return () => {};
  return listen(eventName, () => handler());
}
