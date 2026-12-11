// Pure ISO/IEC 18004 QR Code encoder (Byte mode, ECC Level M, Versions 1–16, up to 450 UTF-8 bytes).
export interface QrMatrix { version: number; size: number; modules: boolean[][]; }
type Spec = [number, number, number, number, Array<[number, number]>, number[]];
const VERSIONS_M: Spec[] = [
  [1, 14, 16, 10, [[1, 16]], []], [2, 26, 28, 16, [[1, 28]], [6, 18]], [3, 42, 44, 26, [[1, 44]], [6, 22]], [4, 62, 64, 18, [[2, 32]], [6, 26]], [5, 84, 86, 24, [[2, 43]], [6, 30]],
  [6, 106, 108, 16, [[4, 27]], [6, 34]], [7, 122, 124, 18, [[4, 31]], [6, 22, 38]], [8, 152, 154, 22, [[2, 38], [2, 39]], [6, 24, 42]], [9, 180, 182, 22, [[3, 36], [2, 37]], [6, 26, 46]], [10, 213, 216, 26, [[4, 43], [1, 44]], [6, 28, 50]],
  [11, 251, 254, 30, [[1, 50], [4, 51]], [6, 30, 54]], [12, 287, 290, 22, [[6, 36], [2, 37]], [6, 32, 58]], [13, 331, 334, 22, [[8, 37], [1, 38]], [6, 34, 62]],
  [14, 362, 365, 24, [[4, 40], [5, 41]], [6, 26, 46, 66]], [15, 412, 415, 24, [[5, 41], [5, 42]], [6, 26, 48, 70]], [16, 450, 453, 28, [[7, 45], [3, 46]], [6, 26, 50, 74]],
];
const GF_EXP = new Uint8Array(512), GF_LOG = new Uint8Array(256);
for (let i = 0, x = 1; i < 255; i++) { GF_EXP[i] = GF_EXP[i + 255] = x; GF_LOG[x] = i; x = (x << 1) ^ (x & 0x80 ? 0x11d : 0); }
const gfMul = (a: number, b: number) => (a && b ? GF_EXP[GF_LOG[a] + GF_LOG[b]] : 0);
const bch = (val: number, shift: number, poly: number) => { let r = val << shift; for (let i = shift + 5; i >= shift; i--) if ((r >>> i) & 1) r ^= poly << (i - shift); return (val << shift) | r; };
const MASKS: Array<(r: number, c: number) => boolean> = [
  (r, c) => (r + c) % 2 === 0, (r) => r % 2 === 0, (_, c) => c % 3 === 0, (r, c) => (r + c) % 3 === 0,
  (r, c) => (Math.floor(r / 2) + Math.floor(c / 3)) % 2 === 0, (r, c) => ((r * c) % 2) + ((r * c) % 3) === 0,
  (r, c) => (((r * c) % 2) + ((r * c) % 3)) % 2 === 0, (r, c) => (((r + c) % 2) + ((r * c) % 3)) % 2 === 0,
];

function rsRemainder(data: Uint8Array, ec: number): Uint8Array {
  let gen = new Uint8Array([1]);
  for (let i = 0; i < ec; i++) { const next = new Uint8Array(gen.length + 1); for (let j = 0; j < gen.length; j++) { next[j] ^= gen[j]; next[j + 1] ^= gfMul(gen[j], GF_EXP[i]); } gen = next; }
  const rem = new Uint8Array(ec);
  for (const byte of data) { const f = byte ^ rem[0]; rem.copyWithin(0, 1); rem[ec - 1] = 0; if (f) for (let j = 0; j < ec; j++) rem[j] ^= gfMul(gen[j + 1], f); }
  return rem;
}

function encodeCodewords(payload: Uint8Array, [ver, , totalData, ec, groups]: Spec): Uint8Array {
  const bits: number[] = [], push = (val: number, n: number) => { for (let i = n - 1; i >= 0; i--) bits.push((val >>> i) & 1); };
  push(0b0100, 4); push(payload.length, ver >= 10 ? 16 : 8); payload.forEach((b) => push(b, 8));
  push(0, Math.min(4, totalData * 8 - bits.length));
  while (bits.length % 8) bits.push(0);
  const data = new Uint8Array(totalData);
  let idx = 0, off = 0;
  for (let i = 0; i < bits.length; i += 8) { let b = 0; for (let k = 0; k < 8; k++) b = (b << 1) | bits[i + k]; data[idx++] = b; }
  for (let t = 0; idx < totalData; t ^= 1) data[idx++] = t ? 0x11 : 0xec;
  const dBlks: Uint8Array[] = [], eBlks: Uint8Array[] = [];
  for (const [cnt, cw] of groups) for (let b = 0; b < cnt; b++, off += cw) { const s = data.subarray(off, off + cw); dBlks.push(s); eBlks.push(rsRemainder(s, ec)); }
  const out: number[] = [], maxLen = Math.max(...dBlks.map((b) => b.length));
  for (let i = 0; i < maxLen; i++) for (const blk of dBlks) if (i < blk.length) out.push(blk[i]);
  for (let i = 0; i < ec; i++) for (const blk of eBlks) out.push(blk[i]);
  return Uint8Array.from(out);
}

