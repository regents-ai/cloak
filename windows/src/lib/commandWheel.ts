/**
 * Pure polar geometry, hit-testing, SVG annular sector paths, and 4×4 live snapshot
 * model for Cloak's 2-ring Radial Command Wheel (`CommandWheelModel.swift` parity).
 */
import type { SecurityProfile } from "../types/cloak";

export type CommandWheelQuadrant = "north" | "east" | "south" | "west";
export type CommandWheelActionId =
  | "quickBar" | "newLocalChat" | "newCloudChat" | "voiceNote"
  | "profileLocalOnly" | "profileAnonOnly" | "profileAllModes" | "togglePauseApps"
  | "scrubClipboard" | "testSecretBlock" | "liveActivity" | "trustProofs"
  | "connectedApps" | "cloudAndFunds" | "library" | "settings";

export const COMMAND_WHEEL_QUADRANTS: readonly CommandWheelQuadrant[] = ["north", "east", "south", "west"];

export const QUADRANT_META: Record<CommandWheelQuadrant, { id: CommandWheelQuadrant; title: string; centerDegrees: number; actionIds: readonly CommandWheelActionId[] }> = {
  north: { id: "north", title: "ASK", centerDegrees: -90, actionIds: ["quickBar", "newLocalChat", "newCloudChat", "voiceNote"] },
  east: { id: "east", title: "POSTURE", centerDegrees: 0, actionIds: ["profileLocalOnly", "profileAnonOnly", "profileAllModes", "togglePauseApps"] },
  south: { id: "south", title: "PROTECT", centerDegrees: 90, actionIds: ["scrubClipboard", "testSecretBlock", "liveActivity", "trustProofs"] },
  west: { id: "west", title: "OPEN", centerDegrees: 180, actionIds: ["connectedApps", "cloudAndFunds", "library", "settings"] },
};

export interface CommandWheelItem {
  id: CommandWheelActionId;
  quadrant: CommandWheelQuadrant;
  title: string;
  isActive: boolean;
  isEnabled: boolean;
  disabledReason: string | null;
}

export interface CommandWheelSnapshot {
  hubTitle: string;
  hubSubtitle: string;
  items: Record<CommandWheelQuadrant, readonly CommandWheelItem[]>;
}

export type CommandWheelHit =
  | { kind: "center" }
  | { kind: "ring1"; quadrant: CommandWheelQuadrant }
  | { kind: "ring2"; quadrant: CommandWheelQuadrant; sliceIndex: number };

export const COMMAND_WHEEL_GEOMETRY = {
  panelDiameter: 464,
  hubRadius: 54,
  ring1InnerRadius: 60,
  ring1OuterRadius: 128,
  ring2InnerRadius: 136,
  ring2OuterRadius: 216,
  ring2TotalSpanDegrees: 148,
  ring2HysteresisDegrees: 12,
  sliceCount: 4,
} as const;

export function normalizeSignedDegrees(degrees: number): number {
  let v = degrees % 360;
  if (v >= 180) v -= 360;
  if (v < -180) v += 360;
  return v === 0 ? 0 : v;
}

export const signedAngleDelta = (from: number, to: number): number => normalizeSignedDegrees(to - from);

export function ring1RangeDegrees(quadrant: CommandWheelQuadrant): { start: number; end: number } {
  const c = QUADRANT_META[quadrant].centerDegrees;
  return { start: c - 45, end: c + 45 };
}

export function ring2SliceAngles(quadrant: CommandWheelQuadrant): Array<{ start: number; end: number }> {
  const { ring2TotalSpanDegrees: span, sliceCount: n } = COMMAND_WHEEL_GEOMETRY;
  const center = QUADRANT_META[quadrant].centerDegrees;
  const half = span / 2;
  const step = span / n;
  const rev = quadrant === "south" || quadrant === "west";
  return Array.from({ length: n }, (_, idx) => {
    const start = center - half + (rev ? n - 1 - idx : idx) * step;
    return { start, end: start + step };
  });
}

