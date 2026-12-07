/**
 * Pure polar geometry, hit-testing, SVG annular sector paths, and 4×4 live
 * snapshot model for Cloak's 2-ring Radial Command Wheel
 * (`app/Sources/CloakChat/CommandWheelModel.swift` parity).
 */

import type { SecurityProfile } from "../types/cloak";

export type CommandWheelQuadrant = "north" | "east" | "south" | "west";

export type CommandWheelActionId =
  // North — Ask
  | "quickBar"
  | "newLocalChat"
  | "newCloudChat"
  | "voiceNote"
  // East — Posture
  | "profileLocalOnly"
  | "profileAnonOnly"
  | "profileAllModes"
  | "togglePauseApps"
  // South — Protect
  | "scrubClipboard"
  | "testSecretBlock"
  | "liveActivity"
  | "trustProofs"
  // West — Open
  | "connectedApps"
  | "cloudAndFunds"
  | "library"
  | "settings";

export interface CommandWheelQuadrantMeta {
  id: CommandWheelQuadrant;
  title: string;
  /** Center angle in SVG / screen coordinates (0° = East, +90° = South, -90° = North, 180° = West). */
  centerDegrees: number;
  actionIds: readonly [
    CommandWheelActionId,
    CommandWheelActionId,
    CommandWheelActionId,
    CommandWheelActionId,
  ];
}

export const COMMAND_WHEEL_QUADRANTS: readonly CommandWheelQuadrant[] = [
  "north",
  "east",
  "south",
  "west",
];

