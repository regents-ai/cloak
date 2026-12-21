import { useCallback, useEffect, useRef, useState } from "react";
import { Bug, ShieldAlert, X } from "lucide-react";
import type { NetworkTelemetrySnapshotDto } from "../types/cloak";
import { cloakIpc } from "../lib/ipc";
import { useTauriEvent } from "../lib/hooks";
import {
  buildLeakBugReportDraft,
  isPolicyAnomaly,
  leakAlertBadge,
  leakAlertMessage,
  leakAlertTitle,
} from "../lib/networkTelemetry";

const AUTO_DISMISS_MS = 12_000;
const HOVER_TAIL_MS = 4_000;
const REPEAT_COOLDOWN_MS = 30_000;

export function NetworkLeakToast({
  onReportBug,
  onAnnounce,
}: {
  onReportBug: (draft: string) => void;
  onAnnounce?: (msg: string) => void;
}) {
  const [alertSnap, setAlertSnap] = useState<NetworkTelemetrySnapshotDto | null>(null);
  const [exiting, setExiting] = useState(false);
  const hoveredRef = useRef(false);
  const timerRef = useRef<number | null>(null);
  const exitTimerRef = useRef<number | null>(null);
  const alertIdRef = useRef(0);
  const activeEpisodeKeyRef = useRef<string | null>(null);
  const lastShownAtRef = useRef<Map<string, number>>(new Map());
  const liveSeenRef = useRef(false);

  const clearTimers = useCallback(() => {
    if (timerRef.current !== null) {
      window.clearTimeout(timerRef.current);
      timerRef.current = null;
    }
    if (exitTimerRef.current !== null) {
      window.clearTimeout(exitTimerRef.current);
      exitTimerRef.current = null;
    }
  }, []);

  const dismiss = useCallback((expectedId?: number) => {
    if (expectedId !== undefined && alertIdRef.current !== expectedId) return;
    const id = alertIdRef.current;
    clearTimers();
    setExiting(true);
    exitTimerRef.current = window.setTimeout(() => {
      exitTimerRef.current = null;
      if (alertIdRef.current === id) {
        setAlertSnap(null);
        setExiting(false);
      }
    }, 220);
  }, [clearTimers]);

  const schedule = useCallback((ms: number, id = alertIdRef.current) => {
    if (timerRef.current !== null) window.clearTimeout(timerRef.current);
    timerRef.current = window.setTimeout(() => {
      if (!hoveredRef.current && alertIdRef.current === id) dismiss(id);
    }, ms);
  }, [dismiss]);

  const handleSnapshot = useCallback((snap: NetworkTelemetrySnapshotDto) => {
    if (!isPolicyAnomaly(snap.verdict)) {
      activeEpisodeKeyRef.current = null;
      return;
    }
    const key = `${snap.verdict}|${snap.anomalyMessage ?? ""}`;
    if (activeEpisodeKeyRef.current === key) return;
    const now = Date.now();
    const prevShown = lastShownAtRef.current.get(key);
    if (prevShown !== undefined && now - prevShown < REPEAT_COOLDOWN_MS) {
      activeEpisodeKeyRef.current = key;
      return;
    }
    activeEpisodeKeyRef.current = key;
    lastShownAtRef.current.set(key, now);
    if (lastShownAtRef.current.size > 16) {
      for (const [k, ts] of lastShownAtRef.current) {
        if (now - ts >= REPEAT_COOLDOWN_MS) lastShownAtRef.current.delete(k);
      }
    }
    const id = ++alertIdRef.current;
    clearTimers();
    hoveredRef.current = false;
    setExiting(false);
    setAlertSnap(snap);
    onAnnounce?.(`${leakAlertTitle(snap.verdict)}. ${leakAlertMessage(snap)}`);
    schedule(AUTO_DISMISS_MS, id);
  }, [clearTimers, onAnnounce, schedule]);

  useEffect(() => clearTimers, [clearTimers]);

  useEffect(() => {
    let active = true;
    const id = window.setTimeout(() => {
      cloakIpc.getNetworkTelemetry().then((snap) => {
        if (active && !liveSeenRef.current) handleSnapshot(snap);
      }, () => {});
    }, 0);
    return () => {
      active = false;
      window.clearTimeout(id);
    };
  }, [handleSnapshot]);

  useTauriEvent(cloakIpc.onNetworkTelemetry, (snap) => {
    liveSeenRef.current = true;
    handleSnapshot(snap);
  });

  useEffect(() => {
    if (!alertSnap) return;
    const onLeaveWindow = () => {
      if (hoveredRef.current) {
        hoveredRef.current = false;
        schedule(HOVER_TAIL_MS);
      }
    };
    window.addEventListener("blur", onLeaveWindow);
    document.addEventListener("mouseleave", onLeaveWindow);
    return () => {
      window.removeEventListener("blur", onLeaveWindow);
      document.removeEventListener("mouseleave", onLeaveWindow);
    };
  }, [alertSnap, schedule]);

  if (!alertSnap) return null;
  const title = leakAlertTitle(alertSnap.verdict);
  const badge = leakAlertBadge(alertSnap);
  const message = leakAlertMessage(alertSnap);

  const handleReport = () => {
    const draft = buildLeakBugReportDraft(alertSnap);
    dismiss();
    onReportBug(draft);
  };

  return (
    <div
      role="alert"
      data-exiting={exiting ? "true" : undefined}
      onMouseEnter={() => {
        hoveredRef.current = true;
        if (timerRef.current !== null) {
          window.clearTimeout(timerRef.current);
          timerRef.current = null;
        }
      }}
      onMouseLeave={() => {
        hoveredRef.current = false;
        if (!exiting) schedule(HOVER_TAIL_MS);
      }}
      className={
        "cloak-toast pointer-events-auto w-[364px] max-w-[calc(100vw-2rem)] "
        + "rounded-[10px] bg-card border border-err-border p-3.5 shadow-lg space-y-2.5"
      }
    >
      <div className="flex items-start justify-between gap-2">
        <div className="flex items-start gap-2 min-w-0 select-text">
          <ShieldAlert aria-hidden="true" className="mt-0.5 h-4 w-4 shrink-0 text-err" />
          <div className="min-w-0">
            <div className="flex flex-wrap items-center gap-1.5">
              <p className="text-[13px] font-semibold text-ink">{title}</p>
              <span className="rounded-full bg-err-bg border border-err-border px-1.5 py-0.5 text-[10px] font-semibold text-err">
                {badge}
              </span>
            </div>
            <p className="mt-0.5 text-[12px] text-sec [overflow-wrap:anywhere]">{message}</p>
          </div>
        </div>
        <button
          type="button"
          aria-label="Dismiss network alert"
          onClick={() => dismiss()}
          className="inline-flex h-5 w-5 shrink-0 items-center justify-center rounded-[5px] cursor-pointer text-muted hover:bg-hover"
        >
          <X aria-hidden="true" className="h-3.5 w-3.5" />
        </button>
      </div>
      <div className="flex items-center justify-between gap-2">
        <span className="text-[11px] text-muted">Draft stays local</span>
        <div className="flex items-center gap-2">
          <button type="button" className="cloak-btn-secondary text-[12px]" onClick={() => dismiss()}>
            Dismiss
          </button>
          <button
            type="button"
            className="cloak-btn-primary inline-flex items-center gap-1.5 text-[12px]"
            onClick={handleReport}
          >
            <Bug aria-hidden="true" className="h-3.5 w-3.5" />
            Report Bug…
          </button>
        </div>
      </div>
    </div>
  );
}
