import { useEffect, useMemo, useState } from "react";
import { CheckCircle2, Clock, Hourglass, Layers, Loader2, Radio } from "lucide-react";
import { Modal, StatusPill } from "./Controls";
import { PresetChips, SubtlePanel } from "./primitives";
import type { NoteLockState, NotesAndUtxosResponseDto } from "../types/shieldedWallet";
import { formatShieldedUnits, shortShieldedAddress } from "../lib/shieldedWallet";

const LOCK_STATE_META: Record<NoteLockState, { label: string; tone: "green" | "amber" | "neutral"; Icon: typeof CheckCircle2 }> = {
  spendable: { label: "Spendable", tone: "green", Icon: CheckCircle2 },
  poiStandby: { label: "POI standby window", tone: "amber", Icon: Hourglass },
  inFlightBroadcast: { label: "In-flight broadcast", tone: "amber", Icon: Radio },
  unconfirmedBlock: { label: "Unconfirmed block", tone: "neutral", Icon: Clock },
};

const FILTERS = ["all", "spendable", "locked"] as const;
const NOTES_PAGE_SIZE = 50;

export function ShieldedNotesDrawer({
  open, data, loading, onRefresh, onClose,
}: {
  open: boolean; data: NotesAndUtxosResponseDto | null; loading: boolean; onRefresh: () => void; onClose: () => void;
}) {
  const [filter, setFilter] = useState<(typeof FILTERS)[number]>("all");
  const [visibleLimit, setVisibleLimit] = useState(NOTES_PAGE_SIZE);
  useEffect(() => { setVisibleLimit(NOTES_PAGE_SIZE); }, [filter, open]);

  const notes = useMemo(() => data?.notes ?? [], [data]);
  const spendableCount = useMemo(() => notes.filter((n) => n.lockState === "spendable").length, [notes]);
  const visibleNotes = useMemo(() => (
    filter === "spendable" ? notes.filter((n) => n.lockState === "spendable")
      : filter === "locked" ? notes.filter((n) => n.lockState !== "spendable")
      : notes
  ), [notes, filter]);

  return (
    <Modal open={open} variant="drawer" maxWidth="max-w-[460px]" title="UTXOs & Locked Notes"
      titleIcon={<Layers aria-hidden="true" className="h-4 w-4" />}
      subtitle={data?.asOfBlock ? `Shielded notes as of block ${data.asOfBlock.toLocaleString()}` : "Exact spendability and lock status for each shielded note"}
      headerActions={<button type="button" className="cloak-btn-secondary" onClick={onRefresh} disabled={loading}>{loading ? "Refreshing…" : "Refresh"}</button>}
      closeLabel="Close UTXOs drawer" onClose={onClose}>
      <div className="space-y-4">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex items-center gap-3 text-[12px] tabular-nums">
            <span><strong>{spendableCount}</strong> <span className="text-sec">spendable</span></span>
            <span><strong>{notes.length - spendableCount}</strong> <span className="text-sec">locked</span></span>
          </div>
          <PresetChips options={FILTERS} selected={filter} format={(k) => k[0].toUpperCase() + k.slice(1)} onSelect={setFilter} />
        </div>

        {loading && !data ? (
          <div role="status" className="flex items-center gap-2 py-8 justify-center text-[13px] text-sec">
            <Loader2 aria-hidden="true" className="h-4 w-4 animate-spin" /><span>Loading shielded notes…</span>
          </div>
        ) : data?.status === "unavailable" ? (
          <SubtlePanel className="p-4 space-y-1.5 text-[12.5px]">
            <p className="font-semibold">Note breakdown unavailable on this engine build</p>
            <p className="text-sec">{data.reason ?? "Update the wallet engine to inspect per-note POI standby windows and note details."}</p>
          </SubtlePanel>
        ) : visibleNotes.length === 0 ? (
          <SubtlePanel className="p-4 text-[12.5px] text-sec">
            {notes.length === 0 ? "No shielded notes recorded on this network yet. Shield funds or sync to populate notes." : "No notes match this filter."}
          </SubtlePanel>
        ) : (
          <div className="space-y-2.5">
            <ul className="space-y-2.5">
              {visibleNotes.slice(0, visibleLimit).map((note) => {
                const meta = LOCK_STATE_META[note.lockState] ?? LOCK_STATE_META.unconfirmedBlock;
                const Icon = meta.Icon;
                return (
                  <li key={note.id} className="cloak-subtle p-3.5 space-y-2">
                    <div className="flex items-center justify-between gap-2">
                      <span className="text-[14px] font-semibold tabular-nums">{formatShieldedUnits(note.amountUnits, note.decimals, note.symbol)}</span>
                      <StatusPill tone={meta.tone} icon={<Icon aria-hidden="true" className="h-3 w-3" />}>{meta.label}</StatusPill>
                    </div>
                    <p className="text-[12px] leading-relaxed text-sec">{note.lockReason}</p>
                    <div className="flex flex-wrap items-center gap-x-3 gap-y-1 pt-1 text-[11px] font-mono-cloak tabular-nums border-t border-hairline text-muted">
                      {note.commitmentShort && <span>Note {note.commitmentShort}</span>}
                      {note.blockNumber !== null && <span>Block {note.blockNumber.toLocaleString()}</span>}
                      {note.unlocksAt && Number.isFinite(Date.parse(note.unlocksAt)) && <span>Unlocks {new Date(note.unlocksAt).toLocaleTimeString()}</span>}
                      {note.txHash && <span>Tx {shortShieldedAddress(note.txHash)}</span>}
                    </div>
                  </li>
                );
              })}
            </ul>
            {visibleNotes.length > visibleLimit && (
              <div className="flex justify-center pt-1">
                <button type="button" className="cloak-btn-secondary" onClick={() => setVisibleLimit((prev) => prev + NOTES_PAGE_SIZE)}>
                  Load 50 more ({visibleNotes.length - visibleLimit} remaining)
                </button>
              </div>
            )}
          </div>
        )}
      </div>
    </Modal>
  );
}
