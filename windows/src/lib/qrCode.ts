// Pure ISO/IEC 18004 QR Code encoder (Byte mode, ECC Level M, Versions 1–10, up to 213 UTF-8 bytes).

export interface QrMatrix { version: number; size: number; modules: boolean[][]; }

type VersionSpecM = [version: number, maxBytes: number, totalData: number, ecPerBlock: number, groups: Array<[number, number]>, alignments: number[]];

const VERSIONS_M: VersionSpecM[] = [
  [1, 14, 16, 10, [[1, 16]], []],
  [2, 26, 28, 16, [[1, 28]], [6, 18]],
  [3, 42, 44, 26, [[1, 44]], [6, 22]],
  [4, 62, 64, 18, [[2, 32]], [6, 26]],
  [5, 84, 86, 24, [[2, 43]], [6, 30]],
  [6, 106, 108, 16, [[4, 27]], [6, 34]],
  [7, 122, 124, 18, [[4, 31]], [6, 22, 38]],
  [8, 152, 154, 22, [[2, 38], [2, 39]], [6, 24, 42]],
  [9, 180, 182, 22, [[3, 36], [2, 37]], [6, 26, 46]],
  [10, 213, 216, 26, [[4, 43], [1, 44]], [6, 28, 50]],
];

const GF_EXP = new Uint8Array(512);
const GF_LOG = new Uint8Array(256);
for (let i = 0, x = 1; i < 255; i++) {
  GF_EXP[i] = x; GF_LOG[x] = i;
  x = (x << 1) ^ (x & 0x80 ? 0x11d : 0);
}
for (let i = 255; i < 512; i++) GF_EXP[i] = GF_EXP[i - 255];

const gfMul = (a: number, b: number) => (a && b ? GF_EXP[GF_LOG[a] + GF_LOG[b]] : 0);

function rsRemainder(data: Uint8Array, ecCount: number): Uint8Array {
  let gen = new Uint8Array([1]);
  for (let i = 0; i < ecCount; i++) {
    const next = new Uint8Array(gen.length + 1);
    for (let j = 0; j < gen.length; j++) {
      next[j] ^= gen[j];
      next[j + 1] ^= gfMul(gen[j], GF_EXP[i]);
    }
    gen = next;
  }
  const rem = new Uint8Array(ecCount);
  for (const byte of data) {
    const factor = byte ^ rem[0];
    rem.copyWithin(0, 1);
    rem[ecCount - 1] = 0;
    if (factor) for (let j = 0; j < ecCount; j++) rem[j] ^= gfMul(gen[j + 1], factor);
  }
  return rem;
}

function encodeDataAndEcc(payload: Uint8Array, [version, , totalData, ecPerBlock, groups]: VersionSpecM): Uint8Array {
  const bits: number[] = [];
  const push = (val: number, n: number) => { for (let i = n - 1; i >= 0; i--) bits.push((val >>> i) & 1); };
  push(0b0100, 4);
  push(payload.length, version >= 10 ? 16 : 8);
  for (const b of payload) push(b, 8);
  push(0, Math.min(4, totalData * 8 - bits.length));
  while (bits.length % 8) bits.push(0);

  const data = new Uint8Array(totalData);
  let idx = 0;
  for (let i = 0; i < bits.length; i += 8) {
    let b = 0;
    for (let k = 0; k < 8; k++) b = (b << 1) | bits[i + k];
    data[idx++] = b;
  }
  for (let t = 0; idx < totalData; t ^= 1) data[idx++] = t ? 0x11 : 0xec;

  const dataBlocks: Uint8Array[] = [];
  const ecBlocks: Uint8Array[] = [];
  let off = 0;
  for (const [cnt, cw] of groups) {
    for (let b = 0; b < cnt; b++, off += cw) {
      const slice = data.subarray(off, off + cw);
      dataBlocks.push(slice);
      ecBlocks.push(rsRemainder(slice, ecPerBlock));
    }
  }
  const out: number[] = [];
  const maxLen = Math.max(...dataBlocks.map((b) => b.length));
  for (let i = 0; i < maxLen; i++) for (const blk of dataBlocks) if (i < blk.length) out.push(blk[i]);
  for (let i = 0; i < ecPerBlock; i++) for (const blk of ecBlocks) out.push(blk[i]);
  return Uint8Array.from(out);
}

