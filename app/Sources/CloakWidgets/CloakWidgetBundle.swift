import AppKit
import AppIntents
import CloakControl
import SwiftUI
import WidgetKit

@main
struct CloakWidgetBundle: WidgetBundle {
    var body: some Widget {
        CloakPrivacyWidget(); CloakTorControl(); CloakCoverControl(); CloakNewChatControl()
    }
}

struct CloakTorControl: ControlWidget {
    static let kind = "sh.regents.cloak.control.tor"
    var body: some ControlWidgetConfiguration {
        StaticControlConfiguration(kind: Self.kind, provider: Provider()) { on in
            ControlWidgetToggle("Cloak", isOn: on, action: SetCloakRunningWidgetIntent()) {
                Label($0 ? "Running" : "Paused", systemImage: $0 ? "lock.shield.fill" : "lock.shield")
            }
        }.displayName("Cloak").description("Start or pause Cloak.")
    }
    struct Provider: ControlValueProvider {
        var previewValue: Bool { true }
        func currentValue() async throws -> Bool { WidgetBridge.readSnapshot().isActiveOrStarting }
    }
}

struct CloakCoverControl: ControlWidget {
    static let kind = "sh.regents.cloak.control.cover"
    var body: some ControlWidgetConfiguration {
        StaticControlConfiguration(kind: Self.kind, provider: Provider()) { on in
            ControlWidgetToggle("Cover Traffic", isOn: on, action: SetCoverTrafficWidgetIntent()) {
                Label($0 ? "On" : "Off", systemImage: "waveform.path")
            }
        }.displayName("Cover Traffic").description("Turn Cloak's cover traffic on or off.")
    }
    struct Provider: ControlValueProvider {
        var previewValue: Bool { true }
        func currentValue() async throws -> Bool { WidgetBridge.readSnapshot().coverEnabled }
    }
}

struct CloakNewChatControl: ControlWidget {
    static let kind = "sh.regents.cloak.control.newChat"
    var body: some ControlWidgetConfiguration {
        StaticControlConfiguration(kind: Self.kind) {
            ControlWidgetButton(action: OpenNewPrivateChatWidgetIntent()) { Label("New Chat", systemImage: "bubble.left.and.text.bubble.right") }
        }.displayName("New Chat").description("Open a new chat in Cloak.")
    }
}

enum CloakWidgetFocus: String, AppEnum {
    case privacy, anonV, serving
    static let typeDisplayRepresentation = TypeDisplayRepresentation(name: "Widget Focus")
    static let caseDisplayRepresentations: [CloakWidgetFocus: DisplayRepresentation] = [
        .privacy: DisplayRepresentation(title: "Status", subtitle: "Tor, cover traffic and mode"),
        .anonV: DisplayRepresentation(title: "Anon Deposit", subtitle: "Days left and Tor"),
        .serving: DisplayRepresentation(title: "Darkbloom Earn", subtitle: "Serving speed and health"),
    ]
}

struct CloakWidgetConfigIntent: WidgetConfigurationIntent {
    static let title: LocalizedStringResource = "Cloak Widget"
    static let description = IntentDescription("Choose what Cloak highlights on your desktop.")
    @Parameter(title: "Focus", default: .privacy) var focus: CloakWidgetFocus
    init() { self.focus = .privacy }
    init(focus: CloakWidgetFocus) { self.focus = focus }
}

private func dispatchCommand(_ cmd: WidgetCommand, openApp: Bool = true) async {
    let commandID = WidgetBridge.sendCommand(cmd)
    if openApp {
        let url = WidgetBridge.actionURL(for: cmd, id: commandID)
        await MainActor.run { _ = NSWorkspace.shared.open(url) }
    }
}

private func applyRunningToggle(_ running: Bool) async {
    var snap = WidgetBridge.readSnapshot()
    snap.phaseRaw = running ? "preparing" : "paused"
    snap.phaseTitle = running ? "Starting…" : "Paused"
    snap.updatedAt = .now
    WidgetBridge.writeSnapshot(snap)
    await dispatchCommand(running ? .start : .pause, openApp: running)
    WidgetCenter.shared.reloadAllTimelines()
    ControlCenter.shared.reloadAllControls()
}

struct SetCloakRunningWidgetIntent: SetValueIntent {
    static let title: LocalizedStringResource = "Toggle Cloak"
    @Parameter(title: "Running") var value: Bool
    init() { self.value = true }
    init(value: Bool) { self.value = value }
    func perform() async throws -> some IntentResult { await applyRunningToggle(value); return .result() }
}

