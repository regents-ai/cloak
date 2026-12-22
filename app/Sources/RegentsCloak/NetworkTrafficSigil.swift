import AppKit
import CloakChat
import CloakSupervisor
import SwiftUI

/// Compact live network traffic sigil + dual-channel upload/download wave for top bars across Cloak.
struct NetworkTrafficSigil: View {
    var monitor: NetworkTrafficMonitor = Launch.networkMonitor
    var compact: Bool = false
    var inToolbar: Bool = false
    @State private var showingInspector = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    private var snap: NetworkTrafficMonitor.Snapshot { monitor.snapshot }

    private var badge: (icon: String, label: String, color: Color) {
        if !snap.watcherActive && !snap.verdict.isAnomaly {
            return ("antenna.radiowaves.left.and.right.slash", "Watcher off", .secondary)
        }
        return switch snap.verdict {
        case .localOnlyLeak: ("exclamationmark.shield.fill", "Leak!", .red)
        case .offlineSessionLeak: ("exclamationmark.shield.fill", "Offline!", .red)
        case .torOnlyDirectLeak: ("exclamationmark.shield.fill", "Direct!", .red)
        case .authorizedProvisioning: ("arrow.down.circle.fill", "Download", .blue)
        case .authorizedP2pTransfer: ("arrow.down.circle.fill", "P2P DL", .blue)
        case .authorizedModelSharing: ("arrow.up.arrow.down.circle.fill", "Sharing", .teal)
        case .directActive: (snap.torState == .on ? "network.badge.shield.half.filled" : "network", snap.torState == .on ? "Tor+Dir" : "Direct", .orange)
        case .torActive: ("lock.shield.fill", "Tor", .green)
        case .quiet:
            if snap.offlineSessionEnforced { ("airplane.circle", "Offline", .secondary) }
            else if snap.torState == .on { ("lock.shield", "Tor", .green) }
            else if snap.torState == .starting { ("network", "Tor…", .blue) }
            else if snap.policyRaw == "localOnly" { ("lock.laptopcomputer", "Local", .secondary) }
            else { ("network", "Tor off", .secondary) }
        }
    }

    var body: some View {
        let info = badge
        Button { showingInspector.toggle() } label: {
            ViewThatFits(in: .horizontal) {
                sigilPill(info: info, showWave: !compact, showRate: true)
                sigilPill(info: info, showWave: false, showRate: true)
                sigilPill(info: info, showWave: false, showRate: false)
            }
        }
        .buttonStyle(.tactile(Capsule(), pressScale: 0.96, hoverOpacity: 0.08))
        .popover(isPresented: $showingInspector, arrowEdge: .bottom) {
            NetworkTrafficInspectorPopover(
                snapshot: snap,
                onOpenSecuritySettings: {
                    showingInspector = false
                    AppDelegate.current?.showSettings(on: .general)
                },
                onReportBug: {
                    showingInspector = false
                    FeedbackBugReportRouter.shared.openBugReport(
                        prefillText: Self.leakBugReportDraft(for: snap)
                    )
                }
            )
        }
        .tip(snap.anomalyMessage ?? "Live OS network watcher · \(info.label) · ↑ \(Self.compactRate(snap.uploadBps)) · ↓ \(Self.compactRate(snap.downloadBps)). Click to inspect.")
        .accessibilityLabel("Live network watcher: \(info.label), upload \(Self.compactRate(snap.uploadBps)), download \(Self.compactRate(snap.downloadBps))")
    }

