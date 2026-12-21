import { useEffect, useRef, useState } from "react";
import { AlertTriangle, Bug, Globe, Laptop, Play, Shield, ShieldAlert, ShieldOff, Sliders, Square } from "lucide-react";
import type { NetworkTelemetrySnapshotDto } from "../types/cloak";
import { formatInt } from "../lib/format";
import { useDismissOnOutsideOrEscape, useTauriEvent } from "../lib/hooks";
import { cloakIpc } from "../lib/ipc";
import {
  IDLE_NETWORK_TELEMETRY,
  buildLeakBugReportDraft,
  buildWavePath,
  formatCompactBytes,
  formatCompactRate,
  formatNetworkWatcherSnapshot,
  isPolicyAnomaly,
  sigilPresentation,
} from "../lib/networkTelemetry";
import { CopyButton, KvList } from "./primitives";

const TONE_COLOR = { err: "text-err", ok: "text-ok", warn: "text-warn", info: "text-info", neutral: "text-sec" } as const;
const POLICY_LABEL: Record<string, string> = { localOnly: "Local PC only", anonCloud: "Anonymous Cloud (Tor)", privateCloud: "Cloud allowed" };
const fmtRate = (b: number) => (b > 0 ? `${formatCompactRate(b)}/s` : "0 B/s");
const normBar = (b: number) => (b <= 0 ? 0 : Math.min(1, Math.max(0.14, Math.log10(1 + b / 128) / 4.8)) * 6.8);

export function InlineTorBanner({ message, running, starting = false, disabled = false, onStart }: {
  message: string; running: boolean; starting?: boolean; disabled?: boolean; onStart: () => void;
}) {
  if (running) return null;
  return (
    <div className="flex flex-wrap items-center justify-between gap-2 rounded-[8px] border px-3 py-2 text-[12px] cloak-tone-warn">
      <span className="min-w-0 flex-1 text-sec">{message}</span>
      <button type="button" disabled={disabled || starting} onClick={onStart} className="cloak-btn-primary inline-flex shrink-0 items-center gap-1 py-1 px-2.5 text-[11.5px]">
        <Play aria-hidden="true" className="h-3 w-3" />{starting ? "Starting Tor…" : "Start Tor"}
      </button>
    </div>
  );
}

