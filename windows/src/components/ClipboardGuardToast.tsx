import { useEffect, useRef, useState } from "react";
import { Eraser, ShieldAlert, Trash2, X } from "lucide-react";
import type { ClipboardSecretAlertDto } from "../types/cloak";
import { cloakIpc, plural } from "../lib/ipc";
import { useAsyncAction, useTauriEvent } from "../lib/hooks";

export function ClipboardGuardToast({ onAnnounce }: { onAnnounce: (msg: string) => void }) {
  const [alert, setAlert] = useState<ClipboardSecretAlertDto | null>(null), [exiting, setExiting] = useState(false);
  const hovered = useRef(false), timer = useRef<number | null>(null), exitTimer = useRef<number | null>(null), alertIdRef = useRef(0);
  const clearTimers = () => { if (timer.current !== null) { window.clearTimeout(timer.current); timer.current = null; } if (exitTimer.current !== null) { window.clearTimeout(exitTimer.current); exitTimer.current = null; } };
  const dismiss = (expectedId?: number) => {
    if (expectedId !== undefined && alertIdRef.current !== expectedId) return;
    const id = alertIdRef.current;
    clearTimers(); setExiting(true);
    exitTimer.current = window.setTimeout(() => { exitTimer.current = null; if (alertIdRef.current === id) { setAlert(null); setExiting(false); } }, 220);
  };
  const schedule = (id = alertIdRef.current) => {
    if (timer.current !== null) window.clearTimeout(timer.current);
    timer.current = window.setTimeout(() => { if (!hovered.current && alertIdRef.current === id) dismiss(id); }, 6000);
  };
  const { busy, run } = useAsyncAction(async (fn: () => Promise<string>, failMsg: string) => {
    const id = alertIdRef.current;
    try { const msg = await fn(); dismiss(id); onAnnounce(msg); } catch { onAnnounce(failMsg); }
  });
  useEffect(() => clearTimers, []);
  useEffect(() => {
    if (!alert) return;
    const onLeaveWindow = () => { if (hovered.current) { hovered.current = false; schedule(); } };
    window.addEventListener("blur", onLeaveWindow);
    document.addEventListener("mouseleave", onLeaveWindow);
    return () => { window.removeEventListener("blur", onLeaveWindow); document.removeEventListener("mouseleave", onLeaveWindow); };
  }, [alert]);
  useTauriEvent(cloakIpc.onClipboardSecretDetected, (payload) => { const id = ++alertIdRef.current; clearTimers(); hovered.current = false; setExiting(false); setAlert(payload); schedule(id); });
  if (!alert) return null;
  return (
    <div
      role="alert"
      data-exiting={exiting ? "true" : undefined}
      onMouseEnter={() => {
        hovered.current = true;
      }}
      onMouseLeave={() => {
        hovered.current = false;
        if (!exiting) schedule();
      }}
      className={
        "cloak-toast pointer-events-auto w-[340px] max-w-[calc(100vw-2rem)] "
        + "rounded-[10px] bg-card border border-warn-border p-3.5 shadow-lg space-y-2.5"
      }
    >
      <div className="flex items-start justify-between gap-2">
        <div className="flex items-start gap-2 min-w-0 select-text"><ShieldAlert aria-hidden="true" className="mt-0.5 h-4 w-4 shrink-0 text-warn" /><div className="min-w-0"><p className="text-[13px] font-semibold">Secret on Clipboard</p><p className="mt-0.5 text-[12px] text-sec">Detected {alert.kinds.slice(0, 2).join(", ")}. Checked strictly on this PC.</p></div></div>
        <button type="button" aria-label="Dismiss" onClick={() => dismiss()} className="inline-flex h-5 w-5 shrink-0 items-center justify-center rounded-[5px] cursor-pointer text-muted hover:bg-hover"><X aria-hidden="true" className="h-3.5 w-3.5" /></button>
      </div>
      <div className="flex items-center justify-end gap-2">
        <button type="button" disabled={busy} className="cloak-btn-secondary inline-flex items-center gap-1 text-[12px]" onClick={() => void run(async () => { await cloakIpc.clearClipboard(); return "Cleared clipboard"; }, "Cloak couldn’t clear the clipboard. Try again.")}><Trash2 aria-hidden="true" className="h-3.5 w-3.5" />Clear</button>
        <button type="button" disabled={busy} className="cloak-btn-primary inline-flex items-center gap-1 text-[12px]" onClick={() => void run(async () => { const r = await cloakIpc.scrubClipboardSecrets(); return r.scrubbedCount > 0 ? `Scrubbed ${plural(r.scrubbedCount, "secret", "secrets")} on clipboard` : "Clipboard already clean"; }, "Cloak couldn’t change the clipboard. Try again.")}><Eraser aria-hidden="true" className="h-3.5 w-3.5" />Scrub Clipboard</button>
      </div>
    </div>
  );
}
