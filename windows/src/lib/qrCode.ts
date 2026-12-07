/**
 * Pure, zero-dependency ISO/IEC 18004 QR Code encoder (Byte mode, Error Correction Level M,
 * Versions 1–10, up to 213 UTF-8 bytes) for rendering crisp native SVG QR codes in Cloak.
 */

export interface QrMatrix {
  version: number;
  size: number;
  modules: boolean[][];
}

// Total data codewords, EC codewords per block, and block groups for Versions 1–10 at ECC Level M.
// Source: ISO/IEC 18004 Table 9.
interface VersionSpecM {
  version: number;
  maxBytes: number; // max byte-mode payload capacity
  totalDataCodewords: number;
  ecPerBlock: number;
  groups: Array<[blocks: number, dataCodewords: number]>;
  alignments: number[];
}

const VERSIONS_M: VersionSpecM[] = [
  { version: 1, maxBytes: 14, totalDataCodewords: 16, ecPerBlock: 10, groups: [[1, 16]], alignments: [] },
  { version: 2, maxBytes: 26, totalDataCodewords: 28, ecPerBlock: 16, groups: [[1, 28]], alignments: [6, 18] },
  { version: 3, maxBytes: 42, totalDataCodewords: 44, ecPerBlock: 26, groups: [[1, 44]], alignments: [6, 22] },
  { version: 4, maxBytes: 62, totalDataCodewords: 64, ecPerBlock: 18, groups: [[2, 32]], alignments: [6, 26] },
  { version: 5, maxBytes: 84, totalDataCodewords: 86, ecPerBlock: 24, groups: [[2, 43]], alignments: [6, 30] },
  { version: 6, maxBytes: 106, totalDataCodewords: 108, ecPerBlock: 16, groups: [[4, 27]], alignments: [6, 34] },
  { version: 7, maxBytes: 122, totalDataCodewords: 124, ecPerBlock: 18, groups: [[4, 31]], alignments: [6, 22, 38] },
  { version: 8, maxBytes: 152, totalDataCodewords: 154, ecPerBlock: 22, groups: [[2, 38], [2, 39]], alignments: [6, 24, 42] },
  { version: 9, maxBytes: 180, totalDataCodewords: 182, ecPerBlock: 22, groups: [[3, 36], [2, 37]], alignments: [6, 26, 46] },
  { version: 10, maxBytes: 213, totalDataCodewords: 216, ecPerBlock: 26, groups: [[4, 43], [1, 44]], alignments: [6, 28, 50] },
];

// GF(256) log/exp tables with primitive polynomial 0x11d (x^8 + x^4 + x^3 + x^2 + 1).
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
  for (let i = 255; i < 512; i++) {
    GF_EXP[i] = GF_EXP[i - 255];
  }
})();

function gfMul(a: number, b: number): number {
  if (a === 0 || b === 0) return 0;
  return GF_EXP[GF_LOG[a] + GF_LOG[b]];
}

function rsGeneratorPoly(degree: number): Uint8Array {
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

function rsRemainder(data: Uint8Array, ecCount: number): Uint8Array {
  const gen = rsGeneratorPoly(ecCount);
  const rem = new Uint8Array(ecCount);
  for (let i = 0; i < data.length; i++) {
    const factor = data[i] ^ rem[0];
    rem.copyWithin(0, 1);
    rem[ecCount - 1] = 0;
    if (factor !== 0) {
      for (let j = 0; j < ecCount; j++) {
        rem[j] ^= gfMul(gen[j + 1], factor);
      }
    }
  }
  return rem;
}

function appendBits(bits: number[], value: number, count: number): void {
  for (let i = count - 1; i >= 0; i--) {
    bits.push((value >>> i) & 1);
  }
}

function encodeDataAndEcc(payload: Uint8Array, spec: VersionSpecM): Uint8Array {
  const bits: number[] = [];
  // Byte mode indicator: 0100
  appendBits(bits, 0b0100, 4);
  // Character count indicator: 8 bits for Versions 1–9, 16 bits for Versions 10+
  const countBits = spec.version >= 10 ? 16 : 8;
  appendBits(bits, payload.length, countBits);
  for (const byte of payload) {
    appendBits(bits, byte, 8);
  }

  const totalDataBits = spec.totalDataCodewords * 8;
  // Terminator (up to 4 zero bits)
  const terminator = Math.min(4, totalDataBits - bits.length);
  appendBits(bits, 0, terminator);
  // Pad to byte boundary
  while (bits.length % 8 !== 0) bits.push(0);

  const dataBytes = new Uint8Array(spec.totalDataCodewords);
  let byteIdx = 0;
  for (let i = 0; i < bits.length; i += 8) {
    let b = 0;
    for (let k = 0; k < 8; k++) b = (b << 1) | bits[i + k];
    dataBytes[byteIdx++] = b;
  }
  // Pad codewords 0xEC, 0x11
  let padToggle = 0;
  while (byteIdx < spec.totalDataCodewords) {
    dataBytes[byteIdx++] = padToggle === 0 ? 0xec : 0x11;
    padToggle ^= 1;
  }

  // Split into blocks and compute Reed-Solomon EC codewords
  const dataBlocks: Uint8Array[] = [];
  const ecBlocks: Uint8Array[] = [];
  let offset = 0;
  for (const [blockCount, cwCount] of spec.groups) {
    for (let b = 0; b < blockCount; b++) {
      const slice = dataBytes.subarray(offset, offset + cwCount);
      offset += cwCount;
      dataBlocks.push(slice);
      ecBlocks.push(rsRemainder(slice, spec.ecPerBlock));
    }
  }

  // Interleave data codewords, then EC codewords
  const maxDataLen = Math.max(...dataBlocks.map((b) => b.length));
  const out: number[] = [];
  for (let i = 0; i < maxDataLen; i++) {
    for (const block of dataBlocks) {
      if (i < block.length) out.push(block[i]);
    }
  }
  for (let i = 0; i < spec.ecPerBlock; i++) {
    for (const block of ecBlocks) {
      out.push(block[i]);
    }
  }
  return Uint8Array.from(out);
}

// BCH(15,5) format bits for ECC Level M (00) + mask (0..7), XORed with 0x5412.
function computeFormatBits(mask: number): number {
  const data = (0b00 << 3) | (mask & 0b111); // Level M = 00
  let rem = data << 10;
  for (let i = 14; i >= 10; i--) {
    if ((rem >>> i) & 1) {
      rem ^= 0x537 << (i - 10);
    }
  }
  return ((data << 10) | rem) ^ 0x5412;
}

// BCH(18,6) version info bits for Versions 7+.
function computeVersionBits(version: number): number {
  let rem = version << 12;
  for (let i = 17; i >= 12; i--) {
    if ((rem >>> i) & 1) {
      rem ^= 0x1f25 << (i - 12);
    }
  }
  return (version << 12) | rem;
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
    case 7: return (((r + c) % 2) + ((r * c) % 3)) % 2 === 0;
    default: return false;
  }
}

