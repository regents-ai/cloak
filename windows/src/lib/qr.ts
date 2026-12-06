/**
 * Minimal, dependency-free ISO/IEC 18004 QR Code matrix generator (Byte mode,
 * EC Level M, versions 1–6 — covers up to 106 UTF-8 bytes, ideal for 42-char EVM
 * addresses like `0x...`). Renders crisp SVG with 4-module white quiet zone
 * matching Mac `WalletQRPopover` (plan row 70).
 */

interface VersionSpec {
  version: number;
  size: number;
  dataCodewords: number;
  ecPerBlock: number;
  blocks: number;
  alignment: number[];
}

// ISO/IEC 18004 Table 9 for Error Correction Level M (versions 1..6)
const SPECS_M: VersionSpec[] = [
  { version: 1, size: 21, dataCodewords: 16, ecPerBlock: 10, blocks: 1, alignment: [] },
  { version: 2, size: 25, dataCodewords: 28, ecPerBlock: 16, blocks: 1, alignment: [6, 18] },
  { version: 3, size: 29, dataCodewords: 44, ecPerBlock: 26, blocks: 1, alignment: [6, 22] },
  { version: 4, size: 33, dataCodewords: 64, ecPerBlock: 18, blocks: 2, alignment: [6, 26] },
  { version: 5, size: 37, dataCodewords: 86, ecPerBlock: 24, blocks: 2, alignment: [6, 30] },
  { version: 6, size: 41, dataCodewords: 108, ecPerBlock: 16, blocks: 4, alignment: [6, 34] },
];

// GF(256) with primitive polynomial x^8 + x^4 + x^3 + x^2 + 1 (0x11d)
const GF_EXP = new Uint8Array(512);
const GF_LOG = new Uint8Array(256);
(() => {
  let x = 1;
  for (let i = 0; i < 255; i++) {
    GF_EXP[i] = x;
    GF_LOG[x] = i;
    x <<= 1;
    if (x & 0x100) x ^= 0x11d;
  }
  for (let i = 255; i < 512; i++) GF_EXP[i] = GF_EXP[i - 255];
})();

function gfMul(a: number, b: number): number {
  if (a === 0 || b === 0) return 0;
  return GF_EXP[GF_LOG[a] + GF_LOG[b]];
}

function rsGenerator(degree: number): Uint8Array {
  let poly = new Uint8Array([1]);
  for (let i = 0; i < degree; i++) {
    const next = new Uint8Array(poly.length + 1);
    const factor = GF_EXP[i];
    for (let j = 0; j < poly.length; j++) {
      next[j] ^= poly[j];
      next[j + 1] ^= gfMul(poly[j], factor);
    }
    poly = next;
  }
  return poly;
}

function rsEncode(data: Uint8Array, ecLen: number): Uint8Array {
  const gen = rsGenerator(ecLen);
  const rem = new Uint8Array(ecLen);
  for (let i = 0; i < data.length; i++) {
    const lead = data[i] ^ rem[0];
    rem.copyWithin(0, 1);
    rem[ecLen - 1] = 0;
    if (lead !== 0) {
      for (let j = 0; j < ecLen; j++) {
        rem[j] ^= gfMul(gen[j + 1], lead);
      }
    }
  }
  return rem;
}

function formatBits(mask: number): number {
  // EC Level M = 00 (binary)
  const data = (0b00 << 3) | (mask & 0b111);
  let rem = data << 10;
  const poly = 0b10100110111;
  for (let i = 14; i >= 10; i--) {
    if ((rem >> i) & 1) rem ^= poly << (i - 10);
  }
  return ((data << 10) | rem) ^ 0b101010000010010;
}

function placeFinder(grid: Int8Array, size: number, r0: number, c0: number) {
  for (let dr = -1; dr <= 7; dr++) {
    for (let dc = -1; dc <= 7; dc++) {
      const r = r0 + dr;
      const c = c0 + dc;
      if (r < 0 || r >= size || c < 0 || c >= size) continue;
      const inBox = dr >= 0 && dr <= 6 && dc >= 0 && dc <= 6;
      const dark =
        inBox &&
        (dr === 0 || dr === 6 || dc === 0 || dc === 6 || (dr >= 2 && dr <= 4 && dc >= 2 && dc <= 4));
      grid[r * size + c] = dark ? 2 : -2; // ±2 marks fixed function module
    }
  }
}

function placeAlignment(grid: Int8Array, size: number, cr: number, cc: number) {
  for (let dr = -2; dr <= 2; dr++) {
    for (let dc = -2; dc <= 2; dc++) {
      const r = cr + dr;
      const c = cc + dc;
      if (grid[r * size + c] !== 0) continue;
      const dark = Math.max(Math.abs(dr), Math.abs(dc)) !== 1;
      grid[r * size + c] = dark ? 2 : -2;
    }
  }
}

