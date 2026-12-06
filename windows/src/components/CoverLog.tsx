import { useEffect, useRef, useState } from "react";
import { cloakIpc } from "../lib/ipc";
import type { CoverEntry } from "../types/cloak";

/** One fetch as a line: when, how it went, and the page (`CoverEntry.formattedLine`). */
function line(entry: CoverEntry): string {
  const time = new Date(entry.timestamp).toLocaleTimeString([], {
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
  });
  const size = entry.bytes >= 1024 ? `${(entry.bytes / 1024).toFixed(1)} KB` : `${entry.bytes} B`;
  const outcome =
    entry.status === undefined
      ? `error (${entry.error ?? "unreachable"}) · ${entry.durationMs} ms`
      : `${entry.status} · ${size} · ${entry.durationMs} ms`;
  return `${time}  ${outcome}  ${entry.url}`;
}

/** The cover fetches this PC made, with Clear and Copy (`SettingsView.swift:3549`). */
export default function CoverLog({ onAnnounce }: { onAnnounce: (msg: string) => void }) {
  const [entries, setEntries] = useState<CoverEntry[] | null>(null);
  const box = useRef<HTMLPreElement>(null);

  useEffect(() => {
    let current = true;
    const read = () =>
      cloakIpc.getCoverLog().then(
        (next) => {
          if (current) setEntries(next);
        },
        () => {},
      );
    void read();
    const stop = cloakIpc.onCoverLogChanged(read);
    return () => {
      current = false;
      void stop.then((unlisten) => unlisten());
    };
  }, []);

  // The newest fetch stays in view, as on the Mac.
  useEffect(() => {
    if (box.current) box.current.scrollTop = box.current.scrollHeight;
  }, [entries]);

  const list = entries ?? [];
  const cutoff = Date.now() - 3_600_000;
  const lastHour = list.filter((entry) => Date.parse(entry.timestamp) >= cutoff).length;
  const text = list.map(line).join("\n");

  const clear = async (which: "lastHour" | "all") => {
    try {
      setEntries(await cloakIpc.clearCoverLog(which));
    } catch (err) {
      onAnnounce(String(err));
    }
  };

  const copy = async () => {
    try {
      await navigator.clipboard.writeText(text);
      onAnnounce("Copied cover log");
    } catch {
      onAnnounce("Select text to copy manually");
    }
  };

  return (
    <section aria-labelledby="cover-log-heading" className="cloak-card">
      <div className="space-y-3 p-4">
        <div>
          <h2 id="cover-log-heading" className="text-[14px] font-semibold">
            Cover Traffic
          </h2>
          <p className="mt-1 text-[12.5px]" style={{ color: "var(--text-secondary)" }}>
            Random public pages fetched over Tor, about three a minute. Never your chats, keys or personal details.
          </p>
        </div>
        <pre
          ref={box}
          tabIndex={0}
          aria-label="Cover log"
          className="font-mono-cloak h-[140px] overflow-auto rounded-[8px] p-2.5 text-[11.5px] leading-[1.5]"
          style={{
            background: "var(--bg-input)",
            border: "1px solid var(--border-hairline)",
            color: text ? "var(--text-primary)" : "var(--text-secondary)",
          }}
        >
          {entries === null ? "" : text || "Nothing logged yet."}
        </pre>
        <div className="flex flex-wrap items-center justify-between gap-2">
          <p className="text-[12px] tabular-nums" style={{ color: "var(--text-secondary)" }}>
            {list.length === 0
              ? "0 entries"
              : `${list.length} ${list.length === 1 ? "entry" : "entries"} · ${lastHour} in last hour`}
          </p>
          <div className="flex flex-wrap items-center gap-2">
            <button
              type="button"
              className="cloak-btn-secondary"
              disabled={lastHour === 0}
              onClick={() => void clear("lastHour")}
            >
              Clear Last Hour
            </button>
            <button
              type="button"
              className="cloak-btn-danger"
              disabled={list.length === 0}
              onClick={() => void clear("all")}
            >
              Clear All
            </button>
            <button type="button" className="cloak-btn-secondary" disabled={!text} onClick={() => void copy()}>
              Copy
            </button>
          </div>
        </div>
      </div>
    </section>
  );
}