function buildFunctionGrid(spec: VersionSpecM): {
  size: number;
  modules: boolean[][];
  isFunc: boolean[][];
} {
  const size = 21 + 4 * (spec.version - 1);
  const modules = Array.from({ length: size }, () => Array<boolean>(size).fill(false));
  const isFunc = Array.from({ length: size }, () => Array<boolean>(size).fill(false));

  const setFunc = (r: number, c: number, dark: boolean) => {
    if (r < 0 || r >= size || c < 0 || c >= size) return;
    modules[r][c] = dark;
    isFunc[r][c] = true;
  };

  // Finder patterns + separators
  const drawFinder = (top: number, left: number) => {
    for (let dr = -1; dr <= 7; dr++) {
      for (let dc = -1; dc <= 7; dc++) {
        const r = top + dr;
        const c = left + dc;
        if (r < 0 || r >= size || c < 0 || c >= size) continue;
        const inOuter = dr >= 0 && dr <= 6 && dc >= 0 && dc <= 6;
        const isBorder = dr === 0 || dr === 6 || dc === 0 || dc === 6;
        const isCenter = dr >= 2 && dr <= 4 && dc >= 2 && dc <= 4;
        setFunc(r, c, inOuter && (isBorder || isCenter));
      }
    }
  };
  drawFinder(0, 0);
  drawFinder(0, size - 7);
  drawFinder(size - 7, 0);

  // Alignment patterns
  const centers = spec.alignments;
  for (let i = 0; i < centers.length; i++) {
    for (let j = 0; j < centers.length; j++) {
      const last = centers.length - 1;
      if ((i === 0 && j === 0) || (i === 0 && j === last) || (i === last && j === 0)) continue;
      const cr = centers[i];
      const cc = centers[j];
      for (let dr = -2; dr <= 2; dr++) {
        for (let dc = -2; dc <= 2; dc++) {
          const dist = Math.max(Math.abs(dr), Math.abs(dc));
          setFunc(cr + dr, cc + dc, dist !== 1);
        }
      }
    }
  }

  // Timing patterns
  for (let i = 8; i < size - 8; i++) {
    if (!isFunc[6][i]) setFunc(6, i, i % 2 === 0);
    if (!isFunc[i][6]) setFunc(i, 6, i % 2 === 0);
  }

  // Dark module
  setFunc(4 * spec.version + 9, 8, true);

  // Reserve format info areas
  for (let i = 0; i <= 8; i++) {
    if (i !== 6) {
      isFunc[8][i] = true;
      isFunc[i][8] = true;
    }
  }
  for (let i = 0; i < 8; i++) isFunc[8][size - 1 - i] = true;
  for (let i = 0; i < 7; i++) isFunc[size - 1 - i][8] = true;

  // Version info areas (Versions 7+)
  if (spec.version >= 7) {
    const vBits = computeVersionBits(spec.version);
    for (let i = 0; i < 18; i++) {
      const dark = ((vBits >>> i) & 1) !== 0;
      const a = Math.floor(i / 3);
      const b = size - 11 + (i % 3);
      setFunc(a, b, dark);
      setFunc(b, a, dark);
    }
  }

  return { size, modules, isFunc };
}

