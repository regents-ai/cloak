import { useCallback, useEffect, useState } from "react";
import { cloakIpc } from "../lib/ipc";
import { formatBytes, formatTime } from "../lib/format";
import { useCopyText, useTauriEvent } from "../lib/hooks";
import { MonospaceLogCard } from "./Controls";
import type { CoverEntry } from "../types/cloak";

function line(entry: CoverEntry): string {
  const outcome = entry.status === undefined
    ? `error (${entry.error ?? "unreachable"}) · ${entry.durationMs} ms`
    : `${entry.status} · ${formatBytes(entry.bytes)} · ${entry.durationMs} ms`;
  return `${formatTime(entry.timestamp)}  ${outcome}  ${entry.url}`;
}

export default function CoverLog({ onAnnounce }: { onAnnounce: (msg: string) => void }) {
  const [entries, setEntries] = useState<CoverEntry[] | null>(null);
  const { copy } = useCopyText(onAnnounce);
  const read = useCallback(() => { void cloakIpc.getCoverLog().then(setEntries, () => {}); }, []);
  useEffect(() => { read(); }, [read]);
  useTauriEvent(cloakIpc.onCoverLogChanged, read);

  const list = entries ?? [];
  const lastHour = list.filter((e) => Date.parse(e.timestamp) >= Date.now() - 3_600_000).length;
  const text = entries === null ? null : list.map(line).join("\n");
  const clear = (which: "lastHour" | "all") => void cloakIpc.clearCoverLog(which).then(setEntries, (e) => onAnnounce(String(e)));

  return (
    <MonospaceLogCard
      headingId="cover-log-heading" title="Cover Traffic" ariaLabel="Cover log" text={text} emptyText="Nothing logged yet."
      subtitle="Random public pages fetched over Tor, about three a minute. Never your chats, keys or personal details."
      footer={
        <div className="flex flex-wrap items-center justify-between gap-2">
          <p className="text-[12px] tabular-nums text-sec">
            {list.length === 0 ? "0 entries" : `${list.length} ${list.length === 1 ? "entry" : "entries"} · ${lastHour} in last hour`}
          </p>
          <div className="flex flex-wrap items-center gap-2">
            <button type="button" className="cloak-btn-secondary" disabled={lastHour === 0} onClick={() => clear("lastHour")}>Clear Last Hour</button>
            <button type="button" className="cloak-btn-danger" disabled={list.length === 0} onClick={() => clear("all")}>Clear All</button>
            <button type="button" className="cloak-btn-secondary" disabled={!text} onClick={() => void copy(text ?? "", "cover log")}>Copy</button>
          </div>
        </div>
      }
    />
  );
}
