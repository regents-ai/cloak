import { useEffect, useRef, useState } from "react";
import { Eraser, ShieldAlert, Trash2, X } from "lucide-react";
import type { ClipboardSecretAlertDto } from "../types/cloak";
import { cloakIpc } from "../lib/ipc";

/**
 * Floating top-right toast for the opt-in Clipboard Secret Guard
 * (`ClipboardSecretGuard.swift`, plan row 34). Never displays the secret text.
 */
export function ClipboardGuardToast({ onAnnounce }: { onAnnounce: (msg: string) => void }) {
  const [alert, setAlert] = useState<ClipboardSecretAlertDto | null>(null);
  const [exiting, setExiting] = useState(false);
  const [busy, setBusy] = useState(false);
  const hovered = useRef(false);
  const timer = useRef<number | null>(null);
  const exitTimer = useRef<number | null>(null);

  const dismissSmoothly = () => {
    if (timer.current !== null) {
      window.clearTimeout(timer.current);
      timer.current = null;
    }
    setExiting(true);
    if (exitTimer.current !== null) window.clearTimeout(exitTimer.current);
    exitTimer.current = window.setTimeout(() => {
      exitTimer.current = null;
      setAlert(null);
      setExiting(false);
    }, 220);
  };

  const scheduleDismiss = () => {
    if (timer.current !== null) window.clearTimeout(timer.current);
    timer.current = window.setTimeout(() => {
      if (!hovered.current) dismissSmoothly();
    }, 6000);
  };

  useEffect(() => {
    let active = true;
    let unlisten: (() => void) | undefined;
    void cloakIpc
      .onClipboardSecretDetected((payload) => {
        if (!active) return;
        if (exitTimer.current !== null) {
          window.clearTimeout(exitTimer.current);
          exitTimer.current = null;
        }
        setExiting(false);
        setAlert(payload);
        scheduleDismiss();
      })
      .then((fn) => {
        if (active) unlisten = fn;
        else fn();
      });
    return () => {
      active = false;
      if (timer.current !== null) window.clearTimeout(timer.current);
      if (exitTimer.current !== null) window.clearTimeout(exitTimer.current);
      unlisten?.();
    };
  }, []);

  if (!alert) return null;

  const handleScrub = async () => {
    setBusy(true);
    try {
      const res = await cloakIpc.scrubClipboardSecrets();
      dismissSmoothly();
      onAnnounce(
        res.scrubbedCount > 0
          ? `Scrubbed ${res.scrubbedCount} secret${res.scrubbedCount === 1 ? "" : "s"} on clipboard`
          : "Clipboard already clean"
      );
    } catch {
      onAnnounce("Cloak couldn’t change the clipboard. Try again.");
    } finally {
      setBusy(false);
    }
  };

  const handleClear = async () => {
    setBusy(true);
    try {
      await cloakIpc.clearClipboard();
      dismissSmoothly();
      onAnnounce("Cleared clipboard");
    } catch {
      onAnnounce("Cloak couldn’t clear the clipboard. Try again.");
    } finally {
      setBusy(false);
    }
  };

  return (
    <div
      role="alert"
      data-exiting={exiting ? "true" : undefined}
      onMouseEnter={() => {
        hovered.current = true;
      }}
      onMouseLeave={() => {
        hovered.current = false;
        if (!exiting) scheduleDismiss();
      }}
      className="cloak-toast fixed right-4 top-4 z-50 w-[340px] max-w-[calc(100vw-2rem)] rounded-[10px] p-3.5 shadow-lg space-y-2.5"
      style={{
        background: "var(--bg-card)",
        border: "1px solid var(--status-amber-border)",
      }}
    >
      <div className="flex items-start justify-between gap-2">
        <div className="flex items-start gap-2 min-w-0">
          <ShieldAlert
            aria-hidden="true"
            className="mt-0.5 h-4 w-4 shrink-0"
            style={{ color: "var(--status-amber)" }}
          />
          <div className="min-w-0">
            <p className="text-[13px] font-semibold">Secret on Clipboard</p>
            <p className="mt-0.5 text-[12px]" style={{ color: "var(--text-secondary)" }}>
              Detected {alert.kinds.slice(0, 2).join(", ")}. Checked strictly on this PC.
            </p>
          </div>
        </div>
        <button
          type="button"
          aria-label="Dismiss"
          onClick={dismissSmoothly}
          className="inline-flex h-5 w-5 shrink-0 items-center justify-center rounded-[5px] cursor-pointer hover:bg-[var(--bg-hover)]"
          style={{ color: "var(--text-muted)" }}
        >
          <X aria-hidden="true" className="h-3.5 w-3.5" />
        </button>
      </div>
      <div className="flex items-center justify-end gap-2">
        <button
          type="button"
          disabled={busy}
          onClick={() => void handleClear()}
          className="cloak-btn-secondary inline-flex items-center gap-1 text-[12px]"
        >
          <Trash2 aria-hidden="true" className="h-3.5 w-3.5" />
          Clear
        </button>
        <button
          type="button"
          disabled={busy}
          onClick={() => void handleScrub()}
          className="cloak-btn-primary inline-flex items-center gap-1 text-[12px]"
        >
          <Eraser aria-hidden="true" className="h-3.5 w-3.5" />
          Scrub Clipboard
        </button>
      </div>
    </div>
  );
}