struct SetCoverTrafficWidgetIntent: SetValueIntent {
    static let title: LocalizedStringResource = "Toggle Cover Traffic"
    @Parameter(title: "Cover Traffic") var value: Bool
    init() { self.value = true }
    init(value: Bool) { self.value = value }
    func perform() async throws -> some IntentResult {
        var snap = WidgetBridge.readSnapshot(); snap.coverEnabled = value; snap.updatedAt = .now
        WidgetBridge.writeSnapshot(snap); WidgetBridge.sendCommand(value ? .enableCover : .disableCover)
        WidgetCenter.shared.reloadAllTimelines(); ControlCenter.shared.reloadAllControls()
        return .result()
    }
}

struct OpenNewPrivateChatWidgetIntent: AppIntent {
    static let title: LocalizedStringResource = "New Chat"
    static let description = IntentDescription("Opens a new chat in Cloak.")
    func perform() async throws -> some IntentResult { await dispatchCommand(.newChat); return .result() }
}

struct OpenCloakFundsWidgetIntent: AppIntent {
    static let title: LocalizedStringResource = "Open Cloak Funds"
    func perform() async throws -> some IntentResult { await dispatchCommand(.openFunds); return .result() }
}

struct OpenCloakServingWidgetIntent: AppIntent {
    static let title: LocalizedStringResource = "Open Darkbloom Earn"
    func perform() async throws -> some IntentResult { await dispatchCommand(.openServing); return .result() }
}

struct ToggleCloakFromWidgetIntent: AppIntent {
    static let title: LocalizedStringResource = "Start or Pause Cloak"
    func perform() async throws -> some IntentResult { await applyRunningToggle(!WidgetBridge.readSnapshot().isActiveOrStarting); return .result() }
}

struct CloakPrivacyEntry: TimelineEntry { let date: Date; let snapshot: WidgetSnapshot; let focus: CloakWidgetFocus }

struct CloakPrivacyProvider: AppIntentTimelineProvider {
    func placeholder(in context: Context) -> CloakPrivacyEntry { CloakPrivacyEntry(date: .now, snapshot: .placeholder, focus: .privacy) }
    func snapshot(for configuration: CloakWidgetConfigIntent, in context: Context) async -> CloakPrivacyEntry {
        CloakPrivacyEntry(date: .now, snapshot: WidgetBridge.readSnapshot(), focus: configuration.focus)
    }
    func timeline(for configuration: CloakWidgetConfigIntent, in context: Context) async -> Timeline<CloakPrivacyEntry> {
        let next = Calendar.current.date(byAdding: .minute, value: 15, to: .now) ?? .now.addingTimeInterval(900)
        return Timeline(entries: [CloakPrivacyEntry(date: .now, snapshot: WidgetBridge.readSnapshot(), focus: configuration.focus)], policy: .after(next))
    }
    func recommendations() -> [AppIntentRecommendation<CloakWidgetConfigIntent>] {
        [(CloakWidgetFocus.privacy, "Status"), (.anonV, "Anon Deposit"), (.serving, "Darkbloom Earn")].map { AppIntentRecommendation(intent: CloakWidgetConfigIntent(focus: $0.0), description: $0.1) }
    }
}

struct CloakPrivacyWidget: Widget {
    static let kind = "sh.regents.cloak.widget.privacyPosture"
    private static var families: [WidgetFamily] {
        if #available(macOS 27.0, *) { return [.systemSmall, .systemMedium, .systemLarge, .systemExtraLargePortrait] }
        return [.systemSmall, .systemMedium, .systemLarge]
    }
    var body: some WidgetConfiguration {
        AppIntentConfiguration(kind: Self.kind, intent: CloakWidgetConfigIntent.self, provider: CloakPrivacyProvider()) {
            CloakPrivacyWidgetView(entry: $0).containerBackground(.fill.tertiary, for: .widget)
        }
        .configurationDisplayName("Cloak")
        .description("Cloak's status, Anon deposit or Darkbloom Earn.")
        .supportedFamilies(Self.families)
    }
}

