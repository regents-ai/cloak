import test from "node:test";
import assert from "node:assert/strict";

import {
  COMMAND_WHEEL_GEOMETRY,
  annularWedgePath,
  buildCommandWheelSnapshot,
  clampedPanelOrigin,
  getCommandWheelItem,
  hitTestCommandWheel,
  ring2SliceAngles,
} from "../src/lib/commandWheel.ts";

test("center hub acts as a dead zone for cancel", () => {
  assert.deepEqual(hitTestCommandWheel(0, 0, null), { kind: "center" });
  assert.deepEqual(hitTestCommandWheel(20, -30, "north"), { kind: "center" });
  assert.deepEqual(hitTestCommandWheel(53, 0, "east"), { kind: "center" });
});

test("ring 1 maps all four cardinal directions cleanly", () => {
  assert.deepEqual(hitTestCommandWheel(0, -90, null), { kind: "ring1", quadrant: "north" });
  assert.deepEqual(hitTestCommandWheel(90, 0, null), { kind: "ring1", quadrant: "east" });
  assert.deepEqual(hitTestCommandWheel(0, 90, null), { kind: "ring1", quadrant: "south" });
  assert.deepEqual(hitTestCommandWheel(-90, 0, null), { kind: "ring1", quadrant: "west" });
});

test("ring 2 maps outer slices in natural reading order for South and West", () => {
  const r = 175;
  // South leftmost slice (index 0: Scrub Clipboard) sits around +145°
  const southLeft = hitTestCommandWheel(
    r * Math.cos((145 * Math.PI) / 180),
    r * Math.sin((145 * Math.PI) / 180),
    "south",
  );
  // South rightmost slice (index 3: Trust & Proofs) sits around +35°
  const southRight = hitTestCommandWheel(
    r * Math.cos((35 * Math.PI) / 180),
    r * Math.sin((35 * Math.PI) / 180),
    "south",
  );
  assert.deepEqual(southLeft, { kind: "ring2", quadrant: "south", sliceIndex: 0 });
  assert.deepEqual(southRight, { kind: "ring2", quadrant: "south", sliceIndex: 3 });

  // West topmost slice (index 0: Connected Apps) sits around -125° (235°)
  const westTop = hitTestCommandWheel(
    r * Math.cos((-125 * Math.PI) / 180),
    r * Math.sin((-125 * Math.PI) / 180),
    "west",
  );
  // West bottommost slice (index 3: Settings) sits around +125°
  const westBottom = hitTestCommandWheel(
    r * Math.cos((125 * Math.PI) / 180),
    r * Math.sin((125 * Math.PI) / 180),
    "west",
  );
  assert.deepEqual(westTop, { kind: "ring2", quadrant: "west", sliceIndex: 0 });
  assert.deepEqual(westBottom, { kind: "ring2", quadrant: "west", sliceIndex: 3 });
});

test("ring 2 hysteresis keeps active quadrant locked during outward diagonal flicks", () => {
  const r = 175;
  // +20° is normally East (-45..+45), but with activeQuadrant === "south",
  // +20° is 70° away from South (+90°), well within South's ±74° outer arc + 12° hysteresis.
  const diagonal = hitTestCommandWheel(
    r * Math.cos((20 * Math.PI) / 180),
    r * Math.sin((20 * Math.PI) / 180),
    "south",
  );
  assert.deepEqual(diagonal, { kind: "ring2", quadrant: "south", sliceIndex: 3 });
});

test("multi-monitor clamping keeps wheel panel fully inside visible work area", () => {
  const visible = { x: 1728, y: 0, width: 2560, height: 1415 };
  const size = {
    width: COMMAND_WHEEL_GEOMETRY.panelDiameter,
    height: COMMAND_WHEEL_GEOMETRY.panelDiameter,
  };
  const nearEdge = { x: 1735, y: 1410 };
  const origin = clampedPanelOrigin(nearEdge, size, visible, 12);
  assert.ok(origin.x >= visible.x + 12);
  assert.ok(origin.y + size.height <= visible.y + visible.height - 12);
});

test("snapshot gates Cloud Chat under Local Only and flips Pause Apps dynamically", () => {
  const localSnap = buildCommandWheelSnapshot({
    profile: "localOnly",
    localReady: true,
    connectedAppsCount: 2,
    appsPaused: true,
  });
  assert.equal(localSnap.hubTitle, "Local only");
  assert.match(localSnap.hubSubtitle, /Apps paused/);
  assert.equal(getCommandWheelItem(localSnap, "north", 2)?.isEnabled, false);
  assert.equal(getCommandWheelItem(localSnap, "east", 0)?.isActive, true);
  assert.equal(getCommandWheelItem(localSnap, "east", 3)?.title, "Resume Apps");

  const allSnap = buildCommandWheelSnapshot({
    profile: "privateCloud",
    localReady: true,
    connectedAppsCount: 2,
    appsPaused: false,
    balanceSummary: "$3.72",
  });
  assert.equal(getCommandWheelItem(allSnap, "north", 2)?.isEnabled, true);
  assert.equal(getCommandWheelItem(allSnap, "east", 2)?.isActive, true);
  assert.equal(getCommandWheelItem(allSnap, "east", 3)?.title, "Pause Apps");
  assert.match(allSnap.hubSubtitle, /\$3\.72/);
});

test("annularWedgePath produces closed SVG arc geometry for every Ring 2 slice", () => {
  const slices = ring2SliceAngles("north");
  assert.equal(slices.length, 4);
  for (const slice of slices) {
    const d = annularWedgePath(
      232,
      232,
      COMMAND_WHEEL_GEOMETRY.ring2InnerRadius,
      COMMAND_WHEEL_GEOMETRY.ring2OuterRadius,
      slice.start,
      slice.end,
      1.2,
    );
    assert.ok(d.startsWith("M "));
    assert.ok(d.includes(" A "));
    assert.ok(d.endsWith(" Z"));
  }
});
