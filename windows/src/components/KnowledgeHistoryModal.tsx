import { useCallback, useEffect, useState } from "react";
import { Camera, History, RotateCcw } from "lucide-react";
import {
  formatRelativeTime,
  type KnowledgeSnapshotKind,
  type KnowledgeSnapshotMeta,
} from "../types/cloak";
import { parityIpc } from "../lib/parityIpc";
import { Modal, StatusPill } from "./Controls";

export function KnowledgeHistoryModal({
  open,
  onClose,
  onRestored,
}: {
  open: boolean;
  onClose: () => void;
  onRestored?: () => void;
}) {
  const [snapshots, setSnapshots] = useState<KnowledgeSnapshotMeta[]>([]);
  const [busy, setBusy] = useState(false);
  const [label, setLabel] = useState("");
  const [kind, setKind] = useState<KnowledgeSnapshotKind>("combined");
  const [message, setMessage] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const load = useCallback(async () => {
    try {
      setSnapshots(await parityIpc.listKnowledgeSnapshots());
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }, []);

  useEffect(() => {
    if (open) {
      setMessage(null);
      setError(null);
      void load();
    }
  }, [open, load]);

  const handleCapture = async () => {
    setBusy(true);
    setError(null);
    setMessage(null);
    try {
      const created = await parityIpc.captureKnowledgeSnapshot(kind, label.trim() || null);
      setLabel("");
      await load();
      setMessage(`Captured snapshot "${created.label}" (${created.sha256.slice(0, 10)}…).`);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  const handleRollback = async (snap: KnowledgeSnapshotMeta) => {
    setBusy(true);
    setError(null);
    setMessage(null);
    try {
      await parityIpc.rollbackKnowledgeSnapshot(snap.id);
      await load();
      setMessage(`Rolled back "${snap.label}". A pre-rollback backup was saved automatically.`);
      onRestored?.();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Modal
      open={open}
      title="Knowledge Version History"
      subtitle="Owner-only local snapshots (max 50, SHA-256 deduplicated). Every rollback is reversible."
      onClose={onClose}
      maxWidth="max-w-xl"
    >
      <div className="space-y-4">
        <div className="flex flex-wrap items-center gap-2">
          <select
            aria-label="Snapshot scope"
            value={kind}
            onChange={(e) => setKind(e.target.value as KnowledgeSnapshotKind)}
            className="cloak-input"
          >
            <option value="combined">Combined (Profile + Memory)</option>
            <option value="profile">AI Profile</option>
            <option value="memory">Local Memory</option>
            <option value="inbox">Private Inbox</option>
            <option value="projects">Projects</option>
          </select>
          <input
            type="text"
            value={label}
            onChange={(e) => setLabel(e.target.value)}
            placeholder="Snapshot label (optional)"
            aria-label="Snapshot label"
            className="cloak-input min-w-[160px] flex-1"
          />
          <button
            type="button"
            className="cloak-btn-primary inline-flex items-center gap-1.5"
            disabled={busy}
            onClick={() => void handleCapture()}
          >
            <Camera aria-hidden="true" className="h-3.5 w-3.5" />
            Capture
          </button>
        </div>

        {message && (
          <p role="status" className="text-[12px]" style={{ color: "var(--status-green)" }}>
            {message}
          </p>
        )}
        {error && (
          <p role="alert" className="text-[12px]" style={{ color: "var(--status-red)" }}>
            {error}
          </p>
        )}

        {snapshots.length === 0 ? (
          <div className="flex flex-col items-center gap-1.5 py-6 text-center" style={{ color: "var(--text-muted)" }}>
            <History aria-hidden="true" className="h-5 w-5" />
            <p className="text-[12.5px]">No snapshots yet. Edits to your AI Profile or Inbox capture automatically.</p>
          </div>
        ) : (
          <ul className="max-h-72 space-y-2 overflow-y-auto overscroll-contain pr-0.5">
            {snapshots.map((snap) => (
              <li
                key={snap.id}
                className="flex items-center justify-between gap-3 rounded-[9px] p-3"
                style={{ background: "var(--bg-card-subtle)", border: "1px solid var(--border-hairline)" }}
              >
                <div className="min-w-0 flex-1 space-y-0.5">
                  <div className="flex flex-wrap items-center gap-1.5">
                    <span className="truncate text-[13px] font-semibold">{snap.label}</span>
                    <StatusPill tone="neutral">{snap.kind}</StatusPill>
                  </div>
                  <p className="font-mono-cloak text-[11px]" style={{ color: "var(--text-muted)" }}>
                    {formatRelativeTime(snap.createdAt)} · {snap.byteLen.toLocaleString()} B · {snap.sha256.slice(0, 12)}…
                  </p>
                </div>
                <button
                  type="button"
                  className="cloak-btn-secondary inline-flex shrink-0 items-center gap-1 text-[11.5px]"
                  disabled={busy}
                  onClick={() => void handleRollback(snap)}
                >
                  <RotateCcw aria-hidden="true" className="h-3 w-3" />
                  Restore
                </button>
              </li>
            ))}
          </ul>
        )}
      </div>
    </Modal>
  );
}