function drawFormatBits(modules: boolean[][], size: number, mask: number): void {
  const bits = computeFormatBits(mask);
  const bit = (i: number) => ((bits >>> i) & 1) !== 0;

  // Around top-left finder
  for (let i = 0; i <= 5; i++) modules[8][i] = bit(14 - i);
  modules[8][7] = bit(8);
  modules[8][8] = bit(7);
  modules[7][8] = bit(6);
  for (let i = 0; i <= 5; i++) modules[5 - i][8] = bit(5 - i);

  // Bottom-left & top-right copies
  for (let i = 0; i < 7; i++) modules[size - 1 - i][8] = bit(14 - i);
  for (let i = 0; i < 8; i++) modules[8][size - 8 + i] = bit(7 - i);
}

function evaluatePenalty(modules: boolean[][], size: number): number {
  let penalty = 0;
  // Rule 1: runs of 5+ same color in rows and columns
  for (let r = 0; r < size; r++) {
    let runRow = 1;
    let runCol = 1;
    for (let c = 1; c < size; c++) {
      if (modules[r][c] === modules[r][c - 1]) {
        runRow++;
        if (runRow === 5) penalty += 3;
        else if (runRow > 5) penalty += 1;
      } else {
        runRow = 1;
      }
      if (modules[c][r] === modules[c - 1][r]) {
        runCol++;
        if (runCol === 5) penalty += 3;
        else if (runCol > 5) penalty += 1;
      } else {
        runCol = 1;
      }
    }
  }
  // Rule 2: 2x2 solid blocks
  for (let r = 0; r < size - 1; r++) {
    for (let c = 0; c < size - 1; c++) {
      const v = modules[r][c];
      if (v === modules[r][c + 1] && v === modules[r + 1][c] && v === modules[r + 1][c + 1]) {
        penalty += 3;
      }
    }
  }
  // Rule 4: dark module balance around 50%
  let dark = 0;
  for (let r = 0; r < size; r++) {
    for (let c = 0; c < size; c++) {
      if (modules[r][c]) dark++;
    }
  }
  const total = size * size;
  const deviation = Math.abs(Math.trunc((dark * 100) / total) - 50);
  penalty += Math.trunc(deviation / 5) * 10;
  return penalty;
}

/** Encodes `text` as an ISO/IEC 18004 QR Code matrix (Byte mode, ECC Level M, V1–V10). */
export function encodeQrCode(text: string): QrMatrix {
  if (!text) {
    throw new Error("QR code text must not be empty.");
  }
  const bytes = new TextEncoder().encode(text);
  const spec = VERSIONS_M.find((v) => bytes.length <= v.maxBytes);
  if (!spec) {
    throw new Error(`QR code payload too long (${bytes.length} bytes; max 213).`);
  }

  const codewords = encodeDataAndEcc(bytes, spec);
  const { size, modules: base, isFunc } = buildFunctionGrid(spec);

  // Place data bits in upward/downward 2-column zig-zag
  let bitIdx = 0;
  const totalBits = codewords.length * 8;
  let upward = true;
  for (let right = size - 1; right >= 1; right -= 2) {
    if (right === 6) right = 5; // Skip vertical timing column
    for (let step = 0; step < size; step++) {
      const r = upward ? size - 1 - step : step;
      for (let dx = 0; dx < 2; dx++) {
        const c = right - dx;
        if (isFunc[r][c]) continue;
        let dark = false;
        if (bitIdx < totalBits) {
          dark = ((codewords[bitIdx >>> 3] >>> (7 - (bitIdx & 7))) & 1) !== 0;
          bitIdx++;
        }
        base[r][c] = dark;
      }
    }
    upward = !upward;
  }

  // Pick lowest-penalty mask out of 0..7
  let bestPenalty = Number.POSITIVE_INFINITY;
  let bestModules = base;
  for (let mask = 0; mask < 8; mask++) {
    const candidate = base.map((row, r) =>
      row.map((val, c) => (isFunc[r][c] ? val : val !== maskBit(mask, r, c))),
    );
    drawFormatBits(candidate, size, mask);
    const penalty = evaluatePenalty(candidate, size);
    if (penalty < bestPenalty) {
      bestPenalty = penalty;
      bestModules = candidate;
    }
  }

  return { version: spec.version, size, modules: bestModules };
}

/** Converts a `QrMatrix` into a single compact SVG `<path d="...">` string (with 4-module quiet zone). */
export function qrMatrixToSvgPath(matrix: QrMatrix, quietZone = 4): { viewBoxSize: number; pathData: string } {
  const parts: string[] = [];
  for (let r = 0; r < matrix.size; r++) {
    const row = matrix.modules[r];
    for (let c = 0; c < matrix.size; c++) {
      if (row[c]) {
        parts.push(`M${c + quietZone},${r + quietZone}h1v1h-1z`);
      }
    }
  }
  return {
    viewBoxSize: matrix.size + quietZone * 2,
    pathData: parts.join(""),
  };
}
