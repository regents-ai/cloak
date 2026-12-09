import { useEffect, useMemo, useState } from "react";
import { CheckCircle2, Clock, Hourglass, Layers, Loader2, Radio } from "lucide-react";
import { Modal, StatusPill } from "./Controls";
import { PresetChips, SubtlePanel } from "./primitives";
import type { NoteLockState, NotesAndUtxosResponseDto } from "../types/shieldedWallet";
import { formatShieldedUnits, shortShieldedAddress } from "../lib/shieldedWallet";

const LOCK_META: Record<NoteLockState, { label: string; tone: "green" | "amber" | "neutral"; Icon: typeof CheckCircle2 }> = {
  spendable: { label: "Spendable", tone: "green", Icon: CheckCircle2 }, poiStandby: { label: "POI standby window", tone: "amber", Icon: Hourglass },
  inFlightBroadcast: { label: "In-flight broadcast", tone: "amber", Icon: Radio }, unconfirmedBlock: { label: "Unconfirmed block", tone: "neutral", Icon: Clock },
};
const FILTERS = ["all", "spendable", "locked"] as const, PAGE = 50;

export function ShieldedNotesDrawer({ open, data, loading, onRefresh, onClose }: { open: boolean; data: NotesAndUtxosResponseDto | null; loading: boolean; onRefresh: () => void; onClose: () => void }) {
  const [filter, setFilter] = useState<(typeof FILTERS)[number]>("all"), [limit, setLimit] = useState(PAGE);
  useEffect(() => { setLimit(PAGE); }, [filter, open]);
  const notes = data?.notes ?? [], spendable = useMemo(() => notes.filter((n) => n.lockState === "spendable").length, [notes]);
  const visible = useMemo(() => (filter === "all" ? notes : notes.filter((n) => (filter === "spendable") === (n.lockState === "spendable"))), [notes, filter]);

  return (
    <Modal open={open} variant="drawer" maxWidth="max-w-[460px]" title="UTXOs & Locked Notes" titleIcon={<Layers aria-hidden="true" className="h-4 w-4" />}
      subtitle={data?.asOfBlock ? `Shielded notes as of block ${data.asOfBlock.toLocaleString()}` : "Exact spendability and lock status for each shielded note"}
      headerActions={<button type="button" className="cloak-btn-secondary" onClick={onRefresh} disabled={loading}>{loading ? "Refreshing…" : "Refresh"}</button>}
      closeLabel="Close UTXOs drawer" onClose={onClose}>
      <div className="space-y-4">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex items-center gap-3 text-[12px] tabular-nums"><span><strong>{spendable}</strong> <span className="text-sec">spendable</span></span><span><strong>{notes.length - spendable}</strong> <span className="text-sec">locked</span></span></div>
          <PresetChips options={FILTERS} selected={filter} format={(k) => k[0].toUpperCase() + k.slice(1)} onSelect={setFilter} />
        </div>
        {loading && !data ? <div role="status" className="flex items-center gap-2 py-8 justify-center text-[13px] text-sec"><Loader2 aria-hidden="true" className="h-4 w-4 animate-spin" /><span>Loading shielded notes…</span></div>
          : data?.status === "unavailable" ? <SubtlePanel className="p-4 space-y-1.5 text-[12.5px]"><p className="font-semibold">Note breakdown unavailable on this engine build</p><p className="text-sec">{data.reason ?? "Update the wallet engine to inspect per-note POI standby windows and note details."}</p></SubtlePanel>
          : !visible.length ? <SubtlePanel className="p-4 text-[12.5px] text-sec">{!notes.length ? "No shielded notes recorded on this network yet. Shield funds or sync to populate notes." : "No notes match this filter."}</SubtlePanel> : (
            <div className="space-y-2.5">
              <ul className="space-y-2.5">
                {visible.slice(0, limit).map((n) => {
                  const { label, tone, Icon } = LOCK_META[n.lockState] ?? LOCK_META.unconfirmedBlock;
                  return (
                    <li key={n.id} className="cloak-subtle p-3.5 space-y-2">
                      <div className="flex items-center justify-between gap-2"><span className="text-[14px] font-semibold tabular-nums">{formatShieldedUnits(n.amountUnits, n.decimals, n.symbol)}</span><StatusPill tone={tone} icon={<Icon aria-hidden="true" className="h-3 w-3" />}>{label}</StatusPill></div>
                      <p className="text-[12px] leading-relaxed text-sec">{n.lockReason}</p>
                      <div className="flex flex-wrap items-center gap-x-3 gap-y-1 pt-1 text-[11px] font-mono-cloak tabular-nums border-t border-hairline text-muted">
                        {n.commitmentShort && <span>Note {n.commitmentShort}</span>}{n.blockNumber !== null && <span>Block {n.blockNumber.toLocaleString()}</span>}
                        {n.unlocksAt && Number.isFinite(Date.parse(n.unlocksAt)) && <span>Unlocks {new Date(n.unlocksAt).toLocaleTimeString()}</span>}{n.txHash && <span>Tx {shortShieldedAddress(n.txHash)}</span>}
                      </div>
                    </li>
                  );
                })}
              </ul>
              {visible.length > limit && <div className="flex justify-center pt-1"><button type="button" className="cloak-btn-secondary" onClick={() => setLimit((p) => p + PAGE)}>Load 50 more ({visible.length - limit} remaining)</button></div>}
            </div>
          )}
      </div>
    </Modal>
  );
}
