import { useEffect, useId, useMemo, useRef, useState } from "react";
import { CheckCircle2, Clock, Hourglass, Layers, Loader2, Radio, X } from "lucide-react";
import { StatusPill } from "./Controls";
import { SubtlePanel } from "./primitives";
import type { NoteLockState, NotesAndUtxosResponseDto, ShieldedNoteDto } from "../types/shieldedWallet";
import { formatShieldedUnits, shortShieldedAddress } from "../lib/shieldedWallet";

const LOCK_STATE_META: Record<NoteLockState, { label: string; tone: "green" | "amber" | "neutral"; Icon: typeof CheckCircle2 }> = {
  spendable: { label: "Spendable", tone: "green", Icon: CheckCircle2 },
  poiStandby: { label: "POI standby window", tone: "amber", Icon: Hourglass },
  inFlightBroadcast: { label: "In-flight broadcast", tone: "amber", Icon: Radio },
  unconfirmedBlock: { label: "Unconfirmed block", tone: "neutral", Icon: Clock },
};

const NOTES_PAGE_SIZE = 50;

export function ShieldedNotesDrawer({
  open, data, loading, onRefresh, onClose,
}: {
  open: boolean; data: NotesAndUtxosResponseDto | null; loading: boolean; onRefresh: () => void; onClose: () => void;
}) {
  const titleId = useId();
  const dialogRef = useRef<HTMLDialogElement | null>(null);
  const [filter, setFilter] = useState<"all" | "spendable" | "locked">("all");
  const [visibleLimit, setVisibleLimit] = useState(NOTES_PAGE_SIZE);

  useEffect(() => { setVisibleLimit(NOTES_PAGE_SIZE); }, [filter, open]);

  useEffect(() => {
    const dialog = dialogRef.current;
    if (!open || !dialog) return;
    const opener = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    if (!dialog.open) dialog.showModal();
    dialog.focus();
    return () => opener?.focus();
  }, [open]);

  const notes = useMemo(() => data?.notes ?? [], [data]);
  const spendableCount = useMemo(() => notes.filter((n) => n.lockState === "spendable").length, [notes]);
  const lockedCount = notes.length - spendableCount;
  const visibleNotes = useMemo(() => (
    filter === "spendable" ? notes.filter((n) => n.lockState === "spendable")
    : filter === "locked" ? notes.filter((n) => n.lockState !== "spendable")
    : notes
  ), [notes, filter]);

  if (!open) return null;

  return (
    <dialog
      ref={dialogRef} aria-modal="true" aria-labelledby={titleId} tabIndex={-1}
      onCancel={(e) => { e.preventDefault(); onClose(); }} onClose={onClose}
      onMouseDown={(e) => {
        const b = e.currentTarget.getBoundingClientRect();
        if (e.clientX < b.left || e.clientX > b.right || e.clientY < b.top || e.clientY > b.bottom) onClose();
      }}
      className="cloak-drawer ml-auto mr-0 my-0 h-screen max-h-screen w-full max-w-[460px] overflow-hidden p-0 bg-card text-ink border-l border-strong shadow-[var(--shadow-float)] backdrop:bg-[rgba(10,10,10,0.42)] backdrop:backdrop-blur-[2px]"
    >
      <div className="flex h-full flex-col">
        <header className="flex items-start justify-between gap-3 px-5 py-4 border-b border-hairline">
          <div className="min-w-0">
            <h2 id={titleId} className="flex items-center gap-2 text-[15px] font-semibold tracking-tight">
              <Layers aria-hidden="true" className="h-4 w-4" />
              <span>UTXOs &amp; Locked Notes</span>
            </h2>
            <p className="mt-0.5 text-[12px] text-sec">
              {data?.asOfBlock ? `Shielded notes as of block ${data.asOfBlock.toLocaleString()}` : "Exact spendability and lock status for each shielded note"}
            </p>
          </div>
          <div className="flex items-center gap-1.5">
            <button type="button" className="cloak-btn-secondary" onClick={onRefresh} disabled={loading}>{loading ? "Refreshing…" : "Refresh"}</button>
            <button type="button" onClick={onClose} aria-label="Close UTXOs drawer"
              className="inline-flex h-7 w-7 items-center justify-center rounded-[6px] cursor-pointer text-sec bg-hover">
              <X aria-hidden="true" className="h-4 w-4" />
            </button>
          </div>
        </header>

        <div className="flex-1 overflow-y-auto overscroll-contain px-5 py-4 space-y-4">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex items-center gap-3 text-[12px] tabular-nums">
              <span><strong>{spendableCount}</strong> <span className="text-sec">spendable</span></span>
              <span><strong>{lockedCount}</strong> <span className="text-sec">locked</span></span>
            </div>
            <div className="flex items-center gap-1" role="group" aria-label="Filter notes">
              {(["all", "spendable", "locked"] as const).map((key) => (
                <button key={key} type="button" aria-pressed={filter === key} onClick={() => setFilter(key)}
                  className={`rounded-[5px] px-2.5 py-1 text-[11.5px] font-medium capitalize cursor-pointer transition-colors duration-150 ${
                    filter === key ? "bg-cta text-cta-text" : "bg-hover text-sec"
                  }`}>
                  {key}
                </button>
              ))}
            </div>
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
                {visibleNotes.slice(0, visibleLimit).map((note) => <NoteCard key={note.id} note={note} />)}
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
      </div>
    </dialog>
  );
}

function NoteCard({ note }: { note: ShieldedNoteDto }) {
  const meta = LOCK_STATE_META[note.lockState] ?? LOCK_STATE_META.unconfirmedBlock;
  const Icon = meta.Icon;
  return (
    <li className="cloak-subtle p-3.5 space-y-2">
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
}