    @ViewBuilder
    private func sigilPill(info: (icon: String, label: String, color: Color), showWave: Bool, showRate: Bool) -> some View {
        let content = HStack(spacing: 6) {
            HStack(spacing: 3) {
                Image(systemName: info.icon)
                    .font(.system(size: 10.5, weight: .semibold))
                    .foregroundStyle(info.color)
                    .frame(width: 12, alignment: .center)
                    .accessibilityHidden(true)
                Text(info.label)
                    .font(.caption2.weight(.semibold))
                    .foregroundStyle(snap.verdict.isAnomaly ? .red : .primary)
                    .lineLimit(1)
            }
            if showWave {
                LiveDualWaveCanvas(txHistory: snap.txHistory, rxHistory: snap.rxHistory, isAnomaly: snap.verdict.isAnomaly, reduceMotion: reduceMotion)
                    .frame(width: 38, height: 15)
                    .accessibilityHidden(true)
            }
            if showRate {
                let upColor: Color = snap.uploadBps > 0 ? (snap.verdict.isAnomaly ? .red : .orange) : .secondary
                let downColor: Color = snap.downloadBps > 0 ? (snap.verdict.isAnomaly ? .red : .green) : .secondary
                HStack(spacing: 4) {
                    rateSlot("↑\(Self.compactRate(snap.uploadBps))", placeholder: "↑999K", color: upColor)
                    rateSlot("↓\(Self.compactRate(snap.downloadBps))", placeholder: "↓999K", color: downColor)
                }
                .font(.system(size: 10, weight: .medium, design: .monospaced))
                .monospacedDigit()
                .lineLimit(1)
            }
        }
        .fixedSize(horizontal: true, vertical: false)
        .padding(.horizontal, inToolbar ? 6 : 9).padding(.vertical, inToolbar ? 2 : 4)
        .contentShape(Capsule())
        if inToolbar { content } else {
            content
                .background(snap.verdict.isAnomaly ? Color.red.opacity(0.14) : Color.primary.opacity(0.06), in: Capsule())
                .overlay(Capsule().strokeBorder(snap.verdict.isAnomaly ? Color.red.opacity(0.35) : .clear, lineWidth: 0.75))
        }
    }

    private func rateSlot(_ text: String, placeholder: String, color: Color) -> some View {
        ZStack(alignment: .trailing) {
            Text(placeholder).hidden().accessibilityHidden(true)
            Text(text).foregroundStyle(color)
        }
    }

    static func compactRate(_ bps: UInt64) -> String {
        if bps == 0 { return "0" }
        if bps < 1_000 { return "\(bps)B" }
        let kb = Double(bps) / 1_024.0
        if kb < 999.5 { return kb < 9.95 ? String(format: "%.1fK", kb) : "\(Int(kb.rounded()))K" }
        let mb = kb / 1_024.0
        if mb < 999.5 { return mb < 9.95 ? String(format: "%.1fM", mb) : "\(Int(mb.rounded()))M" }
        let gb = mb / 1_024.0
        return gb < 9.95 ? String(format: "%.1fG", gb) : "\(Int(gb.rounded()))G"
    }
    static func compactBytes(_ bytes: UInt64) -> String { CloakByteFormat.string(bytes) }

    static func snapshotSummary(_ snapshot: NetworkTrafficMonitor.Snapshot) -> String {
        let socks = snapshot.externalSockets.map {
            "\($0.isTor ? "tor" : "direct"):\($0.processName)(\($0.pid))->\($0.remoteAddress):\($0.remotePort)"
        }.joined(separator: ", ")
        let live = "up:\(snapshot.uploadBps)B/s,down:\(snapshot.downloadBps)B/s"
        let tor = "up:\(snapshot.torTotalUploadBytes)B,down:\(snapshot.torTotalDownloadBytes)B"
        let direct = "up:\(snapshot.directTotalUploadBytes)B,down:\(snapshot.directTotalDownloadBytes)B"
        return "Cloak Network Watcher | policy=\(snapshot.policyRaw) verdict=\(snapshot.verdict.rawValue) "
            + "tor=\(snapshot.torState.rawValue) live=\(live) torTotal=\(tor) directTotal=\(direct) sockets=[\(socks)]"
    }

    static func leakAlertTitle(for verdict: NetworkTrafficMonitor.PolicyVerdict) -> String {
        switch verdict {
        case .torOnlyDirectLeak: "Direct Non-Tor Traffic Detected"
        case .offlineSessionLeak: "Outbound Traffic in Offline Mode"
        case .localOnlyLeak: "Unexpected Outbound Connection"
        default: "Network Policy Alert"
        }
    }

    static func leakAlertBadge(for snapshot: NetworkTrafficMonitor.Snapshot) -> String {
        switch snapshot.verdict {
        case .torOnlyDirectLeak: "Tor Mode"
        case .offlineSessionLeak: "Offline"
        case .localOnlyLeak: "Local Only"
        default: snapshot.offlineSessionEnforced ? "Offline" : "Watcher"
        }
    }

