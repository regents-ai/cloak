import { useEffect, useState } from "react";
import { Download, FolderOpen } from "lucide-react";
import type { LocalMemorySnapshotDto } from "../types/cloak";
import { cloakIpc } from "../lib/ipc";
import { errText } from "../lib/format";
import { useAsyncAction } from "../lib/hooks";
import { Modal } from "./Controls";
import { ConfirmActionBar, FormRow } from "./primitives";

export function LocalMemoryModal({ open, onAnnounce, onClose }: { open: boolean; onAnnounce: (msg: string) => void; onClose: () => void }) {
  const [snap, setSnap] = useState<LocalMemorySnapshotDto | null>(null);
  const [userMd, setUserMd] = useState("");
  const [memoryMd, setMemoryMd] = useState("");

  const applySnap = (next: LocalMemorySnapshotDto) => { setSnap(next); setUserMd(next.userMd); setMemoryMd(next.memoryMd); };
  const act = useAsyncAction(async (fn: () => Promise<void>) => fn());

  useEffect(() => {
    if (!open) return;
    let active = true;
    act.clearError();
    void cloakIpc.readLocalMemory()
      .then((res) => { if (active) applySnap(res); })
      .catch((err) => { if (active) act.setError(errText(err)); });
    return () => { active = false; };
  }, [open]);

  const userLimit = snap?.userLimit ?? 1375;
  const memoryLimit = snap?.memoryLimit ?? 2200;

  return (
    <Modal open={open} title="Local Memory" subtitle="Shared only with Local AI on this PC. Never sent to cloud providers." onClose={onClose} maxWidth="max-w-2xl">
      <form className="space-y-4 pt-3" onSubmit={(e) => {
        e.preventDefault();
        void act.run(async () => {
          applySnap(await cloakIpc.saveLocalMemory(userMd.slice(0, userLimit), memoryMd.slice(0, memoryLimit)));
          onAnnounce("Saved local AI memory");
          onClose();
        });
      }}>
        <FormRow label="About you (USER.md)" htmlFor="local-user-md"
          actions={<span className="tabular-nums text-[11px] text-muted">{userMd.length} / {userLimit}</span>}>
          <textarea id="local-user-md" rows={4} maxLength={userLimit} value={userMd}
            onChange={(e) => setUserMd(e.target.value.slice(0, userLimit))}
            placeholder="Role, preferences, or tone for Local AI" className="cloak-input w-full resize-none" />
        </FormRow>
        <FormRow label="Ongoing notes (MEMORY.md)" htmlFor="local-memory-md"
          actions={<span className="tabular-nums text-[11px] text-muted">{memoryMd.length} / {memoryLimit}</span>}>
          <textarea id="local-memory-md" rows={6} maxLength={memoryLimit} value={memoryMd}
            onChange={(e) => setMemoryMd(e.target.value.slice(0, memoryLimit))}
            placeholder="Project facts or reminders kept strictly on this PC" className="cloak-input w-full resize-none" />
        </FormRow>
        {act.error && <p role="alert" className="text-[12px] text-err">{act.error}</p>}
        <ConfirmActionBar confirmLabel="Save" busyLabel="Saving…" busy={act.busy} submitType="submit" onCancel={onClose}
          left={
            <>
              <button type="button" disabled={act.busy} onClick={() => void cloakIpc.openLocalMemoryFolder().catch((e) => act.setError(errText(e)))}
                className="cloak-btn-secondary inline-flex items-center gap-1.5">
                <FolderOpen aria-hidden="true" className="h-3.5 w-3.5" />Open Folder
              </button>
              {snap?.hasHermesMemories && (
                <button type="button" disabled={act.busy} className="cloak-btn-secondary inline-flex items-center gap-1.5"
                  onClick={() => void act.run(async () => { applySnap(await cloakIpc.importHermesMemory()); onAnnounce("Imported ~/.hermes memories"); })}>
                  <Download aria-hidden="true" className="h-3.5 w-3.5" />Import from ~/.hermes
                </button>
              )}
            </>
          } />
      </form>
    </Modal>
  );
}
