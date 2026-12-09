// Pure polar geometry, hit-testing, SVG annular sector paths, and 4×4 live snapshot for Cloak's Radial Command Wheel.
import type { SecurityProfile } from "../types/cloak";
import { formatCount } from "./format.ts";

export type CommandWheelQuadrant = "north" | "east" | "south" | "west";
export type CommandWheelActionId = "quickBar" | "newLocalChat" | "newCloudChat" | "voiceNote" | "profileLocalOnly" | "profileAnonOnly" | "profileAllModes" | "togglePauseApps" | "scrubClipboard" | "testSecretBlock" | "liveActivity" | "trustProofs" | "connectedApps" | "cloudAndFunds" | "library" | "settings";
export const COMMAND_WHEEL_QUADRANTS: readonly CommandWheelQuadrant[] = ["north", "east", "south", "west"];
export const QUADRANT_META: Record<CommandWheelQuadrant, { id: CommandWheelQuadrant; title: string; centerDegrees: number; actionIds: readonly CommandWheelActionId[] }> = {
  north: { id: "north", title: "ASK", centerDegrees: -90, actionIds: ["quickBar", "newLocalChat", "newCloudChat", "voiceNote"] },
  east: { id: "east", title: "POSTURE", centerDegrees: 0, actionIds: ["profileLocalOnly", "profileAnonOnly", "profileAllModes", "togglePauseApps"] },
  south: { id: "south", title: "PROTECT", centerDegrees: 90, actionIds: ["scrubClipboard", "testSecretBlock", "liveActivity", "trustProofs"] },
  west: { id: "west", title: "OPEN", centerDegrees: 180, actionIds: ["connectedApps", "cloudAndFunds", "library", "settings"] },
};
export interface CommandWheelItem { id: CommandWheelActionId; quadrant: CommandWheelQuadrant; title: string; isActive: boolean; isEnabled: boolean; disabledReason: string | null; }
export interface CommandWheelSnapshot { hubTitle: string; hubSubtitle: string; items: Record<CommandWheelQuadrant, readonly CommandWheelItem[]>; }
export type CommandWheelHit = { kind: "center" } | { kind: "ring1"; quadrant: CommandWheelQuadrant } | { kind: "ring2"; quadrant: CommandWheelQuadrant; sliceIndex: number };
export const COMMAND_WHEEL_GEOMETRY = { panelDiameter: 464, hubRadius: 54, ring1InnerRadius: 60, ring1OuterRadius: 126, ring2InnerRadius: 130, ring2OuterRadius: 216, ring2TotalSpanDegrees: 148, ring2HysteresisDegrees: 8, sliceCount: 4 } as const;

