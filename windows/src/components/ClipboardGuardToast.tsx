import { useEffect, useRef, useState } from "react";
import { Eraser, ShieldAlert, Trash2, X } from "lucide-react";
import type { ClipboardSecretAlertDto } from "../types/cloak";
import { cloakIpc } from "../lib/ipc";
import { useTauriEvent } from "../lib/hooks";

/** Floating top-right toast for the opt-in Clipboard Secret Guard. Never displays the secret text. */
export function ClipboardGuardToast({ onAnnounce }: { onAnnounce: (msg: string) => void }) {
  const [alert, setAlert] = useState<ClipboardSecretAlertDto | null>(null);
  const [exiting, setExiting] = useState(false);
  const [busy, setBusy] = useState(false);
  const hovered = useRef(false);
  const timer = useRef<number | null>(null);
  const exitTimer = useRef<number | null>(null);

  const clearTimers = () => {
    if (timer.current !== null) { window.clearTimeout(timer.current); timer.current = null; }
    if (exitTimer.current !== null) { window.clearTimeout(exitTimer.current); exitTimer.current = null; }
  };

  const dismissSmoothly = () => {
    clearTimers();
    setExiting(true);
    exitTimer.current = window.setTimeout(() => { exitTimer.current = null; setAlert(null); setExiting(false); }, 220);
  };

  const scheduleDismiss = () => {
    if (timer.current !== null) window.clearTimeout(timer.current);
    timer.current = window.setTimeout(() => { if (!hovered.current) dismissSmoothly(); }, 6000);
  };

  useEffect(() => clearTimers, []);
  useTauriEvent(cloakIpc.onClipboardSecretDetected, (payload) => {
    clearTimers();
    setExiting(false);
    setAlert(payload);
    scheduleDismiss();
  });

  if (!alert) return null;

  const runAction = async (fn: () => Promise<string>, failMsg: string) => {
    setBusy(true);
    try { const msg = await fn(); dismissSmoothly(); onAnnounce(msg); }
    catch { onAnnounce(failMsg); }
    finally { setBusy(false); }
  };

  return (
    <div role="alert" data-exiting={exiting ? "true" : undefined}
      onMouseEnter={() => { hovered.current = true; }}
      onMouseLeave={() => { hovered.current = false; if (!exiting) scheduleDismiss(); }}
      className="cloak-toast fixed right-4 top-4 z-50 w-[340px] max-w-[calc(100vw-2rem)] rounded-[10px] bg-card border border-warn-border p-3.5 shadow-lg space-y-2.5">
      <div className="flex items-start justify-between gap-2">
        <div className="flex items-start gap-2 min-w-0">
          <ShieldAlert aria-hidden="true" className="mt-0.5 h-4 w-4 shrink-0 text-warn" />
          <div className="min-w-0">
            <p className="text-[13px] font-semibold">Secret on Clipboard</p>
            <p className="mt-0.5 text-[12px] text-sec">Detected {alert.kinds.slice(0, 2).join(", ")}. Checked strictly on this PC.</p>
          </div>
        </div>
        <button type="button" aria-label="Dismiss" onClick={dismissSmoothly}
          className="inline-flex h-5 w-5 shrink-0 items-center justify-center rounded-[5px] cursor-pointer text-muted hover:bg-hover">
          <X aria-hidden="true" className="h-3.5 w-3.5" />
        </button>
      </div>
      <div className="flex items-center justify-end gap-2">
        <button type="button" disabled={busy} className="cloak-btn-secondary inline-flex items-center gap-1 text-[12px]"
          onClick={() => void runAction(async () => { await cloakIpc.clearClipboard(); return "Cleared clipboard"; }, "Cloak couldn’t clear the clipboard. Try again.")}>
          <Trash2 aria-hidden="true" className="h-3.5 w-3.5" />Clear
        </button>
        <button type="button" disabled={busy} className="cloak-btn-primary inline-flex items-center gap-1 text-[12px]"
          onClick={() => void runAction(async () => {
            const res = await cloakIpc.scrubClipboardSecrets();
            return res.scrubbedCount > 0 ? `Scrubbed ${res.scrubbedCount} secret${res.scrubbedCount === 1 ? "" : "s"} on clipboard` : "Clipboard already clean";
          }, "Cloak couldn’t change the clipboard. Try again.")}>
          <Eraser aria-hidden="true" className="h-3.5 w-3.5" />Scrub Clipboard
        </button>
      </div>
    </div>
  );
}
