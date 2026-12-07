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
    @State private var firewallTestReport: SecretFirewallDemoReport?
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
        .sheet(item: $inspectingReceipt) { receipt in
            SentCloudReceiptSheet(receipt: receipt) { inspectingReceipt = nil }
        }
        .sheet(isPresented: Binding(get: { firewallTestReport != nil }, set: { if !$0 { firewallTestReport = nil } })) {
            if let report = firewallTestReport {
                FirewallTestSheet(report: report, onRunAgain: { firewallTestReport = SecretFirewallDemo.run() }) {
                    firewallTestReport = nil
                }
            }
        }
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
            Button("Test firewall…") { firewallTestReport = SecretFirewallDemo.run() }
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
                                Button("Receipt") {
                                    if let receipt = door.requests.first(where: { $0.id == reqID })?.sentReceipt {
                                        inspectingReceipt = receipt
                                    }
                                }.controlSize(.mini)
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

private struct FirewallTestSheet: View {
    let report: SecretFirewallDemoReport
    let onRunAgain: () -> Void
    let onClose: () -> Void

    var body: some View {
        ActionSheetChrome(
            title: "Firewall Test",
            subtitle: "Checks secret blocking and masking in memory on this Mac.",
            width: 520
        ) {
            VStack(alignment: .leading, spacing: 12) {
                HStack(alignment: .top, spacing: 8) {
                    StatusPill(report.secretBlocked ? "Blocked" : "Not blocked", report.secretBlocked ? .ready : .blocked)
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Secret check").font(.callout.weight(.medium))
                        Text("Detected: \(report.detectedSecretKinds.joined(separator: ", ")) — \(report.secretBlockMessage)")
                            .font(.caption).foregroundStyle(.secondary)
                    }
                }
                Divider()
                HStack(alignment: .top, spacing: 8) {
                    StatusPill("\(report.maskedEntityCount) masked", .ready)
                    VStack(alignment: .leading, spacing: 4) {
                        Text("Masking & restore").font(.callout.weight(.medium))
                        Text("Outbound: \(report.maskedOutboundPrompt)")
                            .font(.caption.monospaced()).foregroundStyle(.secondary).textSelection(.enabled)
                        Text("Restored: \(report.restoredLocalReply)")
                            .font(.caption).foregroundStyle(.primary).textSelection(.enabled)
                    }
                }
            }
            .padding(18)
        } footer: {
            Button("Run Again", action: onRunAgain)
            Spacer()
            Button("Done", action: onClose).buttonStyle(.borderedProminent).keyboardShortcut(.defaultAction)
        }
        .onExitCommand(perform: onClose)
    }
}