function maskBit(mask: number, r: number, c: number): boolean {
  switch (mask) {
    case 0: return (r + c) % 2 === 0;
    case 1: return r % 2 === 0;
    case 2: return c % 3 === 0;
    case 3: return (r + c) % 3 === 0;
    case 4: return (Math.floor(r / 2) + Math.floor(c / 3)) % 2 === 0;
    case 5: return ((r * c) % 2) + ((r * c) % 3) === 0;
    case 6: return (((r * c) % 2) + ((r * c) % 3)) % 2 === 0;
    default: return (((r + c) % 2) + ((r * c) % 3)) % 2 === 0;
  }
}

function penaltyScore(grid: Int8Array, size: number): number {
  let score = 0;
  const dark = (r: number, c: number) => grid[r * size + c] > 0;
  // Rule 1: runs of 5+
  for (let i = 0; i < size; i++) {
    let rRun = 1;
    let cRun = 1;
    for (let j = 1; j < size; j++) {
      if (dark(i, j) === dark(i, j - 1)) rRun++;
      else { if (rRun >= 5) score += 3 + (rRun - 5); rRun = 1; }
      if (dark(j, i) === dark(j - 1, i)) cRun++;
      else { if (cRun >= 5) score += 3 + (cRun - 5); cRun = 1; }
    }
    if (rRun >= 5) score += 3 + (rRun - 5);
    if (cRun >= 5) score += 3 + (cRun - 5);
  }
  // Rule 2: 2x2 blocks
  for (let r = 0; r < size - 1; r++) {
    for (let c = 0; c < size - 1; c++) {
      const v = dark(r, c);
      if (dark(r, c + 1) === v && dark(r + 1, c) === v && dark(r + 1, c + 1) === v) score += 3;
    }
  }
  // Rule 3: 1:1:3:1:1 finder-like runs with four light modules on either side;
  // modules past the edge are the light quiet zone.
  const finderLike = [true, false, true, true, true, false, true];
  const lightRun = (line: (k: number) => boolean, from: number, to: number) => {
    for (let k = Math.max(from, 0); k < Math.min(to, size); k++) if (line(k)) return false;
    return true;
  };
  for (let i = 0; i < size; i++) {
    const row = (k: number) => dark(i, k);
    const col = (k: number) => dark(k, i);
    for (const line of [row, col]) {
      for (let k = 0; k + 6 < size; k++) {
        if (finderLike.every((d, n) => line(k + n) === d) && (lightRun(line, k - 4, k) || lightRun(line, k + 7, k + 11))) {
          score += 40;
        }
      }
    }
  }
  // Rule 4: dark ratio balance
  let totalDark = 0;
  for (let i = 0; i < grid.length; i++) if (grid[i] > 0) totalDark++;
  const pct = (totalDark * 100) / grid.length;
  score += Math.floor(Math.abs(pct - 50) / 5) * 10;
  return score;
}

function writeFormat(grid: Int8Array, size: number, mask: number) {
  const bits = formatBits(mask);
  const bit = (i: number) => ((bits >> i) & 1 ? 2 : -2);
  // Top-left horizontal & vertical
  for (let i = 0; i <= 5; i++) grid[8 * size + i] = bit(14 - i);
  grid[8 * size + 7] = bit(8);
  grid[8 * size + 8] = bit(7);
  grid[7 * size + 8] = bit(6);
  for (let i = 0; i <= 5; i++) grid[(5 - i) * size + 8] = bit(5 - i);
  // Bottom-left vertical & top-right horizontal
  for (let i = 0; i <= 6; i++) grid[(size - 1 - i) * size + 8] = bit(14 - i);
  for (let i = 0; i <= 7; i++) grid[8 * size + (size - 8 + i)] = bit(7 - i);
}

