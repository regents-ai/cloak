import { useCallback, useEffect, useState } from "react";
import { cloakIpc, plural } from "../lib/ipc";
import { formatBytes, formatInt, formatTime } from "../lib/format";
import { useTauriEvent } from "../lib/hooks";
import { CopySnippet, MonospaceLogCard } from "./Controls";
import { CopyButton } from "./primitives";
import type { CoverEntry } from "../types/cloak";

const coverLine = (e: CoverEntry) => `${formatTime(e.timestamp)}  ${e.status === undefined ? `error (${e.error ?? "unreachable"})` : `${e.status} · ${formatBytes(e.bytes)}`} · ${formatInt(e.durationMs)} ms  ${e.url}`;
const quotedWin = (w: string) => (/^[\p{L}\p{N}_\-./:\\=]+$/u.test(w) ? w : `'${w.replace(/['‘’‚‛]/g, "$&$&")}'`);
const quotedPosix = (w: string) => (/^[\p{L}\p{N}_\-./:=+]+$/u.test(w) ? w : `'${w.replace(/'/g, "'\\''")}'`);
const formatStartedCmd = (c: string[]) => (c[0]?.includes("\\") || /^[A-Za-z]:/.test(c[0] ?? "") ? `& ${c.map(quotedWin).join(" ")}` : c.map(quotedPosix).join(" "));

export function CoverLog({ onAnnounce }: { onAnnounce: (msg: string) => void }) {
  const [entries, setEntries] = useState<CoverEntry[] | null>(null);
  const read = useCallback(() => { void cloakIpc.getCoverLog().then(setEntries, () => {}); }, []);
  useEffect(read, [read]);
  useTauriEvent(cloakIpc.onCoverLogChanged, read);
  const list = entries ?? [], lastHour = list.filter((e) => Date.parse(e.timestamp) >= Date.now() - 3_600_000).length;
  const text = entries === null ? null : list.map(coverLine).join("\n");
  const clear = (w: "lastHour" | "all") => void cloakIpc.clearCoverLog(w).then(setEntries, (e) => onAnnounce(String(e)));
  return (
    <MonospaceLogCard headingId="cover-log-heading" title="Cover Traffic" ariaLabel="Cover log" text={text} emptyText="Nothing logged yet."
      subtitle="Random public pages fetched over Tor, about three a minute. Never your chats, keys or personal details."
      footer={<div className="flex flex-wrap items-center justify-between gap-2">
        <p className="text-[12px] tabular-nums text-sec">{list.length === 0 ? "0 entries" : `${plural(list.length, "entry", "entries")} · ${formatInt(lastHour)} in last hour`}</p>
        <div className="flex flex-wrap items-center gap-2">
          <button type="button" className="cloak-btn-secondary" disabled={lastHour === 0} onClick={() => clear("lastHour")}>Clear Last Hour</button>
          <button type="button" className="cloak-btn-danger" disabled={list.length === 0} onClick={() => clear("all")}>Clear All</button>
          {text && <CopyButton value={text} onAnnounce={onAnnounce} announceMsg="Copied cover log" />}
        </div>
      </div>} />
  );
}

export function StartedCommands({ onAnnounce }: { onAnnounce: (msg: string) => void }) {
  const [commands, setCommands] = useState<string[][] | null>(null);
  const read = useCallback(() => { void cloakIpc.startedCommands().then(setCommands, () => {}); }, []);
  useEffect(read, [read]);
  useTauriEvent(cloakIpc.onTorChanged, read);
  const text = (commands ?? []).map(formatStartedCmd).join("\n");
  return (
    <section aria-labelledby="commands-heading" className="cloak-card">
      <h2 id="commands-heading" className="px-4 pt-4 text-[14px] font-semibold">Commands</h2>
      <div className="min-h-[158px] px-4 pb-4 pt-3">{commands !== null && (text ? <CopySnippet value={text} label="commands" multiline onCopied={onAnnounce} /> : <p className="text-[12.5px] text-sec">Nothing has started yet.</p>)}</div>
    </section>
  );
}

export function SessionLog({ onAnnounce }: { onAnnounce: (msg: string) => void }) {
  const [lines, setLines] = useState<string[] | "failed" | null>(null);
  const read = useCallback(() => { void cloakIpc.readSessionLog().then(setLines, () => setLines("failed")); }, []);
  useEffect(read, [read]);
  const text = Array.isArray(lines) ? lines.join("\n") : "";
  return (
    <MonospaceLogCard headingId="session-log-heading" title="Log" ariaLabel="Log" heightClass="h-[180px]"
      text={lines === null ? null : lines === "failed" ? "Cloak couldn't read its log." : text} emptyText="Nothing logged yet."
      headerActions={<><button type="button" className="cloak-btn-secondary" onClick={read}>Refresh</button>{text && <CopyButton value={text} onAnnounce={onAnnounce} announceMsg="Copied log" />}</>} />
  );
}
