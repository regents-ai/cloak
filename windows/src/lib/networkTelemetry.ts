import type { NetworkPolicyVerdict, NetworkTelemetrySnapshotDto } from "../types/cloak.ts";

export const IDLE_NETWORK_TELEMETRY: NetworkTelemetrySnapshotDto = {
  uploadBps: 0, downloadBps: 0, torUploadBps: 0, torDownloadBps: 0, directUploadBps: 0, directDownloadBps: 0,
  totalUploadBytes: 0, totalDownloadBytes: 0, torTotalUploadBytes: 0, torTotalDownloadBytes: 0,
  directTotalUploadBytes: 0, directTotalDownloadBytes: 0, txHistory: Array(16).fill(0), rxHistory: Array(16).fill(0),
  torState: "off", cloudTorRunning: false, walletTorRunning: false, policyProfile: "privateCloud", verdict: "quiet", anomalyMessage: null,
  processes: [], externalSockets: [], watcherActive: false, backend: "OS watcher", provisioningActive: false, offlineSessionEnforced: false,
};

export function formatCompactRate(bps: number): string {
  if (!Number.isFinite(bps) || bps <= 0) return "0";
  if (bps < 999.5) return `${Math.round(bps)}B`;
  const kb = bps / 1024;
  if (kb < 999.5) return kb < 9.95 ? `${kb.toFixed(1)}K` : `${Math.round(kb)}K`;
  const mb = kb / 1024;
  if (mb < 999.5) return mb < 9.95 ? `${mb.toFixed(1)}M` : `${Math.round(mb)}M`;
  const gb = mb / 1024;
  return gb < 9.95 ? `${gb.toFixed(1)}G` : `${Math.round(gb)}G`;
}

export function formatCompactBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
  const units = ["B", "KB", "MB", "GB"];
  let v = bytes, idx = 0;
  while (v >= 1024 && idx < units.length - 1) { v /= 1024; idx += 1; }
  return `${idx === 0 ? Math.round(v) : v < 10 ? v.toFixed(1) : Math.round(v)} ${units[idx]}`;
}

export function isPolicyAnomaly(verdict: NetworkPolicyVerdict): boolean {
  return verdict === "localOnlyLeak" || verdict === "torOnlyDirectLeak" || verdict === "offlineSessionLeak";
}

export function sigilPresentation(snap: NetworkTelemetrySnapshotDto): { label: string; tone: "ok" | "warn" | "err" | "info" | "neutral" } {
  if (!snap.watcherActive && !isPolicyAnomaly(snap.verdict)) return { label: "Watcher off", tone: "neutral" };
  switch (snap.verdict) {
    case "localOnlyLeak": return { label: "Leak!", tone: "err" };
    case "offlineSessionLeak": return { label: "Offline!", tone: "err" };
    case "torOnlyDirectLeak": return { label: "Direct!", tone: "err" };
    case "authorizedProvisioning": return { label: "Download", tone: "info" };
    case "authorizedP2pTransfer": return { label: "P2P DL", tone: "info" };
    case "authorizedModelSharing": return { label: "Sharing", tone: "info" };
    case "directActive": return { label: snap.torState === "on" ? "Tor+Dir" : "Direct", tone: "warn" };
    case "torActive": return { label: "Tor", tone: "ok" };
    default:
      if (snap.offlineSessionEnforced) return { label: "Offline", tone: "neutral" };
      if (snap.torState === "on") return { label: "Tor", tone: "ok" };
      if (snap.torState === "starting") return { label: "Tor…", tone: "info" };
      if (snap.policyProfile === "localOnly") return { label: "Local", tone: "neutral" };
      return { label: "Tor off", tone: "neutral" };
  }
}

export function buildWavePath(samples: number[], width: number, midY: number, maxAmp: number, upward: boolean): { line: string; area: string } | null {
  if (samples.length < 2 || !samples.some((v) => v > 0)) return null;
  const stepX = width / (samples.length - 1);
  const pts = samples.map((v, i) => {
    const amp = v <= 0 ? 0 : Math.min(1, Math.max(0.14, Math.log10(1 + v / 128) / 4.8));
    return `${+(i * stepX).toFixed(2)},${+(upward ? midY - amp * maxAmp : midY + amp * maxAmp).toFixed(2)}`;
  });
  return { line: `M ${pts.join(" L ")}`, area: `M 0,${midY} L ${pts.join(" L ")} L ${width},${midY} Z` };
}

export function formatNetworkWatcherSnapshot(snap: NetworkTelemetrySnapshotDto): string {
  const socks = snap.externalSockets
    .map((s) => `${s.isTor ? "tor" : "direct"}:${s.processName}(${s.pid})->${s.remoteAddress}:${s.remotePort}`)
    .join(", ");
  return (
    `Cloak Network Watcher | policy=${snap.policyProfile} verdict=${snap.verdict} tor=${snap.torState} `
    + `live=up:${snap.uploadBps}B/s,down:${snap.downloadBps}B/s `
    + `torTotal=up:${snap.torTotalUploadBytes}B,down:${snap.torTotalDownloadBytes}B `
    + `directTotal=up:${snap.directTotalUploadBytes}B,down:${snap.directTotalDownloadBytes}B sockets=[${socks}]`
  );
}

export function leakAlertTitle(verdict: NetworkPolicyVerdict): string {
  if (verdict === "torOnlyDirectLeak") return "Direct Non-Tor Traffic Detected";
  if (verdict === "offlineSessionLeak") return "Outbound Traffic in Offline Mode";
  if (verdict === "localOnlyLeak") return "Unexpected Outbound Connection";
  return "Network Policy Alert";
}

export function leakAlertBadge(snap: NetworkTelemetrySnapshotDto): string {
  if (snap.verdict === "torOnlyDirectLeak") return "Tor Mode";
  if (snap.verdict === "offlineSessionLeak" || snap.offlineSessionEnforced) return "Offline";
  if (snap.verdict === "localOnlyLeak" || snap.policyProfile === "localOnly") return "Local Only";
  return "Watcher";
}

export function leakAlertMessage(snap: NetworkTelemetrySnapshotDto): string {
  const trimmed = snap.anomalyMessage?.trim();
  if (trimmed) return trimmed;
  if (snap.verdict === "torOnlyDirectLeak") {
    return "Direct non-Tor external network activity was observed while Anonymous Cloud (Tor) is active.";
  }
  if (snap.verdict === "offlineSessionLeak") {
    return "External network activity was observed while Offline Session is enabled.";
  }
  if (snap.verdict === "localOnlyLeak") {
    return "Unexpected external network activity was observed while Local PC only is enabled.";
  }
  return "Unexpected external network activity was observed by Cloak’s network watcher.";
}

export function buildLeakBugReportDraft(snap: NetworkTelemetrySnapshotDto): string {
  const mode = leakAlertBadge(snap);
  const title = leakAlertTitle(snap.verdict);
  const detail = leakAlertMessage(snap);
  const summary = formatNetworkWatcherSnapshot(snap);
  return [
    `Network Watcher Alert (${mode}) — ${title}`,
    "",
    "What happened:",
    detail,
    "",
    "Watcher snapshot:",
    summary,
    "",
    "What I was doing when this happened:",
    "",
  ].join("\n");
}
