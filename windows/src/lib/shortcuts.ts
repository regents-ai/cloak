import type { DoorRoute, SecurityProfile } from "../types/cloak";
import type { OperationalSphere } from "./navigation";

export type ShortcutRoute = Extract<DoorRoute, "local" | "near" | "venice" | "zkapi">;
export type Shortcut =
  | { kind: "settings" } | { kind: "sealedVm" } | { kind: "tour" } | { kind: "toggleChatDrawer" }
  | { kind: "newChat"; route: ShortcutRoute | null } | { kind: "sphere"; sphere: OperationalSphere };

const CTRL_KEYS: Record<string, Shortcut> = {
  ",": { kind: "settings" }, n: { kind: "newChat", route: null }, s: { kind: "sealedVm" }, "/": { kind: "tour" },
  "1": { kind: "newChat", route: "local" }, "2": { kind: "newChat", route: "near" },
  "3": { kind: "newChat", route: "venice" }, "4": { kind: "newChat", route: "zkapi" },
};
const CTRL_ALT_SPHERES: Record<string, OperationalSphere> = { "1": "chat", "2": "local", "3": "cloud", "4": "apps", "5": "privateFunds", "6": "localWork" };

export function shortcutFor(e: KeyboardEvent): Shortcut | null {
  if (!e.ctrlKey || e.metaKey || e.repeat || e.isComposing) return null;
  const key = e.key.toLowerCase();
  if (e.altKey) {
    if (e.shiftKey) return null;
    if (key === "s" || e.code === "KeyS") return { kind: "toggleChatDrawer" };
    const sphere = CTRL_ALT_SPHERES[/^Digit([1-6])$/.exec(e.code)?.[1] ?? key];
    return sphere ? { kind: "sphere", sphere } : null;
  }
  return e.shiftKey && key !== e.key ? null : (CTRL_KEYS[key] ?? null);
}

export const chatBlockedReason = (route: ShortcutRoute, profile: SecurityProfile): string | null =>
  route === "local" || (route === "zkapi" ? profile !== "localOnly" : profile === "privateCloud") ? null
    : route === "zkapi" ? "zkAPI needs zkAPI only or Cloud allowed" : `${route === "near" ? "NEAR TEE" : "Direct Venice"} needs Cloud allowed`;
