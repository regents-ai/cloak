import CloakChat
import CloakDoor
import SwiftUI

/// Unified Activity & AI Usage view inside Local AI & Data.
struct ActivityDashboardView: View {
    let door: Door
    let settings: AppSettings
    let openPermissions: @MainActor () -> Void
    let openConnectedApps: @MainActor () -> Void

    private enum Filter: String, CaseIterable, Identifiable {
        case all = "All"
        case contextAPI = "Context API"
        case firewallCloud = "Firewall"
        case blocked = "Blocked"
        case spend = "Spend"
        var id: Self { self }
    }

    @State private var filter: Filter = .all
    @State private var showingFirewallTest = false
    @State private var handledFirewallTestToken: UInt64 = 0
    @State private var inspectingReceipt: SentCloudReceipt?
    @State private var cachedSummary: ActivityDashboardSummary?

    private struct SummaryKey: Equatable {
        let appCount, reqCount, auditCount, grantCount: Int
        let lastReqID, lastAuditID: UUID?
        let spendSnapshot: SpendSnapshot
        let route: Door.MacRoute
    }

    private var summaryKey: SummaryKey {
        SummaryKey(
            appCount: door.apps.count, reqCount: door.requests.count,
            auditCount: door.permissionCenter.auditLog.count, grantCount: door.permissionCenter.activeGrants.count,
            lastReqID: door.requests.last?.id, lastAuditID: door.permissionCenter.auditLog.last?.id,
            spendSnapshot: door.spendSnapshot, route: settings.doorPayment.macRoute)
    }

    private var summary: ActivityDashboardSummary { cachedSummary ?? buildSummary() }

    private func buildSummary() -> ActivityDashboardSummary {
        ActivityDashboardSummary.build(
            apps: door.apps,
            requests: door.requests,
            auditEvents: door.permissionCenter.auditLog,
            activeGrants: door.permissionCenter.activeGrants,
            spendSnapshot: door.spendSnapshot,
            defaultRoute: settings.doorPayment.macRoute
        )
    }