function buildFunctionGrid([ver, , , , , align]: Spec) {
  const size = 21 + 4 * (ver - 1), grid = () => Array.from({ length: size }, () => Array<boolean>(size).fill(false)), modules = grid(), isFunc = grid();
  const set = (r: number, c: number, dark: boolean) => { if (r >= 0 && r < size && c >= 0 && c < size) { modules[r][c] = dark; isFunc[r][c] = true; } };
  for (const [tr, tc] of [[0, 0], [0, size - 7], [size - 7, 0]]) for (let dr = -1; dr <= 7; dr++) for (let dc = -1; dc <= 7; dc++)
    set(tr + dr, tc + dc, dr >= 0 && dr <= 6 && dc >= 0 && dc <= 6 && (dr === 0 || dr === 6 || dc === 0 || dc === 6 || (dr >= 2 && dr <= 4 && dc >= 2 && dc <= 4)));
  const last = align.length - 1;
  for (let i = 0; i < align.length; i++) for (let j = 0; j < align.length; j++) if (!((i === 0 && (j === 0 || j === last)) || (i === last && j === 0)))
    for (let dr = -2; dr <= 2; dr++) for (let dc = -2; dc <= 2; dc++) set(align[i] + dr, align[j] + dc, Math.max(Math.abs(dr), Math.abs(dc)) !== 1);
  for (let i = 8; i < size - 8; i++) { if (!isFunc[6][i]) set(6, i, i % 2 === 0); if (!isFunc[i][6]) set(i, 6, i % 2 === 0); }
  set(4 * ver + 9, 8, true);
  for (let i = 0; i <= 8; i++) if (i !== 6) isFunc[8][i] = isFunc[i][8] = true;
  for (let i = 0; i < 8; i++) { isFunc[8][size - 1 - i] = true; if (i < 7) isFunc[size - 1 - i][8] = true; }
  if (ver >= 7) { const vb = bch(ver, 12, 0x1f25); for (let i = 0; i < 18; i++) { const d = ((vb >>> i) & 1) !== 0, a = Math.floor(i / 3), b = size - 11 + (i % 3); set(a, b, d); set(b, a, d); } }
  return { size, modules, isFunc };
}

function penalty(m: boolean[][], size: number): number {
  let score = 0, dark = 0;
  for (let r = 0; r < size; r++) {
    let rr = 1, rc = 1;
    for (let c = 0; c < size; c++) {
      if (m[r][c]) dark++;
      if (c > 0) { rr = m[r][c] === m[r][c - 1] ? rr + 1 : 1; rc = m[c][r] === m[c - 1][r] ? rc + 1 : 1; score += (rr === 5 ? 3 : rr > 5 ? 1 : 0) + (rc === 5 ? 3 : rc > 5 ? 1 : 0); }
      if (r < size - 1 && c < size - 1 && m[r][c] === m[r][c + 1] && m[r][c] === m[r + 1][c] && m[r][c] === m[r + 1][c + 1]) score += 3;
    }
  }
  return score + Math.trunc(Math.abs(Math.trunc((dark * 100) / (size * size)) - 50) / 5) * 10;
}

export function encodeQrCode(text: string): QrMatrix {
  if (!text) throw new Error("QR code text must not be empty.");
  const bytes = new TextEncoder().encode(text), spec = VERSIONS_M.find((v) => bytes.length <= v[1]);
  if (!spec) throw new Error(`QR code payload too long (${bytes.length} bytes; max 450).`);
  const cw = encodeCodewords(bytes, spec), { size, modules: base, isFunc } = buildFunctionGrid(spec), totalBits = cw.length * 8;
  for (let right = size - 1, up = true, bi = 0; right >= 1; right -= 2, up = !up) {
    if (right === 6) right = 5;
    for (let s = 0; s < size; s++) for (let dx = 0; dx < 2; dx++) {
      const r = up ? size - 1 - s : s, c = right - dx;
      if (!isFunc[r][c]) { base[r][c] = bi < totalBits && ((cw[bi >>> 3] >>> (7 - (bi & 7))) & 1) !== 0; if (bi < totalBits) bi++; }
    }
  }
  let best = Infinity, bestModules = base;
  for (let mask = 0; mask < 8; mask++) {
    const fn = MASKS[mask], cand = base.map((row, r) => row.map((v, c) => (isFunc[r][c] ? v : v !== fn(r, c))));
    const bits = bch(mask & 7, 10, 0x537) ^ 0x5412, bit = (i: number) => ((bits >>> i) & 1) !== 0;
    for (let i = 0; i <= 5; i++) { cand[8][i] = bit(14 - i); cand[5 - i][8] = bit(5 - i); }
    cand[8][7] = bit(8); cand[8][8] = bit(7); cand[7][8] = bit(6);
    for (let i = 0; i < 8; i++) { cand[8][size - 8 + i] = bit(7 - i); if (i < 7) cand[size - 1 - i][8] = bit(14 - i); }
    const p = penalty(cand, size);
    if (p < best) { best = p; bestModules = cand; }
  }
  return { version: spec[0], size, modules: bestModules };
}

export function qrMatrixToSvgPath(matrix: QrMatrix, quietZone = 4): { viewBoxSize: number; pathData: string } {
  const parts: string[] = [];
  for (let r = 0; r < matrix.size; r++) for (let c = 0; c < matrix.size; c++) if (matrix.modules[r][c]) parts.push(`M${c + quietZone},${r + quietZone}h1v1h-1z`);
  return { viewBoxSize: matrix.size + quietZone * 2, pathData: parts.join("") };
}
