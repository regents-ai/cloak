import { useEffect, useRef, useState } from "react";
import { cloakIpc } from "../lib/ipc";

/** What Cloak's parts reported since it opened, with Refresh and Copy (`SettingsView.swift:3655`). */
export default function SessionLog({ onAnnounce }: { onAnnounce: (msg: string) => void }) {
  // `null` until the first read answers; `"failed"` when the log could not be read.
  const [lines, setLines] = useState<string[] | "failed" | null>(null);
  const box = useRef<HTMLPreElement>(null);
  const shown = useRef(true);

  const read = () =>
    cloakIpc.readSessionLog().then(
      (next) => {
        if (shown.current) setLines(next);
      },
      () => {
        if (shown.current) setLines("failed");
      },
    );

  useEffect(() => {
    shown.current = true;
    void read();
    return () => {
      shown.current = false;
    };
  }, []);

  // The newest line stays in view, as on the Mac.
  useEffect(() => {
    if (box.current) box.current.scrollTop = box.current.scrollHeight;
  }, [lines]);

  const text = Array.isArray(lines) ? lines.join("\n") : "";

  const copy = async () => {
    try {
      await navigator.clipboard.writeText(text);
      onAnnounce("Copied log");
    } catch {
      onAnnounce("Select text to copy manually");
    }
  };

  return (
    <section aria-labelledby="session-log-heading" className="cloak-card">
      <div className="space-y-3 p-4">
        <div className="flex items-center justify-between gap-4">
          <h2 id="session-log-heading" className="text-[14px] font-semibold">
            Log
          </h2>
          <div className="flex items-center gap-2">
            <button type="button" className="cloak-btn-secondary" onClick={() => void read()}>
              Refresh
            </button>
            <button type="button" className="cloak-btn-secondary" disabled={!text} onClick={() => void copy()}>
              Copy
            </button>
          </div>
        </div>
        <pre
          ref={box}
          tabIndex={0}
          aria-label="Log"
          className="font-mono-cloak h-[180px] overflow-auto rounded-[8px] p-2.5 text-[11.5px] leading-[1.5]"
          style={{
            background: "var(--bg-input)",
            border: "1px solid var(--border-hairline)",
            color: text ? "var(--text-primary)" : "var(--text-secondary)",
          }}
        >
          {lines === null ? "" : lines === "failed" ? "Cloak couldn't read its log." : text || "Nothing logged yet."}
        </pre>
      </div>
    </section>
  );
}
