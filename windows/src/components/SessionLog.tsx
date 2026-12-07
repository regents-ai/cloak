import { useCallback, useEffect, useState } from "react";
import { cloakIpc } from "../lib/ipc";
import { useCopyText } from "../lib/hooks";
import { MonospaceLogCard } from "./Controls";

export default function SessionLog({ onAnnounce }: { onAnnounce: (msg: string) => void }) {
  const [lines, setLines] = useState<string[] | "failed" | null>(null);
  const { copy } = useCopyText(onAnnounce);
  const read = useCallback(() => { void cloakIpc.readSessionLog().then(setLines, () => setLines("failed")); }, []);
  useEffect(() => { read(); }, [read]);
  const text = Array.isArray(lines) ? lines.join("\n") : "";

  return (
    <MonospaceLogCard
      headingId="session-log-heading" title="Log" ariaLabel="Log" heightClass="h-[180px]"
      text={lines === null ? null : lines === "failed" ? "Cloak couldn't read its log." : text}
      emptyText="Nothing logged yet."
      headerActions={
        <>
          <button type="button" className="cloak-btn-secondary" onClick={read}>Refresh</button>
          <button type="button" className="cloak-btn-secondary" disabled={!text} onClick={() => void copy(text, "log")}>Copy</button>
        </>
      }
    />
  );
}
