import { useEffect, useRef, useState } from "react";
import { AlertTriangle, Check, Copy, Globe, Laptop, Shield, ShieldAlert, ShieldOff, Sliders } from "lucide-react";
import type { NetworkTelemetrySnapshotDto } from "../types/cloak";
import {
  IDLE_NETWORK_TELEMETRY, buildWavePath, formatCompactBytes, formatCompactRate, isPolicyAnomaly, sigilPresentation,
} from "../lib/networkTelemetry";

export function NetworkTrafficSigil({ telemetry, onOpenSecuritySettings, onAnnounce }: {
  telemetry: NetworkTelemetrySnapshotDto | null; onOpenSecuritySettings: () => void; onAnnounce?: (msg: string) => void;
}) {
  const snap = telemetry ?? IDLE_NETWORK_TELEMETRY;
  const [open, setOpen] = useState(false), [copied, setCopied] = useState(false);
  const [reduceMotion, setReduceMotion] = useState(() => typeof window !== "undefined" && Boolean(window.matchMedia?.("(prefers-reduced-motion: reduce)").matches));
  const wrapRef = useRef<HTMLDivElement | null>(null), btnRef = useRef<HTMLButtonElement | null>(null), copyTimerRef = useRef<number | null>(null);

  useEffect(() => {
    const mq = typeof window !== "undefined" ? window.matchMedia?.("(prefers-reduced-motion: reduce)") : null;
    if (!mq) return;
    const onChange = () => setReduceMotion(mq.matches);
    mq.addEventListener?.("change", onChange);
    return () => { mq.removeEventListener?.("change", onChange); if (copyTimerRef.current !== null) window.clearTimeout(copyTimerRef.current); };
  }, []);

  useEffect(() => {
    if (!open) return;
    const onDown = (e: MouseEvent) => { if (wrapRef.current && !wrapRef.current.contains(e.target as Node)) setOpen(false); };
    const onKey = (e: KeyboardEvent) => { if (e.key === "Escape") { e.stopPropagation(); setOpen(false); btnRef.current?.focus(); } };
    window.addEventListener("mousedown", onDown); window.addEventListener("keydown", onKey);
    return () => { window.removeEventListener("mousedown", onDown); window.removeEventListener("keydown", onKey); };
  }, [open]);

  const pres = sigilPresentation(snap), anomaly = isPolicyAnomaly(snap.verdict), hasFlow = snap.uploadBps > 0 || snap.downloadBps > 0;
  const txWave = reduceMotion ? null : buildWavePath(snap.txHistory, 38, 8, 6.8, true), rxWave = reduceMotion ? null : buildWavePath(snap.rxHistory, 38, 8, 6.8, false);
  const txColor = anomaly ? "var(--status-red)" : "var(--status-amber)", rxColor = anomaly ? "var(--status-red)" : "var(--status-green)";
  const iconColor = pres.tone === "err" ? "text-err" : pres.tone === "ok" ? "text-ok" : pres.tone === "warn" ? "text-warn" : pres.tone === "info" ? "text-info" : "text-sec";
  const Icon = anomaly ? ShieldAlert : snap.torState === "on" ? Shield : snap.verdict === "directActive" ? Globe : snap.policyProfile === "localOnly" ? Laptop : ShieldOff;
  const policyLabel = snap.policyProfile === "localOnly" ? "Local only" : snap.policyProfile === "anonCloud" ? "Tor only (zkAPI)" : "Cloud allowed";
  const fmtRate = (b: number) => (b > 0 ? `${formatCompactRate(b)}/s` : "0 B/s");
  const normBar = (b: number) => (b <= 0 ? 0 : Math.min(1, Math.max(0.14, Math.log10(1 + b / 128) / 4.8)) * 6.8);

  const copySnapshot = async () => {
    const socks = snap.externalSockets.map((s) => `${s.isTor ? "tor" : "direct"}:${s.processName}(${s.pid})->${s.remoteAddress}:${s.remotePort}`).join(", ");
    const text = `Cloak Network Watcher | policy=${snap.policyProfile} verdict=${snap.verdict} tor=${snap.torState} live=up:${snap.uploadBps}B/s,down:${snap.downloadBps}B/s torTotal=up:${snap.torTotalUploadBytes}B,down:${snap.torTotalDownloadBytes}B directTotal=up:${snap.directTotalUploadBytes}B,down:${snap.directTotalDownloadBytes}B sockets=[${socks}]`;
    try {
      await navigator.clipboard.writeText(text); setCopied(true); onAnnounce?.("Network watcher snapshot copied");
      if (copyTimerRef.current !== null) window.clearTimeout(copyTimerRef.current);
      copyTimerRef.current = window.setTimeout(() => { setCopied(false); copyTimerRef.current = null; }, 1800);
    } catch { /* ignore */ }
  };

  return (
    <div ref={wrapRef} className="relative">
      <button ref={btnRef} type="button" onClick={() => setOpen((v) => !v)} aria-expanded={open} aria-haspopup="dialog"
        aria-label={`Live network watcher: ${pres.label}, upload ${fmtRate(snap.uploadBps)}, download ${fmtRate(snap.downloadBps)}`}
        title={snap.anomalyMessage ?? `Live OS network watcher · ${pres.label} · ↑ ${fmtRate(snap.uploadBps)} · ↓ ${fmtRate(snap.downloadBps)}`}
        className={`inline-flex items-center gap-1.5 rounded-full border px-2 py-[3px] text-[11px] transition-colors cursor-pointer select-none ${anomaly ? "border-err-border bg-err-bg text-err" : "border-hairline bg-card/90 text-ink hover:bg-hover"}`}>
        <span className="inline-flex items-center gap-1 font-semibold"><Icon aria-hidden="true" className={`h-3 w-3 ${iconColor}`} /><span>{pres.label}</span></span>
        <svg width="38" height="16" viewBox="0 0 38 16" aria-hidden="true" className="shrink-0 overflow-visible">
          <line x1="0" y1="8" x2="38" y2="8" stroke="currentColor" strokeOpacity="0.18" strokeWidth="0.7" />
          {reduceMotion ? snap.txHistory.map((tx, i) => {
            const x = i * (38 / Math.max(1, snap.txHistory.length)), up = normBar(tx), dn = normBar(snap.rxHistory[i] ?? 0);
            return <g key={i}>{up > 0.3 && <rect x={x} y={8 - up} width="1.6" height={up} fill={txColor} fillOpacity="0.85" />}{dn > 0.3 && <rect x={x} y={8} width="1.6" height={dn} fill={rxColor} fillOpacity="0.85" />}</g>;
          }) : <>
            {txWave && (<><path d={txWave.area} fill={txColor} fillOpacity="0.22" /><path d={txWave.line} fill="none" stroke={txColor} strokeWidth="1.25" strokeLinecap="round" strokeLinejoin="round" /></>)}
            {rxWave && (<><path d={rxWave.area} fill={rxColor} fillOpacity="0.22" /><path d={rxWave.line} fill="none" stroke={rxColor} strokeWidth="1.25" strokeLinecap="round" strokeLinejoin="round" /></>)}
          </>}
        </svg>
        <span className="font-mono-cloak text-[10px] tabular-nums">
          {hasFlow ? <span className="inline-flex items-center gap-1"><span style={{ color: txColor }}>↑{formatCompactRate(snap.uploadBps)}</span><span style={{ color: rxColor }}>↓{formatCompactRate(snap.downloadBps)}</span></span> : <span className="text-muted">0 B/s</span>}
        </span>
      </button>

      {open && (
        <div role="dialog" aria-label="Live Network Watcher" className="cloak-popover-down absolute right-0 top-[calc(100%+6px)] z-50 w-[336px] max-w-[calc(100vw-6rem)] max-h-[calc(100vh-4.5rem)] overflow-y-auto rounded-[10px] border border-strong bg-card p-3.5 shadow-[var(--shadow-float)] space-y-2.5 text-[12px]">
          <div className="flex items-start justify-between gap-2">
            <div><p className="font-semibold text-[13px] text-ink">Live Network Watcher</p><p className="text-[10.5px] text-muted">{snap.watcherActive ? snap.backend : "Starting OS watcher…"}</p></div>
            <span className="rounded-full bg-subtle border border-hairline px-2 py-0.5 text-[10.5px] font-semibold text-sec">{policyLabel}</span>
          </div>
          {snap.anomalyMessage ? (
            <div className="flex items-start gap-2 rounded-[8px] cloak-tone-err p-2 text-[11.5px]"><AlertTriangle aria-hidden="true" className="h-3.5 w-3.5 shrink-0 mt-0.5 text-err" /><span>{snap.anomalyMessage}</span></div>
          ) : (
            <p className="text-[11.5px] text-sec">
              {snap.verdict === "torActive" ? "External traffic is routed through Tor."
                : snap.verdict === "directActive" ? "Direct clearnet traffic active (permitted under Cloud allowed)."
                : snap.policyProfile === "localOnly" ? "Silent — no external traffic detected (loopback excluded)."
                : "Idle — watching Cloak’s process tree for external traffic."}
            </p>
          )}
          <div className="border-t border-hairline pt-2 space-y-1 text-[11px]">
            <div className="flex justify-between"><span className="text-sec">Live rate</span><span className="font-mono-cloak tabular-nums">↑ {fmtRate(snap.uploadBps)} · ↓ {fmtRate(snap.downloadBps)}</span></div>
            <div className="flex justify-between"><span className="text-sec">Via Tor</span><span className="font-mono-cloak tabular-nums text-ok">↑ {formatCompactBytes(snap.torTotalUploadBytes)} · ↓ {formatCompactBytes(snap.torTotalDownloadBytes)}</span></div>
            <div className="flex justify-between"><span className="text-sec">Direct (non-Tor)</span><span className={`font-mono-cloak tabular-nums ${snap.directTotalUploadBytes + snap.directTotalDownloadBytes > 0 ? "text-warn" : "text-sec"}`}>↑ {formatCompactBytes(snap.directTotalUploadBytes)} · ↓ {formatCompactBytes(snap.directTotalDownloadBytes)}</span></div>
            <div className="flex justify-between"><span className="text-sec">Tor circuits</span><span className="font-mono-cloak tabular-nums">Cloud: {snap.cloudTorRunning ? "On" : "Off"} · Funds: {snap.walletTorRunning ? "On" : "Off"}</span></div>
          </div>
          {snap.externalSockets.length > 0 ? (
            <div className="border-t border-hairline pt-2 space-y-1">
              <p className="text-[11px] font-semibold text-sec">Active external sockets ({snap.externalSockets.length})</p>
              <div className="space-y-0.5 max-h-[110px] overflow-y-auto">
                {snap.externalSockets.slice(0, 6).map((s) => (
                  <div key={`${s.pid}:${s.remoteAddress}:${s.remotePort}`} className="flex items-center gap-1.5 text-[10.5px]">
                    <span className={`w-10 shrink-0 font-semibold ${s.isTor ? "text-ok" : snap.policyProfile === "privateCloud" ? "text-warn" : "text-err"}`}>{s.isTor ? "Tor" : "Direct"}</span>
                    <span className="font-mono-cloak truncate text-ink">{s.processName} → {s.remoteAddress}:{s.remotePort}</span>
                  </div>
                ))}
              </div>
            </div>
          ) : snap.processes.length > 0 && (
            <div className="border-t border-hairline pt-2 space-y-1">
              <p className="text-[11px] font-semibold text-sec">Watched processes</p>
              <div className="space-y-0.5">
                {snap.processes.slice(0, 5).map((p) => (
                  <div key={p.pid} className="flex items-center justify-between gap-2 text-[10.5px]">
                    <span className="truncate text-ink">{p.name}{p.isTor ? " (Tor)" : ""}</span>
                    <span className="font-mono-cloak shrink-0 tabular-nums text-sec">↑{formatCompactBytes(p.totalUpload)} ↓{formatCompactBytes(p.totalDownload)}</span>
                  </div>
                ))}
              </div>
            </div>
          )}
          <div className="flex items-center justify-between border-t border-hairline pt-2">
            <button type="button" onClick={() => void copySnapshot()} className="cloak-btn-secondary inline-flex items-center gap-1 text-[11px] py-1 px-2">
              {copied ? <Check aria-hidden="true" className="h-3 w-3 text-ok" /> : <Copy aria-hidden="true" className="h-3 w-3" />}<span>{copied ? "Copied" : "Copy snapshot"}</span>
            </button>
            <button type="button" onClick={() => { setOpen(false); onOpenSecuritySettings(); }} className="cloak-btn-secondary inline-flex items-center gap-1 text-[11px] py-1 px-2">
              <Sliders aria-hidden="true" className="h-3 w-3" /><span>Security Settings</span>
            </button>
          </div>
        </div>
      )}
    </div>
  );
}
