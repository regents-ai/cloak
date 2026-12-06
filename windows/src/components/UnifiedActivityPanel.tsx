import { useCallback, useEffect, useState } from "react";
import { Activity, RefreshCw } from "lucide-react";
import {
  formatRelativeTime,
  type UnifiedActivityEntryDto,
} from "../types/cloak";
import { parityIpc } from "../lib/parityIpc";
import { SegmentedControl, StatusPill } from "./Controls";

type SourceFilter = "all" | "door" | "permission" | "spend";

function statusTone(status: string): "green" | "amber" | "red" | "blue" | "neutral" {
  const s = status.toLowerCase();
  if (s === "blocked" || s === "hard_blocked" || s === "denied" || s === "timed_out") return "red";
  if (s === "scrubbed" || s === "unresolved" || s === "revoked") return "amber";
  if (s === "allowed" || s === "settled") return "green";
  return "neutral";
}

export function UnifiedActivityPanel() {
  const [filter, setFilter] = useState<SourceFilter>("all");
  const [entries, setEntries] = useState<UnifiedActivityEntryDto[]>([]);
  const [loading, setLoading] = useState(false);

  const load = useCallback(async () => {
    setLoading(true);
    try {
      setEntries(await parityIpc.listUnifiedActivity(filter));
    } finally {
      setLoading(false);
    }
  }, [filter]);

  useEffect(() => {
    void load();
  }, [load]);

  return (
    <section aria-labelledby="unified-activity-heading" className="cloak-card p-5 space-y-4">
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div>
          <div className="flex items-center gap-2">
            <Activity aria-hidden="true" className="h-4 w-4" style={{ color: "var(--status-blue)" }} />
            <h2 id="unified-activity-heading" className="text-[15px] font-semibold">
              Unified Activity
            </h2>
          </div>
          <p className="mt-0.5 text-[12px]" style={{ color: "var(--text-secondary)" }}>
            Chronological log across CloakDoor requests, Personal Permission Center decisions, and cloud spend receipts. Prompts and secrets are never stored.
          </p>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <SegmentedControl
            ariaLabel="Filter unified activity source"
            value={filter}
            options={[
              { value: "all", label: "All" },
              { value: "door", label: "Door" },
              { value: "permission", label: "Permissions" },
              { value: "spend", label: "Spend" },
            ]}
            onChange={setFilter}
          />
          <button
            type="button"
            className="cloak-btn-secondary inline-flex items-center gap-1"
            disabled={loading}
            onClick={() => void load()}
          >
            <RefreshCw aria-hidden="true" className={`h-3.5 w-3.5 ${loading ? "animate-spin" : ""}`} />
            Refresh
          </button>
        </div>
      </div>

      {entries.length === 0 ? (
        <p className="py-6 text-center text-[12.5px]" style={{ color: "var(--text-muted)" }}>
          No activity recorded in this category yet.
        </p>
      ) : (
        <ul className="space-y-2">
          {entries.map((entry) => (
            <li
              key={entry.id}
              className="flex flex-wrap items-start justify-between gap-2 rounded-[9px] p-3"
              style={{ background: "var(--bg-card-subtle)", border: "1px solid var(--border-hairline)" }}
            >
              <div className="min-w-0 flex-1 space-y-0.5">
                <div className="flex flex-wrap items-center gap-1.5">
                  <StatusPill tone="blue">{entry.source}</StatusPill>
                  <span className="text-[13px] font-semibold">{entry.actor}</span>
                  <StatusPill tone={statusTone(entry.status)}>
                    {entry.status.replaceAll("_", " ")}
                  </StatusPill>
                  {entry.costText && (
                    <span className="font-mono-cloak text-[11.5px]" style={{ color: "var(--text-secondary)" }}>
                      {entry.costText}
                    </span>
                  )}
                </div>
                <p className="text-[12.5px] font-medium break-words">{entry.title}</p>
                <p className="text-[11.5px] break-words" style={{ color: "var(--text-secondary)" }}>
                  {entry.detail}
                </p>
              </div>
              <span className="shrink-0 text-[11px] tabular-nums" style={{ color: "var(--text-muted)" }}>
                {formatRelativeTime(entry.timestamp)}
              </span>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}