    static func leakAlertBody(for snapshot: NetworkTrafficMonitor.Snapshot) -> String {
        if let msg = snapshot.anomalyMessage, !msg.isEmpty { return msg }
        switch snapshot.verdict {
        case .torOnlyDirectLeak:
            return "Direct non-Tor external network activity was observed while Tor-only mode is active."
        case .offlineSessionLeak:
            return "External network activity was observed while Offline Session is enabled."
        case .localOnlyLeak:
            return "Unexpected external network activity was observed while Local Only is enabled."
        default:
            return "Unexpected external network activity was observed by Cloak's network watcher."
        }
    }

    static func leakBugReportDraft(for snapshot: NetworkTrafficMonitor.Snapshot) -> String {
        let mode = leakAlertBadge(for: snapshot)
        let title = leakAlertTitle(for: snapshot.verdict)
        let detail = leakAlertBody(for: snapshot)
        let summary = snapshotSummary(snapshot)
        return """
        Network Watcher Alert (\(mode)) — \(title)

        What happened:
        \(detail)

        Watcher snapshot:
        \(summary)

        What I was doing when this happened:
        """
    }
}

struct NetworkTrafficTopStrip: View {
    let title: String
    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 10) {
                CloakBackButton()
                Text(title).font(.callout.weight(.semibold)).foregroundStyle(.secondary).lineLimit(1)
                Spacer(minLength: 8)
                RegentsAgentsButton()
                NetworkTrafficSigil()
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 8)
            .background(.bar)
            Divider()
        }
    }
}

private struct LiveDualWaveCanvas: View {
    let txHistory, rxHistory: [UInt64]; let isAnomaly, reduceMotion: Bool
    var body: some View {
        Canvas { ctx, size in
            let midY = size.height / 2; var axis = Path(); axis.move(to: CGPoint(x: 0, y: midY)); axis.addLine(to: CGPoint(x: size.width, y: midY))
            ctx.stroke(axis, with: .color(.primary.opacity(0.18)), lineWidth: 0.6)
            let n = min(txHistory.count, rxHistory.count); guard n > 1 else { return }
            let txColor: Color = isAnomaly ? .red : .orange, rxColor: Color = isAnomaly ? .red : .green, maxAmp = midY - 1.2, stepX = size.width / CGFloat(n - 1)
            if reduceMotion {
                let barW = max(1.5, (size.width / CGFloat(n)) - 0.8)
                for i in 0..<n {
                    let x = CGFloat(i) * (size.width / CGFloat(n)), up = Self.norm(txHistory[i]) * maxAmp, dn = Self.norm(rxHistory[i]) * maxAmp
                    if up > 0.3 { ctx.fill(Path(CGRect(x: x, y: midY - up, width: barW, height: up)), with: .color(txColor.opacity(0.85))) }
                    if dn > 0.3 { ctx.fill(Path(CGRect(x: x, y: midY, width: barW, height: dn)), with: .color(rxColor.opacity(0.85))) }
                }
                return
            }
            func drawWave(_ samples: [UInt64], upward: Bool, color: Color) {
                guard samples.contains(where: { $0 > 0 }) else { return }
                var line = Path(), fill = Path(); fill.move(to: CGPoint(x: 0, y: midY))
                for i in 0..<n {
                    let pt = CGPoint(x: CGFloat(i) * stepX, y: upward ? (midY - Self.norm(samples[i]) * maxAmp) : (midY + Self.norm(samples[i]) * maxAmp))
                    if i == 0 { line.move(to: pt) } else { line.addLine(to: pt) }; fill.addLine(to: pt)
                }
                fill.addLine(to: CGPoint(x: size.width, y: midY)); fill.closeSubpath()
                ctx.fill(fill, with: .color(color.opacity(0.22)))
                ctx.stroke(line, with: .color(color), style: StrokeStyle(lineWidth: 1.25, lineCap: .round, lineJoin: .round))
            }
            drawWave(txHistory, upward: true, color: txColor); drawWave(rxHistory, upward: false, color: rxColor)
        }
    }
    nonisolated private static func norm(_ bps: UInt64) -> CGFloat { bps == 0 ? 0 : CGFloat(min(1.0, max(0.14, log10(1.0 + Double(bps) / 128.0) / 4.8))) }
}

