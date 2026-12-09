import { useEffect, useState } from "react";
import { RefreshCw } from "lucide-react";
import { formatRelativeTime, type UnifiedActivityEntryDto } from "../types/cloak";
import { useAsyncAction } from "../lib/hooks";
import { cloakIpc } from "../lib/ipc";
import { SegmentedControl, StatusPill } from "./Controls";
import { SectionCard, ShowMoreFooter } from "./primitives";

type SourceFilter = "all" | "door" | "permission" | "spend";
const statusTone = (s: string): "amber" | "red" | null => ["blocked", "hard_blocked", "denied", "timed_out"].includes(s.toLowerCase()) ? "red" : ["scrubbed", "unresolved", "revoked"].includes(s.toLowerCase()) ? "amber" : null;

export function UnifiedActivityPanel() {
  const [filter, setFilter] = useState<SourceFilter>("all"), [entries, setEntries] = useState<UnifiedActivityEntryDto[]>([]), [visibleLimit, setVisibleLimit] = useState(50);
  const load = useAsyncAction(async (src: SourceFilter) => { setEntries(await cloakIpc.listUnifiedActivity(src)); setVisibleLimit(50); });
  useEffect(() => { void load.run(filter); }, [filter, load.run]);

  return (
    <SectionCard headingId="unified-activity-heading" title="Activity" subtitle="Requests from connected apps, permission decisions, and cloud spend receipts. Prompts and secrets are not stored." className="p-5 space-y-4"
      actions={<>
        <SegmentedControl ariaLabel="Filter unified activity source" value={filter} onChange={setFilter} options={[{ value: "all", label: "All" }, { value: "door", label: "Apps" }, { value: "permission", label: "Permissions" }, { value: "spend", label: "Spend" }]} />
        <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1" disabled={load.busy} onClick={() => void load.run(filter)}><RefreshCw aria-hidden="true" className={`h-3.5 w-3.5 ${load.busy ? "animate-spin" : ""}`} />Refresh</button>
      </>}>
      {!entries.length ? <p className="py-6 text-center text-[12.5px] text-muted">No activity recorded in this category yet.</p> : (
        <>
          <ul className="divide-y divide-hairline rounded-[8px] border border-hairline">{entries.slice(0, visibleLimit).map((entry) => { const tone = statusTone(entry.status), label = entry.status.replaceAll("_", " "); return (
            <li key={entry.id} className="flex flex-wrap items-start justify-between gap-2 px-3.5 py-2.5">
              <div className="min-w-0 flex-1 space-y-0.5">
                <div className="flex flex-wrap items-center gap-2"><span className="min-w-0 text-[13px] font-medium [overflow-wrap:anywhere]">{entry.actor}</span><span className="text-[11px] capitalize text-muted">{entry.source === "door" ? "apps" : entry.source}</span>{tone ? <StatusPill tone={tone}>{label}</StatusPill> : <span className="text-[11.5px] text-sec">{label}</span>}{entry.costText && <span className="font-mono-cloak text-[11.5px] tabular-nums text-sec">{entry.costText}</span>}</div>
                <p className="text-[12.5px] [overflow-wrap:anywhere]">{entry.title}</p>
                <p className="text-[11.5px] [overflow-wrap:anywhere] text-sec">{entry.detail}</p>
              </div>
              <span className="shrink-0 text-[11px] tabular-nums text-muted">{formatRelativeTime(entry.timestamp)}</span>
            </li>
          ); })}</ul>
          <ShowMoreFooter shown={visibleLimit} total={entries.length} onMore={() => setVisibleLimit((n) => n + 50)} />
        </>
      )}
    </SectionCard>
  );
}