    private var filteredTimeline: [ActivityTimelineEvent] {
        switch filter {
        case .all: summary.timeline
        case .contextAPI: summary.timeline.filter { $0.category == .contextAPI }
        case .firewallCloud: summary.timeline.filter { $0.category == .firewallCloud }
        case .blocked: summary.timeline.filter { $0.category == .blocked }
        case .spend: summary.timeline.filter { $0.category == .spend }
        }
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 18) {
                headerRow
                MetricHairlineStrip(items: [
                    MetricStripItem("Requests", value: "\(summary.totalRequests)", detail: "\(summary.localRequests) local · \(summary.cloudRequests) cloud"),
                    MetricStripItem("Firewall", value: "\(summary.totalEntitiesMasked) masked", detail: "\(summary.totalSecretsBlocked) blocked · \(summary.totalPlaceholdersRestored) restored"),
                    MetricStripItem("Context API", value: "\(summary.contextAllowedCount) allowed", detail: "\(summary.contextDeniedCount) denied · \(summary.activeGrantCount) active grants"),
                    MetricStripItem("Spend", value: ArcUSDC(microUnits: summary.spendTodayMicroUSD).formattedUSD, detail: "Today · \(ArcUSDC(microUnits: summary.spendMonthMicroUSD).formattedUSD) this month"),
                ])
                if let corruption = summary.ledgerCorruption {
                    InlineNoticeBanner(
                        text: corruption.reason,
                        title: "Spend ledger quarantined (spending paused)",
                        tone: .blocked
                    ) {
                        Button("Open Connected Apps", action: openConnectedApps).controlSize(.small)
                    }
                }
                perAppSection
                timelineSection
            }
            .padding(18)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .task {
            await door.load()
            await door.refreshSpendSnapshot()
            cachedSummary = buildSummary()
        }
        .onChange(of: summaryKey) { _, _ in cachedSummary = buildSummary() }
        .onAppear { openFirewallTestIfRequested() }
        .onChange(of: ArrivalCueStore.shared.firewallTestToken) { _, _ in openFirewallTestIfRequested() }
        .sheet(item: $inspectingReceipt) { receipt in
            SentCloudReceiptSheet(receipt: receipt) { inspectingReceipt = nil }
        }
        .sheet(isPresented: $showingFirewallTest) {
            FirewallTestSheet(
                settings: settings,
                onOpenFirewallSettings: {
                    showingFirewallTest = false
                    AppDelegate.current?.showFirewallRules()
                },
                onClose: { showingFirewallTest = false }
            )
        }
    }

    private func openFirewallTestIfRequested() {
        let store = ArrivalCueStore.shared
        guard store.hasFreshFirewallTestRequest(since: handledFirewallTestToken) else { return }
        handledFirewallTestToken = store.firewallTestToken
        showingFirewallTest = true
    }

    private var headerRow: some View {
        HStack(alignment: .center, spacing: 10) {
            HStack(spacing: 8) {
                Text("Activity").font(.title.weight(.semibold))
                if !settings.doorBlockSecrets {
                    StatusPill("Firewall off", .attention)
                } else if summary.ledgerCorruption != nil {
                    StatusPill("Spending paused", .blocked)
                } else if summary.totalSecretsBlocked > 0 {
                    StatusPill("\(summary.totalSecretsBlocked) blocked", .attention, symbol: "shield.checkmark.fill")
                }
            }
            Spacer()
            Button("Test firewall…") { showingFirewallTest = true }
                .buttonStyle(.borderedProminent)
                .arrivalPulse(.activityTimeline, cornerRadius: 7)
                .tip("Run an interactive local test of secret blocking and PII masking with zero network traffic.")
            Button("Permissions", action: openPermissions)
        }
    }

    private var perAppSection: some View {
        SectionGroup(title: "Connected Agents") {
            Button("Manage Apps…", action: openConnectedApps).controlSize(.small)
        } content: {
            if summary.appSummaries.isEmpty {
                Text("No connected agents yet. Connect Claude Code, Antigravity, ChatGPT, OpenCode, Goose, or Hermes to track usage, permissions, and disclosures here.")
                    .font(.caption).foregroundStyle(.secondary)
            } else {
                VStack(spacing: 0) {
                    ForEach(Array(summary.appSummaries.enumerated()), id: \.element.id) { idx, app in
                        if idx > 0 { Divider() }
                        HStack(spacing: 10) {
                            VStack(alignment: .leading, spacing: 2) {
                                HStack(spacing: 6) {
                                    Text(app.appName).font(.callout.weight(.semibold))
                                    if app.isPaused {
                                        StatusPill("Paused", .attention)
                                    } else {
                                        Text(app.routeLabel).font(.caption).foregroundStyle(.secondary)
                                    }
                                    if app.activeGrantCount > 0 {
                                        Text("· \(app.activeGrantCount) \(app.activeGrantCount == 1 ? "grant" : "grants")")
                                            .font(.caption).foregroundStyle(.secondary)
                                    }
                                }
                                Text("\(app.totalRequests) requests (\(app.localRequests) local, \(app.cloudRequests) cloud) · \(app.entitiesMasked) masked · \(app.secretsBlocked) blocked · Context API: \(app.contextAllowed) ok / \(app.contextDenied) denied")
                                    .font(.caption2).foregroundStyle(.secondary)
                            }
                            Spacer()
                            VStack(alignment: .trailing, spacing: 2) {
                                Text(ArcUSDC(microUnits: app.spentTodayMicroUSD).formattedUSD).font(.callout.monospacedDigit().weight(.medium))
                                Text("today").font(.caption2).foregroundStyle(.tertiary)
                            }
                        }
                        .padding(.vertical, 8)
                    }
                }
            }
        }
    }

    private var timelineSection: some View {
        SectionGroup(title: "Timeline") {
            Picker("Timeline filter", selection: $filter) {
                ForEach(Filter.allCases) { item in Text(item.rawValue).tag(item) }
            }
            .pickerStyle(.segmented).labelsHidden().controlSize(.small).fixedSize(horizontal: true, vertical: false)
        } content: {
            if filteredTimeline.isEmpty {
                Text("No events recorded for this filter yet. Outbound requests stay in memory only, and Context API audit entries never store raw prompt or file text.")
                    .font(.caption).foregroundStyle(.secondary)
            } else {
                VStack(spacing: 0) {
                    ForEach(Array(filteredTimeline.prefix(60).enumerated()), id: \.element.id) { idx, event in
                        if idx > 0 { Divider() }
                        HStack(alignment: .top, spacing: 8) {
                            StatusPill(event.badgeLabel, pillTone(for: event.badgeTone))
                            VStack(alignment: .leading, spacing: 2) {
                                Text("\(event.appName) · \(event.title)").font(.caption.weight(.semibold))
                                Text(event.detail).font(.caption2).foregroundStyle(.secondary)
                            }
                            Spacer()
                            if event.hasReceipt, let reqID = event.requestID {
                                let liveReceipt = door.requests.first(where: { $0.id == reqID })?.sentReceipt
                                Button("Receipt") {
                                    if let liveReceipt { inspectingReceipt = liveReceipt }
                                }
                                .controlSize(.mini).disabled(liveReceipt == nil)
                                .tip(liveReceipt == nil ? "This receipt is no longer in memory." : "Inspect exact outbound request and proof.")
                            }
                            Text(event.timestamp.formatted(date: .omitted, time: .shortened))
                                .font(.caption2.monospacedDigit()).foregroundStyle(.tertiary)
                        }
                        .padding(.vertical, 7)
                    }
                }
            }
        }
    }

    private func pillTone(for tone: ActivityTimelineEvent.StatusTone) -> Tone {
        switch tone { case .ready: .ready; case .attention: .attention; case .blocked: .blocked; case .neutral: .off }
    }
}