export function NetworkTrafficSigil({
  telemetry: propTelemetry,
  torRunning,
  torStarting = false,
  canStartTor = false,
  onToggleTor,
  onOpenSecuritySettings,
  onReportBug,
  onAnnounce,
}: {
  telemetry?: NetworkTelemetrySnapshotDto | null;
  torRunning?: boolean;
  torStarting?: boolean;
  canStartTor?: boolean;
  onToggleTor?: () => void;
  onOpenSecuritySettings: () => void;
  onReportBug?: (draft: string) => void;
  onAnnounce?: (msg: string) => void;
}) {
  const [liveTelemetry, setLiveTelemetry] = useState<NetworkTelemetrySnapshotDto | null>(null), [open, setOpen] = useState(false);
  const [reduceMotion, setReduceMotion] = useState(() => typeof window !== "undefined" && Boolean(window.matchMedia?.("(prefers-reduced-motion: reduce)").matches));
  const liveRef = useRef(false), wrapRef = useRef<HTMLDivElement | null>(null), btnRef = useRef<HTMLButtonElement | null>(null);

  useEffect(() => {
    if (propTelemetry !== undefined) return;
    let active = true;
    const id = window.setTimeout(() => { cloakIpc.getNetworkTelemetry().then((s) => { if (active && !liveRef.current) setLiveTelemetry(s); }, () => {}); }, 0);
    return () => { active = false; window.clearTimeout(id); };
  }, [propTelemetry]);
  useTauriEvent(cloakIpc.onNetworkTelemetry, (s) => { liveRef.current = true; setLiveTelemetry(s); });
  useEffect(() => {
    const mq = typeof window !== "undefined" ? window.matchMedia?.("(prefers-reduced-motion: reduce)") : null;
    if (!mq) return;
    const onChange = () => setReduceMotion(mq.matches); mq.addEventListener?.("change", onChange);
    return () => mq.removeEventListener?.("change", onChange);
  }, []);
  useDismissOnOutsideOrEscape(open, wrapRef, (via) => { setOpen(false); if (via === "escape") btnRef.current?.focus(); });

  const snap = propTelemetry ?? liveTelemetry ?? IDLE_NETWORK_TELEMETRY;
  const pres = sigilPresentation(snap), anomaly = isPolicyAnomaly(snap.verdict);
  const txWave = reduceMotion ? null : buildWavePath(snap.txHistory, 38, 8, 6.8, true), rxWave = reduceMotion ? null : buildWavePath(snap.rxHistory, 38, 8, 6.8, false);
  const txColor = anomaly ? "var(--status-red)" : "var(--status-amber)", rxColor = anomaly ? "var(--status-red)" : "var(--status-green)";
  const waves = ([txWave && { wave: txWave, color: txColor }, rxWave && { wave: rxWave, color: rxColor }]).filter((x): x is { wave: NonNullable<typeof txWave>; color: string } => Boolean(x));
  const Icon = anomaly ? ShieldAlert : snap.torState === "on" ? Shield : snap.verdict === "directActive" ? Globe : snap.policyProfile === "localOnly" ? Laptop : ShieldOff;
  const snapshotText = open ? formatNetworkWatcherSnapshot(snap) : "";

  return (
    <div ref={wrapRef} className="relative">
      <button
        ref={btnRef}
        type="button"
        onClick={() => setOpen((v) => !v)}
        aria-expanded={open}
        aria-haspopup="dialog"
        aria-label={
          `Live network watcher: ${pres.label}, `
          + `upload ${fmtRate(snap.uploadBps)}, download ${fmtRate(snap.downloadBps)}`
        }
        title={
          snap.anomalyMessage
          ?? `Live OS network watcher · ${pres.label} · ↑ ${fmtRate(snap.uploadBps)} · ↓ ${fmtRate(snap.downloadBps)}`
        }
        className={
          "inline-flex max-w-full items-center gap-1.5 sm:gap-2 rounded-full border "
          + "px-2 sm:px-2.5 py-[3px] text-[11px] cursor-pointer "
          + (anomaly
            ? "border-err-border bg-err-bg text-err hover:brightness-95"
            : "border-hairline bg-card/90 text-ink hover:bg-hover hover:border-strong")
        }
      >
        <span className="inline-flex items-center gap-1 font-semibold whitespace-nowrap">
          <Icon aria-hidden="true" className={`h-3 w-3 shrink-0 ${TONE_COLOR[pres.tone]}`} />
          <span>{pres.label}</span>
        </span>
        <svg width="38" height="16" viewBox="0 0 38 16" aria-hidden="true" className="hidden sm:block shrink-0 overflow-visible">
          <line x1="0" y1="8" x2="38" y2="8" stroke="currentColor" strokeOpacity="0.18" strokeWidth="0.7" />
          {reduceMotion ? snap.txHistory.map((tx, i) => { const x = i * (38 / Math.max(1, snap.txHistory.length)), up = normBar(tx), dn = normBar(snap.rxHistory[i] ?? 0); return <g key={i}>{up > 0.3 && <rect x={x} y={8 - up} width="1.6" height={up} fill={txColor} fillOpacity="0.85" />}{dn > 0.3 && <rect x={x} y={8} width="1.6" height={dn} fill={rxColor} fillOpacity="0.85" />}</g>; })
            : waves.map(({ wave, color }, idx) => <g key={idx}><path d={wave.area} fill={color} fillOpacity="0.22" /><path d={wave.line} fill="none" stroke={color} strokeWidth="1.25" strokeLinecap="round" strokeLinejoin="round" /></g>)}
        </svg>
        <span className="hidden min-[460px]:inline shrink-0 whitespace-nowrap">
          <span className="font-mono-cloak text-[10px] tabular-nums inline-flex items-center gap-1">
            <span className="inline-grid text-right">
              <span aria-hidden="true" className="invisible col-start-1 row-start-1">↑999K</span>
              <span
                className={`col-start-1 row-start-1 ${snap.uploadBps > 0 ? "" : "text-muted"}`}
                style={snap.uploadBps > 0 ? { color: txColor } : undefined}
              >
                ↑{formatCompactRate(snap.uploadBps)}
              </span>
            </span>
            <span className="inline-grid text-right">
              <span aria-hidden="true" className="invisible col-start-1 row-start-1">↓999K</span>
              <span
                className={`col-start-1 row-start-1 ${snap.downloadBps > 0 ? "" : "text-muted"}`}
                style={snap.downloadBps > 0 ? { color: rxColor } : undefined}
              >
                ↓{formatCompactRate(snap.downloadBps)}
              </span>
            </span>
          </span>
        </span>
      </button>

      {open && (
        <div role="dialog" aria-label="Live Network Watcher" className="cloak-popover-down absolute right-0 top-[calc(100%+6px)] z-50 w-[336px] max-w-[calc(100vw-6rem)] max-h-[calc(100vh-4.5rem)] overflow-y-auto rounded-[10px] border border-strong bg-card p-3.5 shadow-[var(--shadow-float)] space-y-2.5 text-[12px]">
          <div className="flex items-start justify-between gap-2"><div className="min-w-0"><p className="font-semibold text-[13px] text-ink">Live Network Watcher</p><p className="truncate text-[10.5px] text-muted" title={snap.watcherActive ? snap.backend : undefined}>{snap.watcherActive ? snap.backend : "Monitoring unavailable or starting…"}</p></div><span className="shrink-0 whitespace-nowrap rounded-full bg-subtle border border-hairline px-2 py-0.5 text-[10.5px] font-semibold text-sec">{POLICY_LABEL[snap.policyProfile] ?? "Cloud allowed"}{snap.offlineSessionEnforced ? " · Offline" : ""}</span></div>
          {snap.anomalyMessage ? (
            <div className="space-y-2 rounded-[8px] cloak-tone-err p-2 text-[11.5px]">
              <div className="flex items-start gap-2">
                <AlertTriangle aria-hidden="true" className="h-3.5 w-3.5 shrink-0 mt-0.5 text-err" />
                <span className="[overflow-wrap:anywhere]">{snap.anomalyMessage}</span>
              </div>
              {onReportBug && (
                <button
                  type="button"
                  onClick={() => {
                    setOpen(false);
                    onReportBug(buildLeakBugReportDraft(snap));
                  }}
                  className="cloak-btn-primary inline-flex items-center gap-1 py-1 px-2 text-[11px]"
                >
                  <Bug aria-hidden="true" className="h-3 w-3" />
                  Report Bug…
                </button>
              )}
            </div>
          ) : (
            <p className="text-[11.5px] text-sec">
              {!snap.watcherActive
                ? "Monitoring unavailable or starting — external traffic cannot be verified yet."
                : snap.verdict === "authorizedProvisioning"
                  ? "Authorized model or offline-data download in progress (Cloud allowed)."
                  : snap.verdict === "authorizedP2pTransfer"
                    ? "Authorized peer-to-peer model download in progress (verified first, upload off; Cloud allowed)."
                    : snap.verdict === "authorizedModelSharing"
                      ? "Authorized public model sharing active under your grant and upload cap (Cloud allowed)."
                      : snap.verdict === "torActive"
                        ? "External traffic is routed through Tor."
                        : snap.verdict === "directActive"
                          ? "Direct internet traffic active (permitted under Cloud allowed)."
                          : snap.offlineSessionEnforced
                            ? "Offline session active — no external traffic observed from monitored Cloak processes."
                            : snap.policyProfile === "localOnly"
                              ? "No external traffic observed from monitored Cloak processes during this interval (local traffic excluded)."
                              : "Watching Cloak’s processes — no external traffic observed right now."}
            </p>
          )}
          <KvList className="border-t border-hairline pt-2 space-y-1 text-[11px]" rows={[
            { label: "Live rate", value: `↑ ${fmtRate(snap.uploadBps)} · ↓ ${fmtRate(snap.downloadBps)}`, mono: true },
            { label: "Via Tor", value: <span className="text-ok">↑ {formatCompactBytes(snap.torTotalUploadBytes)} · ↓ {formatCompactBytes(snap.torTotalDownloadBytes)}</span>, mono: true },
            { label: "Direct (non-Tor)", value: <span className={snap.directTotalUploadBytes + snap.directTotalDownloadBytes > 0 ? "text-warn" : "text-sec"}>↑ {formatCompactBytes(snap.directTotalUploadBytes)} · ↓ {formatCompactBytes(snap.directTotalDownloadBytes)}</span>, mono: true },
            { label: "Tor circuits", value: <span className="inline-flex items-center gap-2"><span>Cloud: {snap.cloudTorRunning ? "On" : "Off"} · Funds: {snap.walletTorRunning ? "On" : "Off"}</span>{onToggleTor && <button type="button" disabled={torStarting || (!torRunning && !canStartTor)} onClick={onToggleTor} title={!torRunning && !canStartTor ? "Switch Allowed connections to Anonymous Cloud or Cloud allowed to start Tor." : undefined} className="cloak-btn-secondary inline-flex items-center gap-1 py-0 px-1.5 text-[10.5px]">{torRunning ? <><Square aria-hidden="true" className="h-2.5 w-2.5" />{torStarting ? "Stopping…" : "Stop Tor"}</> : <><Play aria-hidden="true" className="h-2.5 w-2.5" />{torStarting ? "Starting…" : "Start Tor"}</>}</button>}</span>, mono: true },
          ]} />
          {snap.externalSockets.length > 0 ? (
            <div className="border-t border-hairline pt-2 space-y-1"><p className="text-[11px] font-semibold text-sec">Active external sockets ({formatInt(snap.externalSockets.length)})</p><div className="space-y-1.5 max-h-[120px] overflow-y-auto">{snap.externalSockets.slice(0, 6).map((s) => <div key={`${s.pid}:${s.remoteAddress}:${s.remotePort}`} className="flex items-start gap-1.5 text-[10.5px]"><span className={`w-10 shrink-0 font-semibold ${s.isTor ? "text-ok" : snap.policyProfile === "privateCloud" ? "text-warn" : "text-err"}`}>{s.isTor ? "Tor" : "Direct"}</span><div className="min-w-0 flex-1 font-mono-cloak leading-tight"><p className="truncate text-ink" title={s.processName}>{s.processName}</p><p className="break-all text-sec" title={`${s.remoteAddress}:${s.remotePort}`}>→ {s.remoteAddress}:{s.remotePort}</p></div></div>)}{snap.externalSockets.length > 6 && <p className="text-[10.5px] tabular-nums text-muted">+{formatInt(snap.externalSockets.length - 6)} more</p>}</div></div>
          ) : snap.processes.length > 0 && (
            <div className="border-t border-hairline pt-2 space-y-1"><p className="text-[11px] font-semibold text-sec">Watched processes</p><div className="space-y-0.5">{snap.processes.slice(0, 5).map((p) => { const label = `${p.name}${p.isTor ? " (Tor)" : ""}`; return <div key={p.pid} className="flex items-center justify-between gap-2 text-[10.5px]"><span className="truncate text-ink" title={label}>{label}</span><span className="font-mono-cloak shrink-0 tabular-nums text-sec">↑{formatCompactBytes(p.totalUpload)} ↓{formatCompactBytes(p.totalDownload)}</span></div>; })}{snap.processes.length > 5 && <p className="text-[10.5px] tabular-nums text-muted">+{formatInt(snap.processes.length - 5)} more</p>}</div></div>
          )}
          <div className="flex flex-wrap items-center justify-between gap-2 border-t border-hairline pt-2"><CopyButton value={snapshotText} label="Copy snapshot" announceMsg="Network watcher snapshot copied" onAnnounce={onAnnounce} className="cloak-btn-secondary py-1 px-2 text-[11px]" /><button type="button" onClick={() => { setOpen(false); onOpenSecuritySettings(); }} className="cloak-btn-secondary inline-flex items-center gap-1 text-[11px] py-1 px-2"><Sliders aria-hidden="true" className="h-3 w-3" /><span>Security Settings</span></button></div>
        </div>
      )}
    </div>
  );
}