export function cardinalQuadrant(degrees: number): CommandWheelQuadrant {
  const n = normalizeSignedDegrees(degrees);
  if (n >= -135 && n < -45) return "north";
  if (n >= -45 && n < 45) return "east";
  if (n >= 45 && n < 135) return "south";
  return "west";
}

export function ring2SliceIndex(degrees: number, quadrant: CommandWheelQuadrant): number {
  const { ring2TotalSpanDegrees: span, sliceCount: n } = COMMAND_WHEEL_GEOMETRY;
  const half = span / 2;
  const delta = signedAngleDelta(QUADRANT_META[quadrant].centerDegrees, degrees);
  const clamped = Math.min(Math.max(delta, -half), half - 0.0001);
  const raw = Math.min(n - 1, Math.max(0, Math.floor(((clamped + half) / span) * n)));
  return quadrant === "south" || quadrant === "west" ? n - 1 - raw : raw;
}

export function hitTestCommandWheel(dx: number, dy: number, activeQuadrant: CommandWheelQuadrant | null): CommandWheelHit {
  const { hubRadius, ring1OuterRadius, ring2TotalSpanDegrees, ring2HysteresisDegrees } = COMMAND_WHEEL_GEOMETRY;
  const dist = Math.hypot(dx, dy);
  if (dist < hubRadius) return { kind: "center" };
  const deg = (Math.atan2(dy, dx) * 180) / Math.PI;
  if (dist <= ring1OuterRadius) return { kind: "ring1", quadrant: cardinalQuadrant(deg) };
  const target =
    activeQuadrant !== null &&
    Math.abs(signedAngleDelta(QUADRANT_META[activeQuadrant].centerDegrees, deg)) <=
      ring2TotalSpanDegrees / 2 + ring2HysteresisDegrees
      ? activeQuadrant
      : cardinalQuadrant(deg);
  return { kind: "ring2", quadrant: target, sliceIndex: ring2SliceIndex(deg, target) };
}

export const activeQuadrantFromHit = (hit: CommandWheelHit): CommandWheelQuadrant | null =>
  hit.kind === "center" ? null : hit.quadrant;

export function hitsEqual(a: CommandWheelHit, b: CommandWheelHit): boolean {
  if (a.kind !== b.kind) return false;
  if (a.kind === "center") return true;
  if (a.kind === "ring1" && b.kind === "ring1") return a.quadrant === b.quadrant;
  return a.kind === "ring2" && b.kind === "ring2" && a.quadrant === b.quadrant && a.sliceIndex === b.sliceIndex;
}

export function polarPoint(radius: number, degrees: number): { x: number; y: number } {
  const rad = (degrees * Math.PI) / 180;
  return { x: radius * Math.cos(rad), y: radius * Math.sin(rad) };
}

export function annularWedgePath(
  cx: number, cy: number, innerR: number, outerR: number, startDeg: number, endDeg: number, gapDeg: number,
): string {
  const lo = Math.min(startDeg, endDeg) + gapDeg / 2;
  const hi = Math.max(startDeg, endDeg) - gapDeg / 2;
  if (hi <= lo) return "";
  const largeArc = hi - lo > 180 ? 1 : 0;
  const [os, oe, ie, is] = [polarPoint(outerR, lo), polarPoint(outerR, hi), polarPoint(innerR, hi), polarPoint(innerR, lo)];
  const f = (n: number) => n.toFixed(2);
  return `M ${f(cx + os.x)} ${f(cy + os.y)} A ${f(outerR)} ${f(outerR)} 0 ${largeArc} 1 ${f(cx + oe.x)} ${f(cy + oe.y)} L ${f(cx + ie.x)} ${f(cy + ie.y)} A ${f(innerR)} ${f(innerR)} 0 ${largeArc} 0 ${f(cx + is.x)} ${f(cy + is.y)} Z`;
}

