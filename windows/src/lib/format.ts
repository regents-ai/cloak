const INT_FMT = new Intl.NumberFormat(undefined, { maximumFractionDigits: 0 });
const PLURAL_RULES = new Intl.PluralRules("en-US");

export const formatInt = (n: number): string => (Number.isFinite(n) ? INT_FMT.format(Math.trunc(n)) : "0");
export const formatCount = (count: number, one: string, many: string): string => {
  const safe = Number.isFinite(count) ? Math.trunc(count) : 0;
  return `${INT_FMT.format(safe)} ${PLURAL_RULES.select(safe) === "one" ? one : many}`;
};
export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return "0 B";
  if (bytes < 1024) return `${INT_FMT.format(Math.round(bytes))} B`;
  if (bytes < 1024 ** 2) return `${(bytes / 1024).toLocaleString(undefined, { maximumFractionDigits: 1, minimumFractionDigits: 1 })} KB`;
  if (bytes < 1024 ** 3) return `${(bytes / 1024 ** 2).toLocaleString(undefined, { maximumFractionDigits: bytes >= 10 * 1024 ** 2 ? 1 : 2, minimumFractionDigits: bytes >= 10 * 1024 ** 2 ? 1 : 2 })} MB`;
  if (bytes < 1024 ** 4) return `${(bytes / 1024 ** 3).toLocaleString(undefined, { maximumFractionDigits: 2, minimumFractionDigits: 2 })} GB`;
  return `${(bytes / 1024 ** 4).toLocaleString(undefined, { maximumFractionDigits: 2, minimumFractionDigits: 2 })} TB`;
}
export function errText(err: unknown): string {
  if (err instanceof Error) return err.message;
  if (typeof err === "string") return err;
  if (err && typeof err === "object" && "message" in err && typeof (err as { message: unknown }).message === "string") return (err as { message: string }).message;
  return String(err);
}
export function graphemes(text: string): string[] {
  if (typeof Intl !== "undefined" && "Segmenter" in Intl) return Array.from(new Intl.Segmenter(undefined, { granularity: "grapheme" }).segment(text), (s) => s.segment);
  return Array.from(text);
}
export function shortMiddle(text: string, head = 10, tail = 8): string {
  const chars = graphemes(text);
  return chars.length <= head + tail + 3 ? text : `${chars.slice(0, head).join("")}…${chars.slice(-tail).join("")}`;
}
export function sliceGraphemes(text: string, max: number): string {
  const chars = graphemes(text);
  return chars.length <= max ? text : `${chars.slice(0, max).join("")}…`;
}
export function formatCountdown(seconds: number): string {
  if (!Number.isFinite(seconds) || seconds <= 0) return "0s";
  const s = Math.floor(seconds), d = Math.floor(s / 86400), h = Math.floor((s % 86400) / 3600), m = Math.floor((s % 3600) / 60), rem = s % 60;
  if (d > 0) return `${INT_FMT.format(d)}d ${h}h`;
  if (h > 0) return `${h}h ${String(m).padStart(2, "0")}m`;
  return m > 0 ? `${m}m ${String(rem).padStart(2, "0")}s` : `${rem}s`;
}
export function safeDate(input: string | number | null | undefined): Date | null {
  if (input === null || input === undefined || input === "") return null;
  const ms = typeof input === "number" ? (input > 0 && input < 1e12 ? input * 1000 : input) : Date.parse(input);
  if (!Number.isFinite(ms) || ms <= 0) return null;
  return new Date(ms);
}
export function formatDateTime(input: string | number | null | undefined, opts?: Intl.DateTimeFormatOptions): string {
  const d = safeDate(input);
  return d ? d.toLocaleString(undefined, opts) : "—";
}
export function formatTime(iso: string | number | null | undefined): string {
  const d = safeDate(iso);
  return d ? d.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", second: "2-digit" }) : "—";
}
export function formatBytesProgress(d: number, t: number): string {
  const sd = Number.isFinite(d) && d >= 0 ? d : 0, st = Number.isFinite(t) && t > 0 ? t : 0, clamped = st > 0 ? Math.min(sd, st) : sd;
  if (st >= 1_000_000_000) {
    const fmtGb = (v: number) => (v / 1024 ** 3).toLocaleString(undefined, { minimumFractionDigits: 1, maximumFractionDigits: 1 });
    if (clamped > 0 && clamped < 100_000_000) return `${formatBytes(clamped)} of ${fmtGb(st)} GB`;
    return `${fmtGb(clamped)} of ${fmtGb(st)} GB`;
  }
  const fmtMb = (v: number) => Math.round(v / 1024 ** 2).toLocaleString(undefined);
  return `${fmtMb(clamped)} of ${fmtMb(st)} MB`;
}
export const downloadWord = (phase: string | undefined) => (phase === "verifying" ? "Checking" : phase === "paused" ? "Paused" : "Downloading");
export const formatGib = (bytes: number) => (!Number.isFinite(bytes) || bytes < 0 ? "0 GB" : `${INT_FMT.format(Math.round(bytes / 1024 ** 3))} GB`);
export const formatGbValue = (gb: number) => (!Number.isFinite(gb) || gb < 0 ? "—" : `${gb.toLocaleString(undefined, { minimumFractionDigits: 1, maximumFractionDigits: 1 })} GB`);
export const formatDecimalString = (raw: string | null | undefined, maxDecimals = 4): string => {
  if (!raw) return "—";
  const n = Number(raw.replaceAll(",", ""));
  return Number.isFinite(n) ? n.toLocaleString(undefined, { maximumFractionDigits: maxDecimals }) : raw;
};
export const isSafeHttpsUrl = (raw: string | null | undefined): boolean => {
  if (!raw) return false;
  try { return new URL(raw).protocol === "https:"; } catch { return false; }
};
export const memoryDetail = (m: { parts: Array<{ name: string; bytes: number | null }>; total: number | null }) => `${m.parts.map((p) => `${p.name} ${p.bytes === null ? "cannot be read" : formatBytes(p.bytes)}`).join(", ")}; ${m.total === null ? "no total, as a part cannot be read" : `${formatBytes(m.total)} in all`}`;
export const lastCheckText = (c: { passed: boolean; at: string } | null) => {
  if (!c) return "Not yet";
  const d = safeDate(c.at), prefix = c.passed ? "Passed" : "Failed";
  return d ? `${prefix} at ${d.toLocaleTimeString([], { hour: "numeric", minute: "2-digit" })}` : prefix;
};
