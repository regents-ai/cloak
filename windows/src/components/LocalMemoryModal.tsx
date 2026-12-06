import { useEffect, useState } from "react";
import { Download, FolderOpen } from "lucide-react";
import type { LocalMemorySnapshotDto } from "../types/cloak";
import { cloakIpc } from "../lib/ipc";
import { Modal } from "./Controls";

export function LocalMemoryModal({
  open,
  onAnnounce,
  onClose,
}: {
  open: boolean;
  onAnnounce: (msg: string) => void;
  onClose: () => void;
}) {
  const [snap, setSnap] = useState<LocalMemorySnapshotDto | null>(null);
  const [userMd, setUserMd] = useState("");
  const [memoryMd, setMemoryMd] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!open) return;
    let active = true;
    setError(null);
    void cloakIpc
      .readLocalMemory()
      .then((res) => {
        if (!active) return;
        setSnap(res);
        setUserMd(res.userMd);
        setMemoryMd(res.memoryMd);
      })
      .catch((err) => {
        if (active) setError(String(err));
      });
    return () => {
      active = false;
    };
  }, [open]);

  const userLimit = snap?.userLimit ?? 1375;
  const memoryLimit = snap?.memoryLimit ?? 2200;

  const handleSave = async (e: React.FormEvent) => {
    e.preventDefault();
    setBusy(true);
    setError(null);
    try {
      const next = await cloakIpc.saveLocalMemory(userMd.slice(0, userLimit), memoryMd.slice(0, memoryLimit));
      setSnap(next);
      setUserMd(next.userMd);
      setMemoryMd(next.memoryMd);
      onAnnounce("Saved local AI memory");
      onClose();
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(false);
    }
  };

  const handleImportHermes = async () => {
    setBusy(true);
    setError(null);
    try {
      const next = await cloakIpc.importHermesMemory();
      setSnap(next);
      setUserMd(next.userMd);
      setMemoryMd(next.memoryMd);
      onAnnounce("Imported ~/.hermes memories");
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Modal
      open={open}
      title="Local Memory"
      subtitle="Shared only with Local AI on this PC — never sent to cloud providers."
      onClose={onClose}
      maxWidth="max-w-2xl"
    >
      <form onSubmit={(e) => void handleSave(e)} className="space-y-4 pt-3">
        <div className="space-y-1">
          <div className="flex items-center justify-between gap-2">
            <label htmlFor="local-user-md" className="text-[12.5px] font-medium">
              About you (USER.md)
            </label>
            <span className="tabular-nums text-[11px]" style={{ color: "var(--text-muted)" }}>
              {userMd.length} / {userLimit}
            </span>
          </div>
          <textarea
            id="local-user-md"
            rows={4}
            maxLength={userLimit}
            value={userMd}
            onChange={(e) => setUserMd(e.target.value.slice(0, userLimit))}
            placeholder="Role, preferences, or tone for Local AI"
            className="cloak-input w-full resize-none"
          />
        </div>

        <div className="space-y-1">
          <div className="flex items-center justify-between gap-2">
            <label htmlFor="local-memory-md" className="text-[12.5px] font-medium">
              Ongoing notes (MEMORY.md)
            </label>
            <span className="tabular-nums text-[11px]" style={{ color: "var(--text-muted)" }}>
              {memoryMd.length} / {memoryLimit}
            </span>
          </div>
          <textarea
            id="local-memory-md"
            rows={6}
            maxLength={memoryLimit}
            value={memoryMd}
            onChange={(e) => setMemoryMd(e.target.value.slice(0, memoryLimit))}
            placeholder="Project facts or reminders kept strictly on this PC"
            className="cloak-input w-full resize-none"
          />
        </div>

        {error && (
          <p role="alert" className="text-[12px]" style={{ color: "var(--status-red)" }}>
            {error}
          </p>
        )}

        <div className="flex flex-wrap items-center justify-between gap-2 pt-1">
          <div className="flex flex-wrap items-center gap-2">
            <button
              type="button"
              disabled={busy}
              onClick={() => void cloakIpc.openLocalMemoryFolder().catch((e) => setError(String(e)))}
              className="cloak-btn-secondary inline-flex items-center gap-1.5"
            >
              <FolderOpen aria-hidden="true" className="h-3.5 w-3.5" />
              Open Folder
            </button>
            {snap?.hasHermesMemories && (
              <button
                type="button"
                disabled={busy}
                onClick={() => void handleImportHermes()}
                className="cloak-btn-secondary inline-flex items-center gap-1.5"
              >
                <Download aria-hidden="true" className="h-3.5 w-3.5" />
                Import from ~/.hermes
              </button>
            )}
          </div>
          <div className="flex items-center gap-2">
            <button type="button" disabled={busy} onClick={onClose} className="cloak-btn-secondary">
              Cancel
            </button>
            <button type="submit" disabled={busy} className="cloak-btn-primary">
              {busy ? "Saving…" : "Save"}
            </button>
          </div>
        </div>
      </form>
    </Modal>
  );
}