export function clampedPanelOrigin(
  cursor: { x: number; y: number },
  panelSize: { width: number; height: number },
  visibleFrame: { x: number; y: number; width: number; height: number },
  margin = 12,
): { x: number; y: number } {
  const minX = visibleFrame.x + margin;
  const maxX = Math.max(minX, visibleFrame.x + visibleFrame.width - panelSize.width - margin);
  const minY = visibleFrame.y + margin;
  const maxY = Math.max(minY, visibleFrame.y + visibleFrame.height - panelSize.height - margin);
  return {
    x: Math.min(Math.max(cursor.x - panelSize.width / 2, minX), maxX),
    y: Math.min(Math.max(cursor.y - panelSize.height / 2, minY), maxY),
  };
}

export function buildCommandWheelSnapshot(input: {
  profile: SecurityProfile;
  localReady: boolean;
  connectedAppsCount: number;
  appsPaused: boolean;
  balanceSummary?: string | null;
}): CommandWheelSnapshot {
  const { profile, localReady, connectedAppsCount: count, appsPaused, balanceSummary } = input;
  const cloudAllowed = profile !== "localOnly";
  const appPart = appsPaused ? "Apps paused" : count === 1 ? "1 app" : count > 1 ? `${count} apps` : localReady ? "Local ready" : "Ready";
  const hubSubtitle = balanceSummary && cloudAllowed ? `${appPart} · ${balanceSummary}` : localReady && count > 0 && !appsPaused ? `Local ready · ${appPart}` : appPart;
  const hubTitle = profile === "localOnly" ? "Local only" : profile === "anonCloud" ? "Anon only" : "All modes";
  const item = (q: CommandWheelQuadrant, id: CommandWheelActionId, title: string, opts?: { isActive?: boolean; isEnabled?: boolean; disabledReason?: string | null }): CommandWheelItem => ({
    id, quadrant: q, title, isActive: opts?.isActive ?? false, isEnabled: opts?.isEnabled ?? true, disabledReason: opts?.disabledReason ?? null,
  });
  return {
    hubTitle,
    hubSubtitle,
    items: {
      north: [
        item("north", "quickBar", "Quick Bar"),
        item("north", "newLocalChat", "Local Chat"),
        item("north", "newCloudChat", "Cloud Chat", { isEnabled: cloudAllowed, disabledReason: cloudAllowed ? null : "Disabled in Local only" }),
        item("north", "voiceNote", "Voice Note"),
      ],
      east: [
        item("east", "profileLocalOnly", "Local Only", { isActive: profile === "localOnly" }),
        item("east", "profileAnonOnly", "Anon Only", { isActive: profile === "anonCloud" }),
        item("east", "profileAllModes", "All Modes", { isActive: profile === "privateCloud" }),
        item("east", "togglePauseApps", appsPaused ? "Resume Apps" : "Pause Apps", { isActive: appsPaused }),
      ],
      south: [
        item("south", "scrubClipboard", "Scrub Clipboard"),
        item("south", "testSecretBlock", "Test Secret Block"),
        item("south", "liveActivity", "Activity"),
        item("south", "trustProofs", "Trust & Proofs"),
      ],
      west: [
        item("west", "connectedApps", "Connected Apps"),
        item("west", "cloudAndFunds", "Cloud & Funds"),
        item("west", "library", "Library"),
        item("west", "settings", "Settings"),
      ],
    },
  };
}

export const getCommandWheelItem = (s: CommandWheelSnapshot, q: CommandWheelQuadrant, i: number): CommandWheelItem | null =>
  s.items[q]?.[i] ?? null;

export function findCommandWheelItem(s: CommandWheelSnapshot, id: CommandWheelActionId): CommandWheelItem | null {
  for (const q of COMMAND_WHEEL_QUADRANTS) {
    const found = s.items[q].find((e) => e.id === id);
    if (found) return found;
  }
  return null;
}