const clamp = (v: number, lo: number, hi: number) => Math.min(Math.max(v, lo), hi);
const isRev = (q: CommandWheelQuadrant) => q === "south" || q === "west";
export const normalizeSignedDegrees = (deg: number): number => { const v = deg % 360, n = v >= 180 ? v - 360 : v < -180 ? v + 360 : v; return n === 0 ? 0 : n; };
export const signedAngleDelta = (from: number, to: number): number => normalizeSignedDegrees(to - from);
export const ring1RangeDegrees = (q: CommandWheelQuadrant) => ({ start: QUADRANT_META[q].centerDegrees - 45, end: QUADRANT_META[q].centerDegrees + 45 });
export function ring2SliceAngles(q: CommandWheelQuadrant): Array<{ start: number; end: number }> {
  const { ring2TotalSpanDegrees: span, sliceCount: n } = COMMAND_WHEEL_GEOMETRY, step = span / n, base = QUADRANT_META[q].centerDegrees - span / 2;
  return Array.from({ length: n }, (_, i) => { const start = base + (isRev(q) ? n - 1 - i : i) * step; return { start, end: start + step }; });
}
export const cardinalQuadrant = (deg: number): CommandWheelQuadrant => { const n = normalizeSignedDegrees(deg); return n >= -135 && n < -45 ? "north" : n >= -45 && n < 45 ? "east" : n >= 45 && n < 135 ? "south" : "west"; };
export function ring2SliceIndex(deg: number, q: CommandWheelQuadrant): number {
  const { ring2TotalSpanDegrees: span, sliceCount: n } = COMMAND_WHEEL_GEOMETRY, half = span / 2;
  const raw = clamp(Math.floor(((clamp(signedAngleDelta(QUADRANT_META[q].centerDegrees, deg), -half, half - 0.0001) + half) / span) * n), 0, n - 1);
  return isRev(q) ? n - 1 - raw : raw;
}
export function hitTestCommandWheel(dx: number, dy: number, activeQuadrant: CommandWheelQuadrant | null): CommandWheelHit {
  const { hubRadius, ring1OuterRadius, ring2TotalSpanDegrees, ring2HysteresisDegrees } = COMMAND_WHEEL_GEOMETRY, dist = Math.hypot(dx, dy);
  if (dist < hubRadius) return { kind: "center" };
  const deg = (Math.atan2(dy, dx) * 180) / Math.PI;
  if (dist <= ring1OuterRadius) return { kind: "ring1", quadrant: cardinalQuadrant(deg) };
  const target = activeQuadrant && Math.abs(signedAngleDelta(QUADRANT_META[activeQuadrant].centerDegrees, deg)) <= ring2TotalSpanDegrees / 2 + ring2HysteresisDegrees ? activeQuadrant : cardinalQuadrant(deg);
  return { kind: "ring2", quadrant: target, sliceIndex: ring2SliceIndex(deg, target) };
}
export const activeQuadrantFromHit = (hit: CommandWheelHit): CommandWheelQuadrant | null => (hit.kind === "center" ? null : hit.quadrant);
export const hitsEqual = (a: CommandWheelHit, b: CommandWheelHit): boolean => a.kind === b.kind && (a.kind === "center" || (a.quadrant === (b as Exclude<CommandWheelHit, { kind: "center" }>).quadrant && (a.kind !== "ring2" || a.sliceIndex === (b as Extract<CommandWheelHit, { kind: "ring2" }>).sliceIndex)));
export const polarPoint = (radius: number, degrees: number) => ({ x: radius * Math.cos((degrees * Math.PI) / 180), y: radius * Math.sin((degrees * Math.PI) / 180) });
export function annularWedgePath(cx: number, cy: number, innerR: number, outerR: number, startDeg: number, endDeg: number, gapDeg: number): string {
  const lo = Math.min(startDeg, endDeg) + gapDeg / 2, hi = Math.max(startDeg, endDeg) - gapDeg / 2;
  if (hi <= lo) return "";
  const large = hi - lo > 180 ? 1 : 0, f = (n: number) => n.toFixed(2), [os, oe, ie, is] = [polarPoint(outerR, lo), polarPoint(outerR, hi), polarPoint(innerR, hi), polarPoint(innerR, lo)];
  return `M ${f(cx + os.x)} ${f(cy + os.y)} A ${f(outerR)} ${f(outerR)} 0 ${large} 1 ${f(cx + oe.x)} ${f(cy + oe.y)} L ${f(cx + ie.x)} ${f(cy + ie.y)} A ${f(innerR)} ${f(innerR)} 0 ${large} 0 ${f(cx + is.x)} ${f(cy + is.y)} Z`;
}
export const clampedPanelOrigin = (cursor: { x: number; y: number }, panel: { width: number; height: number }, frame: { x: number; y: number; width: number; height: number }, margin = 12) => ({
  x: clamp(cursor.x - panel.width / 2, frame.x + margin, Math.max(frame.x + margin, frame.x + frame.width - panel.width - margin)),
  y: clamp(cursor.y - panel.height / 2, frame.y + margin, Math.max(frame.y + margin, frame.y + frame.height - panel.height - margin)),
});
export function buildCommandWheelSnapshot({ profile, localReady, connectedAppsCount: count, appsPaused, balanceSummary }: { profile: SecurityProfile; localReady: boolean; connectedAppsCount: number; appsPaused: boolean; balanceSummary?: string | null }): CommandWheelSnapshot {
  const cloudAllowed = profile !== "localOnly", appPart = appsPaused ? "Apps paused" : count > 0 ? formatCount(count, "app", "apps") : localReady ? "Local ready" : "Ready";
  const row = (q: CommandWheelQuadrant, defs: Array<[CommandWheelActionId, string, boolean?, boolean?, (string | null)?]>): CommandWheelItem[] =>
    defs.map(([id, title, isActive = false, isEnabled = true, disabledReason = null]) => ({ id, quadrant: q, title, isActive, isEnabled, disabledReason }));
  return {
    hubTitle: profile === "localOnly" ? "Local only" : profile === "anonCloud" ? "Anon only" : "All modes",
    hubSubtitle: balanceSummary && cloudAllowed ? `${appPart} · ${balanceSummary}` : localReady && count > 0 && !appsPaused ? `Local ready · ${appPart}` : appPart,
    items: {
      north: row("north", [["quickBar", "Quick Bar"], ["newLocalChat", "Local Chat"], ["newCloudChat", "Cloud Chat", false, cloudAllowed, cloudAllowed ? null : "Disabled in Local only"], ["voiceNote", "Voice Note"]]),
      east: row("east", [["profileLocalOnly", "Local Only", profile === "localOnly"], ["profileAnonOnly", "Anon Only", profile === "anonCloud"], ["profileAllModes", "All Modes", profile === "privateCloud"], ["togglePauseApps", appsPaused ? "Resume Apps" : "Pause Apps", appsPaused]]),
      south: row("south", [["scrubClipboard", "Scrub Clipboard"], ["testSecretBlock", "Test Secret Block"], ["liveActivity", "Activity"], ["trustProofs", "Trust & Proofs"]]),
      west: row("west", [["connectedApps", "Connected Apps"], ["cloudAndFunds", "Cloud AI"], ["library", "Local"], ["settings", "Settings"]]),
    },
  };
}
export const getCommandWheelItem = (s: CommandWheelSnapshot, q: CommandWheelQuadrant, i: number) => s.items[q]?.[i] ?? null;
export const findCommandWheelItem = (s: CommandWheelSnapshot, id: CommandWheelActionId) => COMMAND_WHEEL_QUADRANTS.flatMap((q) => s.items[q]).find((e) => e.id === id) ?? null;
