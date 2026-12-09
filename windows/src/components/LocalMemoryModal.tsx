import { useEffect, useState } from "react";
import { Download, FolderOpen } from "lucide-react";
import type { LocalMemorySnapshotDto } from "../types/cloak";
import { cloakIpc } from "../lib/ipc";
import { errText } from "../lib/format";
import { useAsyncAction } from "../lib/hooks";
import { Modal } from "./Controls";
import { ConfirmActionBar, FormRow } from "./primitives";

export function LocalMemoryModal({ open, onAnnounce, onClose }: { open: boolean; onAnnounce: (msg: string) => void; onClose: () => void }) {
  const [snap, setSnap] = useState<LocalMemorySnapshotDto | null>(null), [userMd, setUserMd] = useState(""), [memoryMd, setMemoryMd] = useState("");
  const apply = (next: LocalMemorySnapshotDto) => { setSnap(next); setUserMd(next.userMd); setMemoryMd(next.memoryMd); };
  const act = useAsyncAction(async (fn: () => Promise<void>) => fn());
  useEffect(() => { if (!open) return; act.clearError(); void cloakIpc.readLocalMemory().then(apply, (e) => act.setError(errText(e))); }, [open]);

  const userLimit = snap?.userLimit ?? 1375, memoryLimit = snap?.memoryLimit ?? 2200;
  const fields = [
    ["local-user-md", "About you (USER.md)", 4, userLimit, userMd, setUserMd, "Role, preferences, or tone for Local AI"],
    ["local-memory-md", "Ongoing notes (MEMORY.md)", 6, memoryLimit, memoryMd, setMemoryMd, "Project facts or reminders kept strictly on this PC"],
  ] as const;

  return (
    <Modal open={open} title="Local Memory" subtitle="Shared only with Local AI on this PC. Never sent to cloud providers." onClose={onClose} maxWidth="max-w-2xl">
      <form className="space-y-4 pt-3" onSubmit={(e) => { e.preventDefault(); void act.run(async () => { apply(await cloakIpc.saveLocalMemory(userMd.slice(0, userLimit), memoryMd.slice(0, memoryLimit))); onAnnounce("Saved local AI memory"); onClose(); }); }}>
        {fields.map(([id, label, rows, limit, value, set, ph]) => (
          <FormRow key={id} label={label} htmlFor={id} actions={<span className="tabular-nums text-[11px] text-muted">{value.length} / {limit}</span>}>
            <textarea id={id} rows={rows} maxLength={limit} value={value} onChange={(e) => set(e.target.value.slice(0, limit))} placeholder={ph} className="cloak-input w-full resize-none" />
          </FormRow>
        ))}
        {act.error && <p role="alert" className="text-[12px] text-err">{act.error}</p>}
        <ConfirmActionBar confirmLabel="Save" busyLabel="Saving…" busy={act.busy} submitType="submit" onCancel={onClose}
          left={<>
            <button type="button" disabled={act.busy} onClick={() => void cloakIpc.openLocalMemoryFolder().catch((e) => act.setError(errText(e)))} className="cloak-btn-secondary inline-flex items-center gap-1.5"><FolderOpen aria-hidden="true" className="h-3.5 w-3.5" />Open Folder</button>
            {snap?.hasHermesMemories && <button type="button" disabled={act.busy} className="cloak-btn-secondary inline-flex items-center gap-1.5" onClick={() => void act.run(async () => { apply(await cloakIpc.importHermesMemory()); onAnnounce("Imported ~/.hermes memories"); })}><Download aria-hidden="true" className="h-3.5 w-3.5" />Import from ~/.hermes</button>}
          </>} />
      </form>
    </Modal>
  );
}