private struct CloakPrivacyWidgetView: View {
    let entry: CloakPrivacyEntry
    @Environment(\.widgetFamily) private var family
    private var snap: WidgetSnapshot { entry.snapshot }
    private var statusColor: Color {
        switch snap.phaseRaw { case "running": .green; case "preparing", "stopping": .blue; case "needsAttention": .red; default: .orange }
    }
    private var statusText: String { (snap.isStarting ? snap.startStepTitle : nil) ?? snap.phaseTitle }
    private var headlineText: String {
        switch entry.focus {
        case .privacy: statusText
        case .anonV: snap.anonVExpiryDays.map { $0 == 0 ? "Expires today" : "\($0)d remaining" } ?? (snap.isRunning ? "No deposit" : statusText)
        case .serving: snap.servingActive == true ? (snap.servingTPS.map { "\($0.formatted(.number.precision(.fractionLength(1)))) tok/s" } ?? "Serving") : "Stopped"
        }
    }
    private var subtitleText: String {
        switch entry.focus { case .privacy: snap.modeLabel; case .anonV: "Anon Inference"; case .serving: snap.servingModel ?? "Darkbloom Earn" }
    }
    private var subtitleSymbol: String {
        switch entry.focus { case .privacy: snap.modeSymbol; case .anonV: "theatermasks"; case .serving: "server.rack" }
    }
    private var toggleLabel: some View { Label(snap.isActiveOrStarting ? "Pause" : "Start", systemImage: snap.isActiveOrStarting ? "pause.fill" : "play.fill") }

    var body: some View {
        switch family { case .systemSmall: smallView; case .systemMedium: mediumView; default: largeView }
    }

