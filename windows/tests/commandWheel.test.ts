import test from "node:test";
import assert from "node:assert/strict";
import {
  COMMAND_WHEEL_GEOMETRY, annularWedgePath, buildCommandWheelSnapshot,
  clampedPanelOrigin, getCommandWheelItem, hitTestCommandWheel, ring2SliceAngles,
} from "../src/lib/commandWheel.ts";

test("center hub acts as a dead zone and ring 1 maps all four cardinal directions", () => {
  assert.deepEqual(hitTestCommandWheel(0, 0, null), { kind: "center" });
  assert.deepEqual(hitTestCommandWheel(53, 0, "east"), { kind: "center" });
  assert.deepEqual(hitTestCommandWheel(0, -90, null), { kind: "ring1", quadrant: "north" });
  assert.deepEqual(hitTestCommandWheel(90, 0, null), { kind: "ring1", quadrant: "east" });
  assert.deepEqual(hitTestCommandWheel(0, 90, null), { kind: "ring1", quadrant: "south" });
  assert.deepEqual(hitTestCommandWheel(-90, 0, null), { kind: "ring1", quadrant: "west" });
});

test("ring 2 preserves reading order for South/West and honors diagonal hysteresis", () => {
  const pt = (deg: number) => [175 * Math.cos((deg * Math.PI) / 180), 175 * Math.sin((deg * Math.PI) / 180)] as const;
  assert.deepEqual(hitTestCommandWheel(...pt(145), "south"), { kind: "ring2", quadrant: "south", sliceIndex: 0 });
  assert.deepEqual(hitTestCommandWheel(...pt(35), "south"), { kind: "ring2", quadrant: "south", sliceIndex: 3 });
  assert.deepEqual(hitTestCommandWheel(...pt(-125), "west"), { kind: "ring2", quadrant: "west", sliceIndex: 0 });
  assert.deepEqual(hitTestCommandWheel(...pt(125), "west"), { kind: "ring2", quadrant: "west", sliceIndex: 3 });
  assert.deepEqual(hitTestCommandWheel(...pt(20), "south"), { kind: "ring2", quadrant: "south", sliceIndex: 3 });
});

test("multi-monitor clamping, posture gating, and SVG annular paths work cleanly", () => {
  const origin = clampedPanelOrigin(
    { x: 1735, y: 1410 },
    { width: COMMAND_WHEEL_GEOMETRY.panelDiameter, height: COMMAND_WHEEL_GEOMETRY.panelDiameter },
    { x: 1728, y: 0, width: 2560, height: 1415 },
    12,
  );
  assert.ok(origin.x >= 1740 && origin.y + 464 <= 1403);

  const localSnap = buildCommandWheelSnapshot({ profile: "localOnly", localReady: true, connectedAppsCount: 2, appsPaused: true });
  assert.equal(localSnap.hubTitle, "Local only");
  assert.equal(getCommandWheelItem(localSnap, "north", 2)?.isEnabled, false);
  assert.equal(getCommandWheelItem(localSnap, "east", 3)?.title, "Resume Apps");

  const allSnap = buildCommandWheelSnapshot({ profile: "privateCloud", localReady: true, connectedAppsCount: 2, appsPaused: false, balanceSummary: "$3.72" });
  assert.equal(getCommandWheelItem(allSnap, "north", 2)?.isEnabled, true);
  assert.equal(getCommandWheelItem(allSnap, "west", 1)?.title, "Cloud & Credits");
  assert.match(allSnap.hubSubtitle, /\$3\.72/);

  for (const s of ring2SliceAngles("north")) {
    const d = annularWedgePath(232, 232, 136, 216, s.start, s.end, 1.2);
    assert.ok(d.startsWith("M ") && d.includes(" A ") && d.endsWith(" Z"));
  }
});
