import { routeAllowedInProfile, type DoorRoute, type SecurityProfile } from "../types/cloak";

export type ShortcutRoute = Extract<DoorRoute, "local" | "near" | "venice" | "zkapi">;
export type Shortcut = { kind: "settings" } | { kind: "sealedVm" } | { kind: "tour" } | { kind: "newChat"; route: ShortcutRoute | null };

const KEYS: Record<string, Shortcut> = {
  ",": { kind: "settings" }, n: { kind: "newChat", route: null }, "1": { kind: "newChat", route: "local" },
  "2": { kind: "newChat", route: "near" }, "3": { kind: "newChat", route: "venice" }, "4": { kind: "newChat", route: "zkapi" },
  s: { kind: "sealedVm" }, "/": { kind: "tour" },
};

export function shortcutFor(e: KeyboardEvent): Shortcut | null {
  if (!e.ctrlKey || e.altKey || e.metaKey || e.repeat || e.isComposing) return null;
  const key = e.key.toLowerCase();
  return e.shiftKey && key !== e.key ? null : (KEYS[key] ?? null);
}

export function chatBlockedReason(route: ShortcutRoute, profile: SecurityProfile): string | null {
  if (routeAllowedInProfile(route, profile)) return null;
  return route === "zkapi" ? "zkAPI needs zkAPI only or Cloud allowed" : `${route === "near" ? "NEAR TEE" : "Direct Venice"} needs Cloud allowed`;
}
