import CloakChat
import CloakDoor
import SwiftUI

/// Unified Activity & AI Usage Dashboard inside Local AI & Data:
/// aggregates model requests (Local vs Cloud), Firewall redactions & secret blocks,
/// Context API permission decisions, per-app spend, and the interactive Demo 03 Firewall check.
struct ActivityDashboardView: View {
    let door: Door
    let settings: AppSettings
    let openPermissions: @MainActor () -> Void
    let openConnectedApps: @MainActor () -> Void

    private enum Filter: String, CaseIterable, Identifiable {
        case all = "All"
        case contextAPI = "Context API"
        case firewallCloud = "Firewall & Cloud"
        case blocked = "Blocked"
        case spend = "Spend"

        var id: Self { self }
    }

    @State private var filter: Filter = .all
    @State private var demoReport: SecretFirewallDemoReport?
    @State private var inspectingReceipt: SentCloudReceipt?

    private var summary: ActivityDashboardSummary {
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
                metricsGrid
                if let corruption = summary.ledgerCorruption {
                    ledgerCorruptionBanner(corruption)
                }
                firewallDemoSection
                perAppSection
                timelineSection
            }
            .padding(18)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .task {
            await door.load()
            await door.refreshSpendSnapshot()
        }
        .sheet(item: $inspectingReceipt) { receipt in
            SentCloudReceiptSheet(receipt: receipt) {
                inspectingReceipt = nil
            }
        }
    }

    // MARK: - Header

    private var headerRow: some View {
        HStack(alignment: .center, spacing: 10) {
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 8) {
                    Text("Activity")
                        .font(.title.weight(.semibold))
                    if summary.totalSecretsBlocked > 0 {
                        StatusPill("\(summary.totalSecretsBlocked) secrets blocked", .ready, symbol: "shield.checkmark.fill")
                    } else {
                        StatusPill("Firewall active", .ready, symbol: "shield.checkmark")
                    }
                }
                Text("Inspect agent context access, outbound disclosures, masked entities, blocked secrets, and AI spending in one place.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            Spacer()
            Button {
                demoReport = SecretFirewallDemo.run()
            } label: {
                Label("Test Secret Block", systemImage: "shield.lefthalf.filled")
            }
            Button("Permissions", action: openPermissions)
        }
    }

    // MARK: - 4 Summary Metric Cards

    private var metricsGrid: some View {
        LazyVGrid(columns: [GridItem(.adaptive(minimum: 170), spacing: 10)], spacing: 10) {
            metricCard(
                title: "Requests",
                value: "\(summary.totalRequests)",
                detail: "\(summary.localRequests) local · \(summary.cloudRequests) cloud",
                symbol: "arrow.left.arrow.right"
            )
            metricCard(
                title: "Firewall",
                value: "\(summary.totalEntitiesMasked) masked",
                detail: "\(summary.totalSecretsBlocked) secrets blocked · \(summary.totalPlaceholdersRestored) restored",
                symbol: "checkmark.shield"
            )
            metricCard(
                title: "Context API",
                value: "\(summary.contextAllowedCount) allowed",
                detail: "\(summary.contextDeniedCount) denied · \(summary.activeGrantCount) active grants",
                symbol: "hand.raised"
            )
            metricCard(
                title: "Spend",
                value: ArcUSDC(microUnits: summary.spendTodayMicroUSD).formattedUSD,
                detail: "Today · \(ArcUSDC(microUnits: summary.spendMonthMicroUSD).formattedUSD) this month",
                symbol: "creditcard"
            )
        }
    }

    private func metricCard(title: String, value: String, detail: String, symbol: String) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack(spacing: 6) {
                Image(systemName: symbol)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .accessibilityHidden(true)
                Text(title)
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(.secondary)
            }
            Text(value)
                .font(.title3.weight(.semibold).monospacedDigit())
            Text(detail)
                .font(.caption2)
                .foregroundStyle(.secondary)
                .lineLimit(2)
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Color(nsColor: .controlBackgroundColor), in: RoundedRectangle(cornerRadius: 10))
        .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(.separator))
    }

    private func ledgerCorruptionBanner(_ corruption: CorruptLedgerState) -> some View {
        HStack(spacing: 8) {
            Image(systemName: "exclamationmark.octagon.fill")
                .foregroundStyle(.red)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                Text("Spend ledger quarantined (spending paused)")
                    .font(.callout.weight(.semibold))
                Text(corruption.reason)
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            Spacer()
            Button("Open Connected Apps", action: openConnectedApps)
                .controlSize(.small)
        }
        .padding(12)
        .background(Color.red.opacity(0.08), in: RoundedRectangle(cornerRadius: 10))
        .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(Color.red.opacity(0.3)))
    }

    // MARK: - Demo 03: Interactive Firewall Secret-Leak Verification

    private var firewallDemoSection: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                Text("Firewall Verification (Demo 03)")
                    .font(.headline)
                if let demoReport {
                    StatusPill(demoReport.passed ? "Verified locally" : "Check failed", demoReport.passed ? .ready : .blocked)
                } else {
                    StatusPill("Offline test", .off)
                }
                Spacer()
                Button(demoReport == nil ? "Run Synthetic Secret Check" : "Run Again") {
                    demoReport = SecretFirewallDemo.run()
                }
                .controlSize(.small)
            }

            Text("Tests Cloak’s real Firewall boundary in memory using a synthetic API key and fictional contact data. Zero bytes leave this Mac.")
                .font(.caption)
                .foregroundStyle(.secondary)

            if let report = demoReport {
                VStack(alignment: .leading, spacing: 10) {
                    HStack(alignment: .top, spacing: 8) {
                        StatusPill(report.secretBlocked ? "Blocked (0 bytes sent)" : "Not blocked", report.secretBlocked ? .ready : .blocked)
                        VStack(alignment: .leading, spacing: 2) {
                            Text("1. Synthetic secret leak caught before dispatch")
                                .font(.caption.weight(.semibold))
                            Text("Detected: \(report.detectedSecretKinds.joined(separator: ", ")) — \(report.secretBlockMessage)")
                                .font(.caption2)
                                .foregroundStyle(.secondary)
                        }
                    }

                    Divider()

                    HStack(alignment: .top, spacing: 8) {
                        StatusPill("\(report.maskedEntityCount) masked · \(report.restoredPlaceholderCount) restored", .ready)
                        VStack(alignment: .leading, spacing: 4) {
                            Text("2. Reversible PII masking and local reply restore")
                                .font(.caption.weight(.semibold))
                            Text("Outbound masked: \(report.maskedOutboundPrompt)")
                                .font(.caption2.monospaced())
                                .foregroundStyle(.secondary)
                                .textSelection(.enabled)
                            Text("Restored locally: \(report.restoredLocalReply)")
                                .font(.caption2)
                                .foregroundStyle(.primary)
                                .textSelection(.enabled)
                        }
                    }
                }
                .padding(12)
                .background(Color(nsColor: .controlBackgroundColor), in: RoundedRectangle(cornerRadius: 10))
                .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(.separator))
            }
        }
    }

    // MARK: - Per-App Breakdown

    private var perAppSection: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text("Connected Agents")
                    .font(.headline)
                Spacer()
                Button("Manage Apps…", action: openConnectedApps)
                    .controlSize(.small)
            }

            if summary.appSummaries.isEmpty {
                Text("No connected agents yet. Connect Claude Code, Codex, OpenCode, Goose, or Hermes to track usage, permissions, and disclosures here.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .padding(12)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(Color(nsColor: .controlBackgroundColor), in: RoundedRectangle(cornerRadius: 10))
                    .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(.separator))
            } else {
                VStack(spacing: 8) {
                    ForEach(summary.appSummaries) { app in
                        HStack(spacing: 10) {
                            VStack(alignment: .leading, spacing: 2) {
                                HStack(spacing: 6) {
                                    Text(app.appName)
                                        .font(.callout.weight(.semibold))
                                    StatusPill(app.isPaused ? "Paused" : app.routeLabel, app.isPaused ? .attention : .ready)
                                    if app.activeGrantCount > 0 {
                                        StatusPill("\(app.activeGrantCount) \(app.activeGrantCount == 1 ? "grant" : "grants")", .off)
                                    }
                                }
                                Text("\(app.totalRequests) requests (\(app.localRequests) local, \(app.cloudRequests) cloud) · \(app.entitiesMasked) masked · \(app.secretsBlocked) secrets blocked · Context API: \(app.contextAllowed) ok / \(app.contextDenied) denied")
                                    .font(.caption2)
                                    .foregroundStyle(.secondary)
                            }
                            Spacer()
                            VStack(alignment: .trailing, spacing: 2) {
                                Text(ArcUSDC(microUnits: app.spentTodayMicroUSD).formattedUSD)
                                    .font(.callout.monospacedDigit().weight(.medium))
                                Text("today")
                                    .font(.caption2)
                                    .foregroundStyle(.tertiary)
                            }
                        }
                        .padding(10)
                        .background(Color(nsColor: .controlBackgroundColor), in: RoundedRectangle(cornerRadius: 8))
                        .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(.separator))
                    }
                }
            }
        }
    }

    // MARK: - Unified Timeline

    private var timelineSection: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text("Timeline")
                    .font(.headline)
                Spacer()
                Picker("Timeline filter", selection: $filter) {
                    ForEach(Filter.allCases) { item in
                        Text(item.rawValue).tag(item)
                    }
                }
                .pickerStyle(.segmented)
                .labelsHidden()
                .frame(maxWidth: 420)
            }

            if filteredTimeline.isEmpty {
                Text("No events recorded for this filter yet. Outbound requests stay in memory only, and Context API audit entries never store raw prompt or file text.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .padding(12)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(Color(nsColor: .controlBackgroundColor), in: RoundedRectangle(cornerRadius: 10))
                    .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(.separator))
            } else {
                VStack(spacing: 6) {
                    ForEach(filteredTimeline.prefix(60)) { event in
                        HStack(alignment: .top, spacing: 8) {
                            StatusPill(event.badgeLabel, pillTone(for: event.badgeTone))
                            VStack(alignment: .leading, spacing: 2) {
                                Text("\(event.appName) · \(event.title)")
                                    .font(.caption.weight(.semibold))
                                Text(event.detail)
                                    .font(.caption2)
                                    .foregroundStyle(.secondary)
                            }
                            Spacer()
                            if event.hasReceipt, let reqID = event.requestID {
                                Button("Receipt") {
                                    if let receipt = door.requests.first(where: { $0.id == reqID })?.sentReceipt {
                                        inspectingReceipt = receipt
                                    }
                                }
                                .controlSize(.mini)
                            }
                            Text(event.timestamp.formatted(date: .omitted, time: .shortened))
                                .font(.caption2.monospacedDigit())
                                .foregroundStyle(.tertiary)
                        }
                        .padding(8)
                        .background(Color(nsColor: .controlBackgroundColor), in: RoundedRectangle(cornerRadius: 8))
                        .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(.separator))
                    }
                }
            }
        }
    }

    private func pillTone(for tone: ActivityTimelineEvent.StatusTone) -> Tone {
        switch tone {
        case .ready: .ready
        case .attention: .attention
        case .blocked: .blocked
        case .neutral: .off
        }
    }
}