struct TorControlButton: View {
    var supervisor: Supervisor = Launch.supervisor
    var settings: AppSettings = .standard
    var overrideRunning: Bool? = nil
    var overrideLocalOnly: Bool? = nil
    var body: some View {
        let offline = overrideLocalOnly == nil && settings.offlineSessionEnforced
        let localOnly = overrideLocalOnly ?? (settings.effectiveSecurityProfile == .localOnly)
        let preparing = overrideRunning == nil && supervisor.phase.state == .preparing
        let running = overrideRunning ?? (supervisor.phase.state == .running || supervisor.torSocket != nil)
        let disabledTip = offline ? "Strict Offline Session is active — Tor is paused." : "Tor is disabled in Local-only mode."
        if preparing {
            Button { _ = supervisor.send(.pause) } label: { HStack(spacing: 4) { ProgressView().controlSize(.mini); Text("Stop Tor") } }
                .controlSize(.small).fixedSize().disabled(localOnly).tip(localOnly ? disabledTip : "Tor is starting… Click to stop.")
        } else if running {
            Button("Stop Tor") { _ = supervisor.send(.pause) }
                .controlSize(.small).fixedSize().disabled(localOnly).tip(localOnly ? disabledTip : "Stop Cloak's managed Tor proxy.")
        } else {
            Button("Start Tor") { _ = supervisor.send(.start) }
                .buttonStyle(.cloakProminent).controlSize(.small).fixedSize().disabled(localOnly)
                .tip(localOnly ? disabledTip : "Start Cloak's managed Tor proxy.")
        }
    }
}

struct InlineStartTorBanner: View {
    let message: String
    var supervisor: Supervisor = Launch.supervisor
    var settings: AppSettings = .standard
    var body: some View {
        HStack(spacing: 8) {
            Image(systemName: "network.slash").foregroundStyle(.orange).accessibilityHidden(true)
            Text(supervisor.phase.state == .preparing ? "Starting Cloak's Tor proxy…" : message)
                .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 8)
            TorControlButton(supervisor: supervisor, settings: settings)
        }
    }
}