const bch = (val: number, shift: number, poly: number) => {
  let rem = val << shift;
  for (let i = shift + 5; i >= shift; i--) if ((rem >>> i) & 1) rem ^= poly << (i - shift);
  return (val << shift) | rem;
};

const MASKS: Array<(r: number, c: number) => boolean> = [
  (r, c) => (r + c) % 2 === 0,
  (r) => r % 2 === 0,
  (_, c) => c % 3 === 0,
  (r, c) => (r + c) % 3 === 0,
  (r, c) => (Math.floor(r / 2) + Math.floor(c / 3)) % 2 === 0,
  (r, c) => ((r * c) % 2) + ((r * c) % 3) === 0,
  (r, c) => (((r * c) % 2) + ((r * c) % 3)) % 2 === 0,
  (r, c) => (((r + c) % 2) + ((r * c) % 3)) % 2 === 0,
];

function buildFunctionGrid([version, , , , , alignments]: VersionSpecM) {
  const size = 21 + 4 * (version - 1);
  const modules = Array.from({ length: size }, () => Array<boolean>(size).fill(false));
  const isFunc = Array.from({ length: size }, () => Array<boolean>(size).fill(false));
  const set = (r: number, c: number, dark: boolean) => {
    if (r >= 0 && r < size && c >= 0 && c < size) { modules[r][c] = dark; isFunc[r][c] = true; }
  };

  for (const [tr, tc] of [[0, 0], [0, size - 7], [size - 7, 0]]) {
    for (let dr = -1; dr <= 7; dr++) for (let dc = -1; dc <= 7; dc++) {
      const inBox = dr >= 0 && dr <= 6 && dc >= 0 && dc <= 6;
      set(tr + dr, tc + dc, inBox && (dr === 0 || dr === 6 || dc === 0 || dc === 6 || (dr >= 2 && dr <= 4 && dc >= 2 && dc <= 4)));
    }
  }
  const last = alignments.length - 1;
  for (let i = 0; i < alignments.length; i++) for (let j = 0; j < alignments.length; j++) {
    if ((i === 0 && j === 0) || (i === 0 && j === last) || (i === last && j === 0)) continue;
    for (let dr = -2; dr <= 2; dr++) for (let dc = -2; dc <= 2; dc++)
      set(alignments[i] + dr, alignments[j] + dc, Math.max(Math.abs(dr), Math.abs(dc)) !== 1);
  }
  for (let i = 8; i < size - 8; i++) {
    if (!isFunc[6][i]) set(6, i, i % 2 === 0);
    if (!isFunc[i][6]) set(i, 6, i % 2 === 0);
  }
  set(4 * version + 9, 8, true);
  for (let i = 0; i <= 8; i++) if (i !== 6) { isFunc[8][i] = true; isFunc[i][8] = true; }
  for (let i = 0; i < 8; i++) isFunc[8][size - 1 - i] = true;
  for (let i = 0; i < 7; i++) isFunc[size - 1 - i][8] = true;
  if (version >= 7) {
    const vBits = bch(version, 12, 0x1f25);
    for (let i = 0; i < 18; i++) {
      const dark = ((vBits >>> i) & 1) !== 0;
      const a = Math.floor(i / 3), b = size - 11 + (i % 3);
      set(a, b, dark); set(b, a, dark);
    }
  }
  return { size, modules, isFunc };
}