/** Generates a square boolean matrix (`true` = dark module) for `text`. */
export function generateQrMatrix(text: string): { size: number; modules: boolean[] } {
  const payload = new TextEncoder().encode(text);
  const spec = SPECS_M.find((s) => payload.length + 2 <= s.dataCodewords);
  if (!spec) {
    throw new Error("Value too long for QR code.");
  }

  // Build byte-mode bitstream: mode 0100 (4b) + length (8b) + bytes + terminator + pad
  const bits: number[] = [];
  const pushBits = (val: number, len: number) => {
    for (let i = len - 1; i >= 0; i--) bits.push((val >> i) & 1);
  };
  pushBits(0b0100, 4);
  pushBits(payload.length, 8);
  for (const b of payload) pushBits(b, 8);
  const capBits = spec.dataCodewords * 8;
  pushBits(0, Math.min(4, capBits - bits.length));
  while (bits.length % 8 !== 0) bits.push(0);
  const data = new Uint8Array(spec.dataCodewords);
  for (let i = 0; i < bits.length / 8; i++) {
    let byte = 0;
    for (let b = 0; b < 8; b++) byte = (byte << 1) | bits[i * 8 + b];
    data[i] = byte;
  }
  let padIdx = 0;
  for (let i = bits.length / 8; i < spec.dataCodewords; i++) {
    data[i] = padIdx++ % 2 === 0 ? 0xec : 0x11;
  }

  // Split into blocks & interleave RS error correction codewords
  const dataBlocks: Uint8Array[] = [];
  const ecBlocks: Uint8Array[] = [];
  const baseBlockLen = Math.floor(spec.dataCodewords / spec.blocks);
  const extraBlocks = spec.dataCodewords % spec.blocks;
  let offset = 0;
  for (let b = 0; b < spec.blocks; b++) {
    const len = baseBlockLen + (b >= spec.blocks - extraBlocks ? 1 : 0);
    const slice = data.slice(offset, offset + len);
    offset += len;
    dataBlocks.push(slice);
    ecBlocks.push(rsEncode(slice, spec.ecPerBlock));
  }
  const codewords: number[] = [];
  const maxDataLen = baseBlockLen + (extraBlocks > 0 ? 1 : 0);
  for (let i = 0; i < maxDataLen; i++) {
    for (const blk of dataBlocks) if (i < blk.length) codewords.push(blk[i]);
  }
  for (let i = 0; i < spec.ecPerBlock; i++) {
    for (const blk of ecBlocks) codewords.push(blk[i]);
  }

  // Place fixed function patterns
  const { size } = spec;
  const base = new Int8Array(size * size);
  placeFinder(base, size, 0, 0);
  placeFinder(base, size, 0, size - 7);
  placeFinder(base, size, size - 7, 0);
  for (let i = 8; i < size - 8; i++) {
    const v = i % 2 === 0 ? 2 : -2;
    if (base[6 * size + i] === 0) base[6 * size + i] = v;
    if (base[i * size + 6] === 0) base[i * size + 6] = v;
  }
  // Reserve format info areas & dark module
  for (let i = 0; i <= 8; i++) {
    if (base[8 * size + i] === 0) base[8 * size + i] = -2;
    if (base[i * size + 8] === 0) base[i * size + 8] = -2;
  }
  for (let i = size - 8; i < size; i++) {
    if (base[8 * size + i] === 0) base[8 * size + i] = -2;
    if (base[i * size + 8] === 0) base[i * size + 8] = -2;
  }
  base[(size - 8) * size + 8] = 2;
  for (const r of spec.alignment) {
    for (const c of spec.alignment) {
      if ((r === 6 && c === 6) || (r === 6 && c === size - 7) || (r === size - 7 && c === 6)) {
        continue;
      }
      placeAlignment(base, size, r, c);
    }
  }

  // Place data bits in zigzag column pairs
  let bitIdx = 0;
  const totalBits = codewords.length * 8;
  let upward = true;
  for (let right = size - 1; right >= 1; right -= 2) {
    if (right === 6) right = 5;
    for (let step = 0; step < size; step++) {
      const r = upward ? size - 1 - step : step;
      for (const dc of [0, -1]) {
        const c = right + dc;
        if (base[r * size + c] !== 0) continue;
        const dark = bitIdx < totalBits && ((codewords[bitIdx >> 3] >> (7 - (bitIdx & 7))) & 1) === 1;
        bitIdx++;
        base[r * size + c] = dark ? 1 : -1;
      }
    }
    upward = !upward;
  }

  // Select lowest-penalty mask (0..7)
  let bestGrid = base;
  let bestScore = Infinity;
  for (let mask = 0; mask < 8; mask++) {
    const cand = base.slice();
    for (let r = 0; r < size; r++) {
      for (let c = 0; c < size; c++) {
        const v = cand[r * size + c];
        if (v === 1 || v === -1) {
          const inverted = maskBit(mask, r, c) ? -v : v;
          cand[r * size + c] = inverted;
        }
      }
    }
    writeFormat(cand, size, mask);
    const score = penaltyScore(cand, size);
    if (score < bestScore) {
      bestScore = score;
      bestGrid = cand;
    }
  }

  const modules = new Array<boolean>(size * size);
  for (let i = 0; i < bestGrid.length; i++) modules[i] = bestGrid[i] > 0;
  return { size, modules };
}
