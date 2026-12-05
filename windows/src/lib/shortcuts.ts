import { routeAllowedInProfile, type DoorRoute, type SecurityProfile } from "../types/cloak";

/** The Mac's four chat modes on Windows' providers; Boundless has no key. */
export type ShortcutRoute = Extract<DoorRoute, "local" | "near" | "venice" | "zkapi">;

export type Shortcut =
  | { kind: "settings" }
  | { kind: "newChat"; route: ShortcutRoute | null }
  | { kind: "sealedVm" }
  | { kind: "tour" };

/**
 * The Mac's menu shortcuts with Ctrl for Command (`RegentsCloakApp.swift:36`).
 * The Mac's Token Inference key opens the pay-per-prompt provider picked in its
 * settings, Boundless unless Venice was chosen. Windows keeps no such choice and
 * offers Boundless only with its sender helper, so the key opens Venice.
 */
const KEYS: Record<string, Shortcut> = {
  ",": { kind: "settings" },
  n: { kind: "newChat", route: null },
  "1": { kind: "newChat", route: "local" },
  "2": { kind: "newChat", route: "near" },
  "3": { kind: "newChat", route: "venice" },
  "4": { kind: "newChat", route: "zkapi" },
  s: { kind: "sealedVm" },
  "/": { kind: "tour" },
};

/** The shortcut a key press asks for. None of these keys edits text, so they work while typing, as on the Mac. */
export function shortcutFor(e: KeyboardEvent): Shortcut | null {
  if (!e.ctrlKey || e.altKey || e.metaKey || e.repeat || e.isComposing) return null;
  const key = e.key.toLowerCase();
  // Shift that changes a letter's case makes another shortcut; Shift that some
  // keyboard layouts need to type "/" or "," does not.
  if (e.shiftKey && key !== e.key) return null;
  return KEYS[key] ?? null;
}

/**
 * Why a provider's chat cannot open, as Chat's own provider list decides; `null` when it can.
 * The Mac greys out the same menu items.
 */
export function chatBlockedReason(route: ShortcutRoute, profile: SecurityProfile, zkapiReady: boolean): string | null {
  if (route === "zkapi") {
    if (!routeAllowedInProfile(route, profile)) return "zkAPI needs zkAPI only or Cloud allowed";
    return zkapiReady ? null : "Start the Sealed VM to use zkAPI";
  }
  if (routeAllowedInProfile(route, profile)) return null;
  return `${route === "near" ? "NEAR TEE" : "Direct Venice"} needs Cloud allowed`;
}