function drawFormatBits(m: boolean[][], size: number, mask: number) {
  const bits = bch(mask & 7, 10, 0x537) ^ 0x5412;
  const bit = (i: number) => ((bits >>> i) & 1) !== 0;
  for (let i = 0; i <= 5; i++) { m[8][i] = bit(14 - i); m[5 - i][8] = bit(5 - i); }
  m[8][7] = bit(8); m[8][8] = bit(7); m[7][8] = bit(6);
  for (let i = 0; i < 7; i++) m[size - 1 - i][8] = bit(14 - i);
  for (let i = 0; i < 8; i++) m[8][size - 8 + i] = bit(7 - i);
}

function evaluatePenalty(m: boolean[][], size: number): number {
  let penalty = 0, dark = 0;
  for (let r = 0; r < size; r++) {
    let rr = 1, rc = 1;
    for (let c = 0; c < size; c++) {
      if (m[r][c]) dark++;
      if (c > 0) {
        rr = m[r][c] === m[r][c - 1] ? rr + 1 : 1;
        if (rr === 5) penalty += 3; else if (rr > 5) penalty += 1;
        rc = m[c][r] === m[c - 1][r] ? rc + 1 : 1;
        if (rc === 5) penalty += 3; else if (rc > 5) penalty += 1;
      }
      if (r < size - 1 && c < size - 1 && m[r][c] === m[r][c + 1] && m[r][c] === m[r + 1][c] && m[r][c] === m[r + 1][c + 1]) {
        penalty += 3;
      }
    }
  }
  return penalty + Math.trunc(Math.abs(Math.trunc((dark * 100) / (size * size)) - 50) / 5) * 10;
}

/** Encodes `text` as an ISO/IEC 18004 QR Code matrix (Byte mode, ECC Level M, V1–V10). */
export function encodeQrCode(text: string): QrMatrix {
  if (!text) throw new Error("QR code text must not be empty.");
  const bytes = new TextEncoder().encode(text);
  const spec = VERSIONS_M.find((v) => bytes.length <= v[1]);
  if (!spec) throw new Error(`QR code payload too long (${bytes.length} bytes; max 213).`);

  const codewords = encodeDataAndEcc(bytes, spec);
  const { size, modules: base, isFunc } = buildFunctionGrid(spec);
  let bitIdx = 0;
  const totalBits = codewords.length * 8;
  for (let right = size - 1, up = true; right >= 1; right -= 2, up = !up) {
    if (right === 6) right = 5;
    for (let step = 0; step < size; step++) {
      const r = up ? size - 1 - step : step;
      for (let dx = 0; dx < 2; dx++) {
        const c = right - dx;
        if (isFunc[r][c]) continue;
        base[r][c] = bitIdx < totalBits && ((codewords[bitIdx >>> 3] >>> (7 - (bitIdx & 7))) & 1) !== 0;
        if (bitIdx < totalBits) bitIdx++;
      }
    }
  }

  let bestPenalty = Infinity, bestModules = base;
  for (let mask = 0; mask < 8; mask++) {
    const fn = MASKS[mask];
    const cand = base.map((row, r) => row.map((v, c) => (isFunc[r][c] ? v : v !== fn(r, c))));
    drawFormatBits(cand, size, mask);
    const p = evaluatePenalty(cand, size);
    if (p < bestPenalty) { bestPenalty = p; bestModules = cand; }
  }
  return { version: spec[0], size, modules: bestModules };
}

/** Converts a `QrMatrix` into a compact SVG `<path d="...">` string with quiet zone. */
export function qrMatrixToSvgPath(matrix: QrMatrix, quietZone = 4): { viewBoxSize: number; pathData: string } {
  const parts: string[] = [];
  for (let r = 0; r < matrix.size; r++) {
    const row = matrix.modules[r];
    for (let c = 0; c < matrix.size; c++) if (row[c]) parts.push(`M${c + quietZone},${r + quietZone}h1v1h-1z`);
  }
  return { viewBoxSize: matrix.size + quietZone * 2, pathData: parts.join("") };
}