struct FirewallTestSheet: View {
    let settings: AppSettings
    let onOpenFirewallSettings: () -> Void
    let onClose: () -> Void

    @State private var inputText = SecretFirewallDemo.SamplePreset.stripeAndAWS.text
    @State private var useActivePolicy = true
    @State private var report: SecretFirewallDemoReport?
    @State private var runCount = 0
    @State private var running = false
    @State private var flashResult = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        ActionSheetChrome(
            title: "Firewall Test",
            subtitle: "Runs locally in memory on this Mac — 0 bytes ever leave the network.",
            symbol: "shield.lefthalf.filled", symbolTint: .accentColor, width: 560
        ) {
            VStack(alignment: .leading, spacing: 12) {
                HStack(spacing: 8) {
                    StatusPill(settings.firewallLevel.title, .off)
                    StatusPill(settings.doorBlockSecrets ? "Block secrets: On" : "Block secrets: Off", settings.doorBlockSecrets ? .ready : .blocked)
                    StatusPill(settings.doorMaskEntities ? "Mask details: On" : "Mask details: Off", settings.doorMaskEntities ? .ready : .attention)
                    Spacer(minLength: 4)
                    Button("Firewall Settings…", action: onOpenFirewallSettings)
                        .controlSize(.small)
                        .tip("Change secret blocking, masking, and private words in Settings → Connected Apps.")
                }

                VStack(alignment: .leading, spacing: 6) {
                    HStack(spacing: 6) {
                        Text("Test payload").font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                        Spacer()
                        ForEach(SecretFirewallDemo.SamplePreset.allCases) { preset in
                            Button(preset.rawValue) { inputText = preset.text; runTest() }
                                .buttonStyle(.bordered).controlSize(.mini)
                        }
                    }
                    TextEditor(text: $inputText)
                        .font(.caption.monospaced()).frame(minHeight: 58, maxHeight: 84).padding(6)
                        .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 8))
                        .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(.separator))
                    Toggle("Test against my live Firewall Rules (uncheck to preview default strict rules)", isOn: $useActivePolicy)
                        .font(.caption).toggleStyle(.checkbox)
                        .onChange(of: useActivePolicy) { _, _ in runTest() }
                }

                Divider()

                if let report {
                    VStack(alignment: .leading, spacing: 10) {
                        HStack(alignment: .top, spacing: 8) {
                            let blockPill: (String, Tone) = report.secretBlocked
                                ? ("Blocked · 0 B sent", .ready)
                                : (report.detectedSecretKinds.isEmpty ? ("No secret found", .off) : ("Not blocked", .blocked))
                            StatusPill(blockPill.0, blockPill.1)
                            VStack(alignment: .leading, spacing: 2) {
                                Text("Secret check").font(.callout.weight(.medium))
                                Text(report.detectedSecretKinds.isEmpty
                                    ? report.secretBlockMessage
                                    : "Detected: \(report.detectedSecretKinds.joined(separator: ", ")) — \(report.secretBlockMessage)")
                                    .font(.caption).foregroundStyle(report.secretBlocked || report.detectedSecretKinds.isEmpty ? Color.secondary : .orange)
                                    .fixedSize(horizontal: false, vertical: true)
                            }
                        }
                        Divider()
                        HStack(alignment: .top, spacing: 8) {
                            StatusPill("\(report.maskedEntityCount) masked", report.maskedEntityCount > 0 ? .ready : .off)
                            VStack(alignment: .leading, spacing: 4) {
                                Text("Masking & restore").font(.callout.weight(.medium))
                                Text("Outbound: \(report.maskedOutboundPrompt)")
                                    .font(.caption.monospaced()).foregroundStyle(.secondary).textSelection(.enabled)
                                    .fixedSize(horizontal: false, vertical: true)
                                Text("Restored: \(report.restoredLocalReply)")
                                    .font(.caption).foregroundStyle(.primary).textSelection(.enabled)
                                    .fixedSize(horizontal: false, vertical: true)
                            }
                        }
                    }
                    .padding(10)
                    .background(Color.accentColor.opacity(flashResult ? 0.12 : 0.0), in: RoundedRectangle(cornerRadius: 8))
                    .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Color.accentColor.opacity(flashResult ? 0.55 : 0.0), lineWidth: 1))
                }
            }
            .padding(18)
        } footer: {
            Button { runTest() } label: {
                HStack(spacing: 5) {
                    if running { ProgressView().controlSize(.mini) }
                    Text(running ? "Testing…" : (runCount == 0 ? "Run Test" : "Run Again"))
                }
            }
            .disabled(running)
            .tip("Re-runs Cloak's local secret detector and PII masker on the text above. Edit the text or toggle rules above to compare results.")
            if let report, runCount > 0 {
                Text("Run #\(runCount) · \(report.ranAt.formatted(date: .omitted, time: .standard)) · \(report.durationMs) ms")
                    .font(.caption.monospacedDigit()).foregroundStyle(.secondary)
            }
            Spacer()
            Button("Done", action: onClose).buttonStyle(.borderedProminent).keyboardShortcut(.defaultAction)
        }
        .onAppear { if report == nil { runTest() } }
        .onExitCommand(perform: onClose)
    }

    private func runTest() {
        guard !running else { return }
        running = true
        let text = inputText
        let policy: PrivacyShieldPolicy? = useActivePolicy ? settings.doorPrivacyPolicy : nil
        Task { @MainActor in
            try? await Task.sleep(for: .milliseconds(150))
            report = SecretFirewallDemo.run(input: text, policy: policy)
            runCount += 1
            running = false
            withAnimation(reduceMotion ? nil : Motion.quick) { flashResult = true }
            try? await Task.sleep(for: .milliseconds(360))
            withAnimation(reduceMotion ? nil : .easeOut(duration: 0.4)) { flashResult = false }
        }
    }
}