struct NetworkTrafficInspectorPopover: View {
    let snapshot: NetworkTrafficMonitor.Snapshot
    let onOpenSecuritySettings: () -> Void
    var onReportBug: (() -> Void)? = nil
    var supervisor: Supervisor = Launch.supervisor
    var settings: AppSettings = .standard
    var overrideTorRunning: Bool? = nil
    var overrideLocalOnly: Bool? = nil
    @State private var copied = false
    private var policyLabel: String {
        let base = SecurityProfile(rawValue: snapshot.policyRaw)?.title ?? "All modes"
        return snapshot.offlineSessionEnforced ? "\(base) · Offline" : base
    }
    private var verdictText: String {
        if !snapshot.watcherActive && !snapshot.verdict.isAnomaly {
            return "Monitoring unavailable or starting — external traffic cannot be verified yet."
        }
        switch snapshot.verdict {
        case .quiet:
            if snapshot.offlineSessionEnforced { return "Offline session active — no external traffic observed from monitored Cloak processes." }
            return snapshot.policyRaw == "localOnly"
                ? "No external traffic observed from monitored Cloak processes during this interval (loopback excluded)."
                : "Watching Cloak’s process tree — no external traffic observed right now."
        case .authorizedProvisioning: return "Authorized model or offline-data download in progress (All modes)."
        case .authorizedP2pTransfer: return "Authorized peer-to-peer model download in progress (verified-first, upload disabled; All modes)."
        case .authorizedModelSharing: return "Authorized public model sharing active under user grant and QoS budget (All modes)."
        case .torActive: return "External traffic is routed through Tor."
        case .directActive: return "Direct HTTPS traffic active (permitted under All modes)."
        case .localOnlyLeak, .torOnlyDirectLeak, .offlineSessionLeak: return snapshot.anomalyMessage ?? "Policy mismatch detected."
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                VStack(alignment: .leading, spacing: 1) {
                    Text("Live Network Watcher").font(.headline)
                    Text(snapshot.watcherActive ? "In-process macOS socket monitor" : "Monitoring unavailable or starting…").font(.caption2).foregroundStyle(.secondary)
                }
                Spacer()
                Text(policyLabel).font(.caption2.weight(.semibold)).padding(.horizontal, 7).padding(.vertical, 2).background(Color.primary.opacity(0.08), in: Capsule())
            }
            if let msg = snapshot.anomalyMessage {
                VStack(alignment: .leading, spacing: 8) {
                    HStack(alignment: .top, spacing: 6) {
                        Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(.red)
                        Text(msg).font(.caption).fixedSize(horizontal: false, vertical: true)
                    }
                    if let onReportBug {
                        Button(action: onReportBug) {
                            Label("Report Bug…", systemImage: "ladybug.fill")
                        }
                        .controlSize(.small)
                        .buttonStyle(.cloakProminent)
                    }
                }
                .padding(8)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(Color.red.opacity(0.12), in: RoundedRectangle(cornerRadius: 8))
            } else {
                let unavailable = !snapshot.watcherActive && !snapshot.verdict.isAnomaly
                HStack(spacing: 6) {
                    Image(systemName: unavailable ? "exclamationmark.triangle.fill" : (snapshot.torState == .on ? "lock.shield.fill" : "checkmark.circle.fill"))
                        .foregroundStyle(unavailable ? .orange : (snapshot.verdict == .directActive ? .orange : .green))
                    Text(verdictText).font(.caption).foregroundStyle(.secondary)
                }
            }
            Divider()
            VStack(spacing: 5) {
                metricRow("Live rate", "↑ \(NetworkTrafficSigil.compactRate(snapshot.uploadBps))/s   ↓ \(NetworkTrafficSigil.compactRate(snapshot.downloadBps))/s")
                metricRow("Via Tor", "↑ \(NetworkTrafficSigil.compactBytes(snapshot.torTotalUploadBytes))   ↓ \(NetworkTrafficSigil.compactBytes(snapshot.torTotalDownloadBytes))", .green)
                metricRow("Direct (non-Tor)", "↑ \(NetworkTrafficSigil.compactBytes(snapshot.directTotalUploadBytes))   ↓ \(NetworkTrafficSigil.compactBytes(snapshot.directTotalDownloadBytes))", snapshot.directTotalUploadBytes + snapshot.directTotalDownloadBytes > 0 ? .orange : .secondary)
                HStack(spacing: 8) {
                    VStack(alignment: .leading, spacing: 1) {
                        Text("Tor circuits").font(.caption).foregroundStyle(.secondary)
                        Text("Cloud: \(snapshot.cloudTorRunning ? "On" : "Off") · Funds: \(snapshot.walletTorRunning ? "On" : "Off")")
                            .font(.system(size: 11, design: .monospaced)).monospacedDigit()
                    }
                    Spacer(minLength: 8)
                    TorControlButton(supervisor: supervisor, settings: settings, overrideRunning: overrideTorRunning, overrideLocalOnly: overrideLocalOnly)
                }
            }
            if !snapshot.externalSockets.isEmpty {
                Divider()
                Text("Active external sockets (\(snapshot.externalSockets.count))").font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                VStack(alignment: .leading, spacing: 3) {
                    ForEach(snapshot.externalSockets.prefix(6)) { s in
                        HStack(spacing: 6) {
                            Text(s.isTor ? "Tor" : "Direct").font(.caption2.weight(.semibold)).foregroundStyle(s.isTor ? .green : (snapshot.policyRaw == "privateCloud" ? .orange : .red)).frame(width: 36, alignment: .leading)
                            Text("\(s.processName) → \(s.remoteAddress):\(s.remotePort)").font(.system(size: 10.5, design: .monospaced)).lineLimit(1).truncationMode(.middle)
                        }
                    }
                }
            } else if !snapshot.processes.isEmpty {
                Divider()
                Text("Watched processes").font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                ForEach(snapshot.processes.prefix(5)) { p in
                    HStack {
                        Text("\(p.name)\(p.isTor ? " (Tor)" : "")").font(.caption).lineLimit(1); Spacer()
                        Text("↑\(NetworkTrafficSigil.compactBytes(p.totalUpload)) ↓\(NetworkTrafficSigil.compactBytes(p.totalDownload))").font(.system(size: 10.5, design: .monospaced)).monospacedDigit().foregroundStyle(.secondary)
                    }
                }
            }
            Divider()
            HStack {
                Button(copied ? "Copied" : "Copy snapshot") { copySnapshot() }.controlSize(.small); Spacer()
                Button("Security Settings…", action: onOpenSecuritySettings).controlSize(.small)
            }
        }.padding(14).frame(width: 336)
    }

    private func metricRow(_ label: String, _ value: String, _ tint: Color = .primary) -> some View {
        HStack { Text(label).font(.caption).foregroundStyle(.secondary); Spacer(); Text(value).font(.system(size: 11, design: .monospaced)).monospacedDigit().foregroundStyle(tint) }
    }
    private func copySnapshot() {
        _ = Clipboard.copy(NetworkTrafficSigil.snapshotSummary(snapshot))
        copied = true
    }
}