export const QUADRANT_META: Record<CommandWheelQuadrant, CommandWheelQuadrantMeta> = {
  north: {
    id: "north",
    title: "ASK",
    centerDegrees: -90,
    actionIds: ["quickBar", "newLocalChat", "newCloudChat", "voiceNote"],
  },
  east: {
    id: "east",
    title: "POSTURE",
    centerDegrees: 0,
    actionIds: ["profileLocalOnly", "profileAnonOnly", "profileAllModes", "togglePauseApps"],
  },
  south: {
    id: "south",
    title: "PROTECT",
    centerDegrees: 90,
    actionIds: ["scrubClipboard", "testSecretBlock", "liveActivity", "trustProofs"],
  },
  west: {
    id: "west",
    title: "OPEN",
    centerDegrees: 180,
    actionIds: ["connectedApps", "cloudAndFunds", "library", "settings"],
  },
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

export interface CommandWheelGeometryConstants {
  readonly panelDiameter: number;
  readonly hubRadius: number;
  readonly ring1InnerRadius: number;
  readonly ring1OuterRadius: number;
  readonly ring2InnerRadius: number;
  readonly ring2OuterRadius: number;
  readonly ring2TotalSpanDegrees: number;
  readonly ring2HysteresisDegrees: number;
  readonly sliceCount: number;
}

export const COMMAND_WHEEL_GEOMETRY: CommandWheelGeometryConstants = {
  panelDiameter: 464,
  hubRadius: 54,
  ring1InnerRadius: 60,
  ring1OuterRadius: 128,
  ring2InnerRadius: 136,
  ring2OuterRadius: 216,
  ring2TotalSpanDegrees: 148,
  ring2HysteresisDegrees: 12,
  sliceCount: 4,
};

export function normalizeSignedDegrees(degrees: number): number {
  let value = degrees % 360;
  if (value >= 180) value -= 360;
  if (value < -180) value += 360;
  return value === 0 ? 0 : value;
}

export function signedAngleDelta(from: number, to: number): number {
  return normalizeSignedDegrees(to - from);
}

export function ring1RangeDegrees(quadrant: CommandWheelQuadrant): { start: number; end: number } {
  const center = QUADRANT_META[quadrant].centerDegrees;
  return { start: center - 45, end: center + 45 };
}

/**
 * Four Ring-2 slice angular bounds ordered in natural reading direction:
 * - North (-90°) sweeps left-to-right (-164° -> -16°)
 * - East (0°) sweeps top-to-bottom (-74° -> +74°)
 * - South (+90°) sweeps left-to-right (+164° -> +16°, reversed)
 * - West (180°) sweeps top-to-bottom (+254° -> +106°, reversed)
 */
export function ring2SliceAngles(
  quadrant: CommandWheelQuadrant,
): Array<{ start: number; end: number }> {
  const { ring2TotalSpanDegrees, sliceCount } = COMMAND_WHEEL_GEOMETRY;
  const center = QUADRANT_META[quadrant].centerDegrees;
  const half = ring2TotalSpanDegrees / 2;
  const step = ring2TotalSpanDegrees / sliceCount;
  const reversesForReadingOrder = quadrant === "south" || quadrant === "west";

  return Array.from({ length: sliceCount }, (_, idx) => {
    const visualIndex = reversesForReadingOrder ? sliceCount - 1 - idx : idx;
    const start = center - half + visualIndex * step;
    const end = start + step;
    return { start, end };
  });
}

export function cardinalQuadrant(degrees: number): CommandWheelQuadrant {
  const normalized = normalizeSignedDegrees(degrees);
  if (normalized >= -135 && normalized < -45) return "north";
  if (normalized >= -45 && normalized < 45) return "east";
  if (normalized >= 45 && normalized < 135) return "south";
  return "west";
}

export function ring2SliceIndex(degrees: number, quadrant: CommandWheelQuadrant): number {
  const { ring2TotalSpanDegrees, sliceCount } = COMMAND_WHEEL_GEOMETRY;
  const half = ring2TotalSpanDegrees / 2;
  const delta = signedAngleDelta(QUADRANT_META[quadrant].centerDegrees, degrees);
  const clamped = Math.min(Math.max(delta, -half), half - 0.0001);
  const normalized = (clamped + half) / ring2TotalSpanDegrees;
  const rawIndex = Math.min(sliceCount - 1, Math.max(0, Math.floor(normalized * sliceCount)));
  const reversesForReadingOrder = quadrant === "south" || quadrant === "west";
  return reversesForReadingOrder ? sliceCount - 1 - rawIndex : rawIndex;
}

/**
 * Computes polar hit-test target from an offset `(dx, dy)` relative to wheel center
 * in SVG / screen coordinates (`+dx` right, `+dy` down).
 */
export function hitTestCommandWheel(
  dx: number,
  dy: number,
  activeQuadrant: CommandWheelQuadrant | null,
): CommandWheelHit {
  const { hubRadius, ring1OuterRadius, ring2TotalSpanDegrees, ring2HysteresisDegrees } =
    COMMAND_WHEEL_GEOMETRY;
  const distance = Math.hypot(dx, dy);
  if (distance < hubRadius) {
    return { kind: "center" };
  }

  const angleDegrees = (Math.atan2(dy, dx) * 180) / Math.PI;
  if (distance <= ring1OuterRadius) {
    return { kind: "ring1", quadrant: cardinalQuadrant(angleDegrees) };
  }

  let targetQuadrant: CommandWheelQuadrant;
  if (
    activeQuadrant !== null &&
    Math.abs(signedAngleDelta(QUADRANT_META[activeQuadrant].centerDegrees, angleDegrees)) <=
      ring2TotalSpanDegrees / 2 + ring2HysteresisDegrees
  ) {
    targetQuadrant = activeQuadrant;
  } else {
    targetQuadrant = cardinalQuadrant(angleDegrees);
  }

  return {
    kind: "ring2",
    quadrant: targetQuadrant,
    sliceIndex: ring2SliceIndex(angleDegrees, targetQuadrant),
  };
}

export function activeQuadrantFromHit(hit: CommandWheelHit): CommandWheelQuadrant | null {
  return hit.kind === "center" ? null : hit.quadrant;
}

export function hitsEqual(a: CommandWheelHit, b: CommandWheelHit): boolean {
  if (a.kind !== b.kind) return false;
  if (a.kind === "center") return true;
  if (a.kind === "ring1" && b.kind === "ring1") return a.quadrant === b.quadrant;
  if (a.kind === "ring2" && b.kind === "ring2") {
    return a.quadrant === b.quadrant && a.sliceIndex === b.sliceIndex;
  }
  return false;
}

export function polarPoint(radius: number, degrees: number): { x: number; y: number } {
  const radians = (degrees * Math.PI) / 180;
  return {
    x: radius * Math.cos(radians),
    y: radius * Math.sin(radians),
  };
}

/**
 * SVG path `d` for a crisp annular sector centered at `(cx, cy)`.
 */
export function annularWedgePath(
  cx: number,
  cy: number,
  innerRadius: number,
  outerRadius: number,
  startDegrees: number,
  endDegrees: number,
  gapDegrees: number,
): string {
  const lo = Math.min(startDegrees, endDegrees) + gapDegrees / 2;
  const hi = Math.max(startDegrees, endDegrees) - gapDegrees / 2;
  if (hi <= lo) return "";

  const largeArc = hi - lo > 180 ? 1 : 0;
  const outerStart = polarPoint(outerRadius, lo);
  const outerEnd = polarPoint(outerRadius, hi);
  const innerEnd = polarPoint(innerRadius, hi);
  const innerStart = polarPoint(innerRadius, lo);

  const f = (n: number) => n.toFixed(2);
  return [
    `M ${f(cx + outerStart.x)} ${f(cy + outerStart.y)}`,
    `A ${f(outerRadius)} ${f(outerRadius)} 0 ${largeArc} 1 ${f(cx + outerEnd.x)} ${f(cy + outerEnd.y)}`,
    `L ${f(cx + innerEnd.x)} ${f(cy + innerEnd.y)}`,
    `A ${f(innerRadius)} ${f(innerRadius)} 0 ${largeArc} 0 ${f(cx + innerStart.x)} ${f(cy + innerStart.y)}`,
    "Z",
  ].join(" ");
}

export interface Rect {
  x: number;
  y: number;
  width: number;
  height: number;
}

/**
 * Centers a wheel panel of `panelSize` on `(cursorX, cursorY)` and clamps it
 * cleanly inside `visibleFrame` with `margin` padding so it never clips off-screen.
 */
export function clampedPanelOrigin(
  cursor: { x: number; y: number },
  panelSize: { width: number; height: number },
  visibleFrame: Rect,
  margin = 12,
): { x: number; y: number } {
  const idealX = cursor.x - panelSize.width / 2;
  const idealY = cursor.y - panelSize.height / 2;
  const minX = visibleFrame.x + margin;
  const maxX = Math.max(minX, visibleFrame.x + visibleFrame.width - panelSize.width - margin);
  const minY = visibleFrame.y + margin;
  const maxY = Math.max(minY, visibleFrame.y + visibleFrame.height - panelSize.height - margin);
  return {
    x: Math.min(Math.max(idealX, minX), maxX),
    y: Math.min(Math.max(idealY, minY), maxY),
  };
}

export function profileHubTitle(profile: SecurityProfile): string {
  switch (profile) {
    case "localOnly":
      return "Local only";
    case "anonCloud":
      return "Anon only";
    case "privateCloud":
      return "All modes";
  }
}

export function buildCommandWheelSnapshot(input: {
  profile: SecurityProfile;
  localReady: boolean;
  connectedAppsCount: number;
  appsPaused: boolean;
  balanceSummary?: string | null;
}): CommandWheelSnapshot {
  const { profile, localReady, connectedAppsCount, appsPaused, balanceSummary } = input;
  const cloudAllowed = profile !== "localOnly";

  const appPart = appsPaused
    ? "Apps paused"
    : connectedAppsCount === 1
      ? "1 app"
      : connectedAppsCount > 1
        ? `${connectedAppsCount} apps`
        : localReady
          ? "Local ready"
          : "Ready";

  const hubSubtitle =
    balanceSummary && cloudAllowed
      ? `${appPart} · ${balanceSummary}`
      : localReady && connectedAppsCount > 0 && !appsPaused
        ? `Local ready · ${appPart}`
        : appPart;

  const item = (
    quadrant: CommandWheelQuadrant,
    id: CommandWheelActionId,
    title: string,
    opts?: { isActive?: boolean; isEnabled?: boolean; disabledReason?: string | null },
  ): CommandWheelItem => ({
    id,
    quadrant,
    title,
    isActive: opts?.isActive ?? false,
    isEnabled: opts?.isEnabled ?? true,
    disabledReason: opts?.disabledReason ?? null,
  });

  return {
    hubTitle: profileHubTitle(profile),
    hubSubtitle,
    items: {
      north: [
        item("north", "quickBar", "Quick Bar"),
        item("north", "newLocalChat", "Local Chat"),
        item("north", "newCloudChat", "Cloud Chat", {
          isEnabled: cloudAllowed,
          disabledReason: cloudAllowed ? null : "Disabled in Local only",
        }),
        item("north", "voiceNote", "Voice Note"),
      ],
      east: [
        item("east", "profileLocalOnly", "Local Only", { isActive: profile === "localOnly" }),
        item("east", "profileAnonOnly", "Anon Only", { isActive: profile === "anonCloud" }),
        item("east", "profileAllModes", "All Modes", { isActive: profile === "privateCloud" }),
        item("east", "togglePauseApps", appsPaused ? "Resume Apps" : "Pause Apps", {
          isActive: appsPaused,
        }),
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

export function getCommandWheelItem(
  snapshot: CommandWheelSnapshot,
  quadrant: CommandWheelQuadrant,
  sliceIndex: number,
): CommandWheelItem | null {
  return snapshot.items[quadrant]?.[sliceIndex] ?? null;
}

export function findCommandWheelItem(
  snapshot: CommandWheelSnapshot,
  actionId: CommandWheelActionId,
): CommandWheelItem | null {
  for (const q of COMMAND_WHEEL_QUADRANTS) {
    const match = snapshot.items[q].find((entry) => entry.id === actionId);
    if (match) return match;
  }
  return null;
}
