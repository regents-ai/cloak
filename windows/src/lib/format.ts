export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return "0 B";
  if (bytes < 1024) return `${Math.round(bytes)} B`;
  if (bytes < 1024 ** 2) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 ** 3) return `${(bytes / 1024 ** 2).toFixed(bytes >= 10 * 1024 ** 2 ? 1 : 2)} MB`;
  return `${(bytes / 1024 ** 3).toFixed(2)} GB`;
}
export function errText(err: unknown): string {
  if (err instanceof Error) return err.message;
  if (typeof err === "string") return err;
  if (err && typeof err === "object" && "message" in err && typeof (err as { message: unknown }).message === "string") return (err as { message: string }).message;
  return String(err);
}
export const shortMiddle = (text: string, head = 10, tail = 8) => (text.length <= head + tail + 3 ? text : `${text.slice(0, head)}…${text.slice(-tail)}`);
export function formatCountdown(seconds: number): string {
  const s = Math.max(0, Math.floor(seconds)), m = Math.floor(s / 60);
  return m > 0 ? `${m}m ${String(s % 60).padStart(2, "0")}s` : `${s}s`;
}
export function formatTime(iso: string): string {
  const d = new Date(iso);
  return Number.isNaN(d.getTime()) ? iso : d.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", second: "2-digit" });
}
