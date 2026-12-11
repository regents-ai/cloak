import test from "node:test";
import assert from "node:assert/strict";
import { encodeQrCode, qrMatrixToSvgPath } from "../src/lib/qrCode.ts";

function assertFinderPattern(modules: boolean[][], top: number, left: number) {
  for (let r = 0; r < 7; r++) {
    for (let c = 0; c < 7; c++) {
      const isBorder = r === 0 || r === 6 || c === 0 || c === 6;
      const isCenter = r >= 2 && r <= 4 && c >= 2 && c <= 4;
      assert.equal(
        modules[top + r][left + c],
        isBorder || isCenter,
        `finder mismatch at (${top + r}, ${left + c})`,
      );
    }
  }
}

test("encodeQrCode emits spec-compliant finder, timing, dark module, and SVG path for Regents link URLs", () => {
  const url = "https://regents.sh/link?id=lnk_01JABCDEF123456&c=RGT-4821";
  const qr = encodeQrCode(url);

  assert.equal(qr.version, 4);
  assert.equal(qr.size, 33);
  assert.equal(qr.modules.length, 33);
  assert.equal(qr.modules[0].length, 33);

  // All 3 finder patterns
  assertFinderPattern(qr.modules, 0, 0);
  assertFinderPattern(qr.modules, 0, qr.size - 7);
  assertFinderPattern(qr.modules, qr.size - 7, 0);

  // Timing patterns along row 6 and col 6
  for (let i = 8; i < qr.size - 8; i++) {
    assert.equal(qr.modules[6][i], i % 2 === 0);
    assert.equal(qr.modules[i][6], i % 2 === 0);
  }

  // Fixed ISO dark module at (4*version + 9, 8)
  assert.equal(qr.modules[4 * qr.version + 9][8], true);

  const svg = qrMatrixToSvgPath(qr, 4);
  assert.equal(svg.viewBoxSize, 41);
  assert.ok(svg.pathData.includes("M4,4h1v1h-1z"));
});

test("encodeQrCode supports Version 1 through Version 16 and rejects empty or oversized text", () => {
  assert.equal(encodeQrCode("RGT-4821").version, 1);
  assert.equal(encodeQrCode("https://regents.sh/link?id=" + "a".repeat(160)).version, 10);
  assert.equal(encodeQrCode("u1" + "q".repeat(418)).version, 16);
  assert.throws(() => encodeQrCode(""), /must not be empty/);
  assert.throws(() => encodeQrCode("x".repeat(451)), /too long/);
});