    private var smallView: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 6) {
                Image(systemName: "lock.shield.fill").font(.headline).foregroundStyle(statusColor)
                Text("Cloak").font(.headline); Spacer()
                Circle().fill(statusColor).frame(width: 7, height: 7)
            }
            VStack(alignment: .leading, spacing: 3) {
                Text(headlineText).font(.subheadline.weight(.semibold)).monospacedDigit().lineLimit(1)
                Label(subtitleText, systemImage: subtitleSymbol).font(.caption).foregroundStyle(.secondary).lineLimit(1)
            }
            Spacer(minLength: 0)
            HStack(spacing: 6) {
                if entry.focus == .anonV {
                    Button(intent: OpenCloakFundsWidgetIntent()) { Label("Funds", systemImage: "creditcard").font(.caption.weight(.semibold)).frame(maxWidth: .infinity) }.buttonStyle(.borderedProminent).controlSize(.small)
                } else if entry.focus == .serving {
                    Button(intent: OpenCloakServingWidgetIntent()) { Label("Open", systemImage: "server.rack").font(.caption.weight(.semibold)).frame(maxWidth: .infinity) }.buttonStyle(.borderedProminent).controlSize(.small)
                } else {
                    Button(intent: OpenNewPrivateChatWidgetIntent()) { Label("Chat", systemImage: "plus.bubble").font(.caption.weight(.semibold)).frame(maxWidth: .infinity) }.buttonStyle(.borderedProminent).controlSize(.small)
                }
                Button(intent: ToggleCloakFromWidgetIntent()) { toggleLabel.labelStyle(.iconOnly).font(.caption) }.buttonStyle(.bordered).controlSize(.small)
            }
        }.padding(2)
    }

    private var mediumView: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                Image(systemName: "lock.shield.fill").font(.title3).foregroundStyle(statusColor)
                VStack(alignment: .leading, spacing: 1) {
                    Text("Cloak").font(.headline)
                    Text(headlineText).font(.caption.weight(.medium)).foregroundStyle(.secondary).monospacedDigit()
                }
                Spacer()
                HStack(spacing: 6) {
                    Button(intent: ToggleCloakFromWidgetIntent()) { toggleLabel.font(.caption.weight(.medium)) }.buttonStyle(.bordered).controlSize(.small)
                    Button(intent: OpenNewPrivateChatWidgetIntent()) { Label("New Chat", systemImage: "plus.bubble").font(.caption.weight(.semibold)) }.buttonStyle(.borderedProminent).controlSize(.small)
                }
            }
            HStack(spacing: 6) {
                WidgetPill(symbol: subtitleSymbol, text: subtitleText, tint: .accentColor)
                if snap.isRunning { WidgetPill(symbol: "network.badge.shield.half.filled", text: snap.coverEnabled ? "Tor + Cover" : "Tor", tint: .green) }
                else if snap.localReady { WidgetPill(symbol: "laptopcomputer", text: "Offline Ready", tint: .green) }
                if let days = snap.anonVExpiryDays { WidgetPill(symbol: "clock", text: "\(days)d left", tint: days <= 7 ? .orange : .gray) }
                Spacer(minLength: 0)
            }
            Spacer(minLength: 0)
            footerLine("Zero telemetry · Sealed chats")
        }.padding(2)
    }

    private var largeView: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 10) {
                Image(systemName: "lock.shield.fill").font(.title2).foregroundStyle(statusColor)
                Text("Cloak").font(.headline); Spacer()
                WidgetPill(symbol: nil, text: statusText, tint: statusColor)
            }
            Divider().opacity(0.5)
            VStack(spacing: 8) {
                MetricRow(symbol: snap.modeSymbol, label: "Mode", value: snap.modeLabel, tint: .accentColor)
                MetricRow(symbol: "network.badge.shield.half.filled", label: "Network", value: snap.isRunning ? (snap.coverEnabled ? "Tor + Cover Traffic" : "Tor Connected") : (snap.localReady ? "Offline Ready" : "Paused"), tint: snap.isRunning || snap.localReady ? .green : .orange)
                MetricRow(symbol: "theatermasks", label: "Anon Deposit", value: snap.anonVExpiryDays.map { $0 == 0 ? "Expires today" : "\($0) days left" } ?? "Not active", tint: (snap.anonVExpiryDays ?? 99) <= 7 ? .orange : .gray)
                if snap.servingActive == true || entry.focus == .serving {
                    MetricRow(symbol: "server.rack", label: "Darkbloom Earn", value: servingSummary, tint: snap.servingActive == true ? .green : .gray)
                }
            }
            Spacer(minLength: 0)
            HStack(spacing: 8) {
                Button(intent: OpenNewPrivateChatWidgetIntent()) { Label("New Chat", systemImage: "plus.bubble").font(.callout.weight(.semibold)).frame(maxWidth: .infinity) }.buttonStyle(.borderedProminent).controlSize(.regular)
                Button(intent: OpenCloakFundsWidgetIntent()) { Label("Funds", systemImage: "creditcard").font(.callout.weight(.medium)) }.buttonStyle(.bordered).controlSize(.regular)
                Button(intent: ToggleCloakFromWidgetIntent()) { toggleLabel.labelStyle(.iconOnly) }.buttonStyle(.bordered).controlSize(.regular)
            }
            footerLine("Zero telemetry · Local prompt rewriting · Sealed chats")
        }.padding(4)
    }

    private func footerLine(_ text: String) -> some View {
        HStack(spacing: 6) {
            Image(systemName: "checkmark.shield.fill").font(.caption2).foregroundStyle(.green)
            Text(text).font(.caption2).foregroundStyle(.secondary).lineLimit(1)
        }
    }

    private var servingSummary: String {
        guard snap.servingActive == true else { return "Stopped" }
        let parts = [snap.servingTPS.map { "\($0.formatted(.number.precision(.fractionLength(1)))) tok/s" }, snap.servingRequests.map { "\($0.formatted()) req" }].compactMap { $0 }
        return parts.isEmpty ? "Serving" : parts.joined(separator: " · ")
    }
}

private struct MetricRow: View {
    let symbol: String; let label: String; let value: String; let tint: Color
    var body: some View {
        HStack(spacing: 10) {
            Image(systemName: symbol).font(.callout).foregroundStyle(tint).frame(width: 20, alignment: .center)
            Text(label).font(.callout).foregroundStyle(.secondary)
            Spacer(minLength: 4)
            Text(value).font(.callout.weight(.medium)).monospacedDigit().lineLimit(1)
        }
        .padding(.horizontal, 10).padding(.vertical, 8)
        .background(Color.primary.opacity(0.05), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
    }
}

private struct WidgetPill: View {
    let symbol: String?; let text: String; let tint: Color
    @Environment(\.colorScheme) private var scheme
    var body: some View {
        HStack(spacing: 4) {
            if let symbol { Image(systemName: symbol).imageScale(.small) }
            Text(text).lineLimit(1)
        }
        .font(.caption2.weight(.medium))
        .foregroundStyle(tint.mix(with: scheme == .dark ? .white : .black, by: scheme == .dark ? 0.25 : 0.38))
        .padding(.horizontal, 8).padding(.vertical, 3)
        .background(tint.opacity(scheme == .dark ? 0.22 : 0.14), in: Capsule())
        .fixedSize()
    }
}
