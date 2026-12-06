import AppKit
import CloakChat
import SwiftUI
import UniformTypeIdentifiers

/// Unified multi-rail cloud spend, credit consumption, and audit activity view
/// inside **Funds → Activity**. Combines Native Chat (`Turn.cloudUsage`) and
/// Connected Apps (`SpendReceipt`) while keeping DIEM daily credits, account
/// credits, wallet stablecoins, zkAPI ETH deposit deductions, and unresolved
/// turns strictly separated.
struct CloudActivityView: View {
    let conversations: [Conversation]
    let initialSpendReceipts: [SpendReceipt]
    let loadAllSpendReceipts: (() async -> [SpendReceipt])?

    @State private var timeframe: CloudSpendAnalytics.Timeframe = .thirtyDays
    @State private var provider: CloudSpendAnalytics.ProviderFilter = .all
    @State private var loadedReceipts: [SpendReceipt]?
    @State private var exportStatus: String?
    @State private var exportFailed = false

    private var activeReceipts: [SpendReceipt] {
        loadedReceipts ?? initialSpendReceipts
    }

    private var summary: CloudSpendAnalytics.Summary {
        CloudSpendAnalytics.summarize(
            conversations: conversations,
            spendReceipts: activeReceipts,
            timeframe: timeframe,
            provider: provider)
    }

    var body: some View {
        let current = summary

        Section {
            HStack(spacing: 10) {
                Picker("Timeframe", selection: $timeframe) {
                    ForEach(CloudSpendAnalytics.Timeframe.allCases) { window in
                        Text(window.title).tag(window)
                    }
                }
                .pickerStyle(.segmented)
                .labelsHidden()
                .fixedSize()

                Picker("Provider", selection: $provider) {
                    ForEach(CloudSpendAnalytics.ProviderFilter.allCases) { item in
                        Text(item.title).tag(item)
                    }
                }
                .labelsHidden()
                .frame(maxWidth: 150)

                Spacer(minLength: 8)

                Menu {
                    Button {
                        exportReport(current, format: .csv)
                    } label: {
                        Label("Export CSV…", systemImage: "tablecells")
                    }
                    Button {
                        exportReport(current, format: .json)
                    } label: {
                        Label("Export JSON…", systemImage: "curlybraces")
                    }
                } label: {
                    Label("Export", systemImage: "square.and.arrow.up")
                }
                .controlSize(.small)
                .disabled(current.events.isEmpty)
                .help("Export metadata-only accounting log (0600 permissions, zero prompts or keys)")
            }

            if let exportStatus {
                HStack(spacing: 6) {
                    Image(systemName: exportFailed ? "exclamationmark.triangle.fill" : "checkmark.circle.fill")
                        .foregroundStyle(exportFailed ? .orange : .green)
                        .accessibilityHidden(true)
                    Text(exportStatus)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                    Spacer(minLength: 0)
                    Button {
                        self.exportStatus = nil
                    } label: {
                        Image(systemName: "xmark")
                            .font(.caption2)
                    }
                    .buttonStyle(.borderless)
                    .foregroundStyle(.secondary)
                    .accessibilityLabel("Dismiss export status")
                }
            }

            LazyVGrid(
                columns: [
                    GridItem(.flexible(), spacing: 10),
                    GridItem(.flexible(), spacing: 10),
                    GridItem(.flexible(), spacing: 10),
                    GridItem(.flexible(), spacing: 10),
                ],
                spacing: 10
            ) {
                MetricTile(
                    title: "DIEM Credits",
                    value: current.diemCreditsMicroUSD > 0
                        ? "\(SpendReceipt.formatDIEM(microUnits: current.diemCreditsMicroUSD)) DIEM"
                        : "0 DIEM",
                    subtitle: "Venice daily credit",
                    tint: .purple,
                    emphasized: current.diemCreditsMicroUSD > 0
                )
                MetricTile(
                    title: "Account Credits",
                    value: ArcUSDC(microUnits: current.accountCreditsUSDMicroUSD).formattedUSD,
                    subtitle: "Venice USD & NEAR",
                    tint: .teal,
                    emphasized: current.accountCreditsUSDMicroUSD > 0
                )
                MetricTile(
                    title: "Wallet Stablecoins",
                    value: ArcUSDC(microUnits: current.walletStablecoinMicroUSD).formattedUSD,
                    subtitle: "Tempo & Base USDC",
                    tint: .blue,
                    emphasized: current.walletStablecoinMicroUSD > 0
                )
                MetricTile(
                    title: "zkAPI ETH",
                    value: current.ethSpentGwei > 0
                        ? UnifiedBalanceSummary.formatETH(gwei: current.ethSpentGwei)
                        : "0 ETH",
                    subtitle: "Anon Inference",
                    tint: .indigo,
                    emphasized: current.ethSpentGwei > 0
                )
            }
            .padding(.vertical, 2)

            HStack(spacing: 10) {
                Text(summaryFootnote(for: current))
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .monospacedDigit()
                Spacer(minLength: 6)
                if current.unresolvedCount > 0 {
                    StatusPill(
                        "\(current.unresolvedCount) unresolved",
                        .attention
                    )
                    .help("Interrupted or unpriced replies where exact provider cost could not be established.")
                }
            }
        } header: {
            VStack(alignment: .leading, spacing: 2) {
                Text("Cloud usage & spend")
                Text("Recurring DIEM credits, account credits, on-chain stablecoins, and zkAPI ETH are tracked separately.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .textCase(nil)
            }
        }
        .task {
            if let loader = loadAllSpendReceipts {
                let all = await loader()
                if !Task.isCancelled {
                    loadedReceipts = all
                }
            }
        }

        if !current.providerBreakdowns.isEmpty {
            Section {
                ForEach(current.providerBreakdowns) { row in
                    VStack(alignment: .leading, spacing: 6) {
                        HStack(alignment: .firstTextBaseline, spacing: 8) {
                            Image(systemName: symbol(for: row.id))
                                .font(.caption)
                                .foregroundStyle(tint(for: row.id))
                                .frame(width: 14)
                                .accessibilityHidden(true)
                            Text(row.providerName)
                                .font(.callout.weight(.medium))
                            Text("\(row.requestCount) \(row.requestCount == 1 ? "request" : "requests")")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                                .monospacedDigit()
                            Spacer(minLength: 8)
                            Text(row.primaryUsageText)
                                .font(.callout.weight(.medium))
                                .monospacedDigit()
                        }

                        GeometryReader { geo in
                            let fillFraction = max(row.shareOfCompute, row.requestCount > 0 ? 0.04 : 0)
                            ZStack(alignment: .leading) {
                                Capsule()
                                    .fill(Color.primary.opacity(0.08))
                                Capsule()
                                    .fill(tint(for: row.id).opacity(0.85))
                                    .frame(width: max(4, geo.size.width * fillFraction))
                            }
                        }
                        .frame(height: 5)
                        .accessibilityHidden(true)

                        HStack(spacing: 8) {
                            Text(accountingDetail(for: row))
                                .font(.caption2)
                                .foregroundStyle(.secondary)
                            Spacer(minLength: 8)
                            if row.totalComputeMicroUSD > 0 {
                                Text("Compute value \(ArcUSDC(microUnits: row.totalComputeMicroUSD).formattedUSD)")
                                    .font(.caption2)
                                    .foregroundStyle(.secondary)
                                    .monospacedDigit()
                            }
                        }
                    }
                    .padding(.vertical, 3)
                }
            } header: {
                Text("By provider")
            }
        }

        Section {
            if current.events.isEmpty {
                VStack(alignment: .leading, spacing: 6) {
                    Label("No cloud activity in \(timeframe.title.lowercased())", systemImage: "tray")
                        .font(.callout.weight(.medium))
                        .foregroundStyle(.secondary)
                    Text("Completed cloud chats (Venice, Boundless, NEAR AI, Anon Inference) and Connected Apps requests appear here with exact funding rails and accounting status.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
                .padding(.vertical, 6)
            } else {
                ForEach(current.events.prefix(60)) { event in
                    HStack(alignment: .top, spacing: 10) {
                        Image(systemName: symbol(for: event.providerID))
                            .font(.callout)
                            .foregroundStyle(tint(for: event.providerID))
                            .frame(width: 18)
                            .padding(.top, 2)
                            .accessibilityHidden(true)

                        VStack(alignment: .leading, spacing: 3) {
                            HStack(spacing: 6) {
                                Text(event.providerName)
                                    .font(.callout.weight(.medium))
                                Text(event.source.label)
                                    .font(.caption2.weight(.medium))
                                    .foregroundStyle(.secondary)
                                    .padding(.horizontal, 6)
                                    .padding(.vertical, 1)
                                    .background(Color.primary.opacity(0.06), in: Capsule())
                                if event.source == .connectedApp && !event.serviceLabel.isEmpty {
                                    Text(event.serviceLabel)
                                        .font(.caption)
                                        .foregroundStyle(.secondary)
                                        .lineLimit(1)
                                }
                            }

                            Text(event.railLabel)
                                .font(.caption)
                                .foregroundStyle(.secondary)
                                .lineLimit(1)

                            if let inTok = event.promptTokens, let outTok = event.answerTokens {
                                Text("\(inTok.formatted(.number)) in / \(outTok.formatted(.number)) out tokens · \(event.timestamp.formatted(date: .abbreviated, time: .shortened))")
                                    .font(.caption2)
                                    .foregroundStyle(.tertiary)
                                    .monospacedDigit()
                            } else {
                                Text(event.timestamp.formatted(date: .abbreviated, time: .shortened))
                                    .font(.caption2)
                                    .foregroundStyle(.tertiary)
                                    .monospacedDigit()
                            }
                        }

                        Spacer(minLength: 8)

                        VStack(alignment: .trailing, spacing: 4) {
                            Text(event.formattedAmount)
                                .font(.callout.weight(.semibold))
                                .monospacedDigit()
                                .foregroundStyle(event.isUnresolved ? .orange : .primary)
                            StatusPill(event.statusDisplay, tone(for: event))
                        }
                    }
                    .padding(.vertical, 2)
                    .help(event.note ?? event.railLabel)
                }
                if current.events.count > 60 {
                    Text("Showing latest 60 of \(current.events.count) events. Export CSV or JSON for the complete list.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
            }
        } header: {
            HStack {
                Text("Recent activity")
                Spacer()
                if !current.events.isEmpty {
                    Text("\(current.events.count) \(current.events.count == 1 ? "entry" : "entries")")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .monospacedDigit()
                        .textCase(nil)
                }
            }
        } footer: {
            Text("Activity exports contain only timestamps, provider rails, token counts, and credit totals — never prompts, replies, chat titles, or keys. Saved with owner-only (0600) permissions.")
                .foregroundStyle(.secondary)
        }
    }

    private enum ExportFormat {
        case csv
        case json
    }

    private func exportReport(_ summary: CloudSpendAnalytics.Summary, format: ExportFormat) {
        Task {
            let panel = NSSavePanel()
            let stamp = Date.now.formatted(.iso8601.year().month().day())
            switch format {
            case .csv:
                panel.title = "Export Cloud Activity (CSV)"
                panel.allowedContentTypes = [.commaSeparatedText]
                panel.nameFieldStringValue = "cloak-cloud-activity-\(stamp).csv"
            case .json:
                panel.title = "Export Cloud Activity (JSON)"
                panel.allowedContentTypes = [.json]
                panel.nameFieldStringValue = "cloak-cloud-activity-\(stamp).json"
            }
            guard await panel.presentAsync() == .OK, let url = panel.url else { return }
            do {
                switch format {
                case .csv:
                    try CloudSpendAnalytics.saveCSVOwnerOnly(summary: summary, to: url)
                case .json:
                    try CloudSpendAnalytics.saveJSONOwnerOnly(summary: summary, to: url)
                }
                exportFailed = false
                exportStatus = "Exported \(summary.events.count) entries to \(url.lastPathComponent)."
            } catch {
                exportFailed = true
                exportStatus = "Export failed: \(error.localizedDescription)"
            }
        }
    }

    private func summaryFootnote(for summary: CloudSpendAnalytics.Summary) -> String {
        var bits: [String] = []
        bits.append("\(summary.totalRequests) \(summary.totalRequests == 1 ? "request" : "requests")")
        if summary.chatRequestCount > 0 || summary.connectedAppRequestCount > 0 {
            bits.append("\(summary.chatRequestCount) chat · \(summary.connectedAppRequestCount) connected apps")
        }
        if summary.totalComputeMicroUSD > 0 {
            bits.append("Total compute \(ArcUSDC(microUnits: summary.totalComputeMicroUSD).formattedUSD)")
        }
        if summary.totalInputTokens > 0 || summary.totalOutputTokens > 0 {
            let totalTokens = summary.totalInputTokens + summary.totalOutputTokens
            bits.append("\(totalTokens.formatted(.number)) tokens")
        }
        return bits.joined(separator: " · ")
    }

    private func accountingDetail(for row: CloudSpendAnalytics.ProviderBreakdown) -> String {
        var parts: [String] = []
        if row.reportedCount > 0 { parts.append("\(row.reportedCount) reported") }
        if row.estimatedCount > 0 { parts.append("\(row.estimatedCount) estimated") }
        if row.unresolvedCount > 0 { parts.append("\(row.unresolvedCount) unresolved") }
        return parts.isEmpty ? "Pending or released" : parts.joined(separator: " · ")
    }

    private func symbol(for providerID: String) -> String {
        switch providerID {
        case "venice": "bolt.shield"
        case "boundless": "arrow.triangle.branch"
        case "near": "cpu"
        case "zkapi": "theatermasks"
        default: "cloud"
        }
    }

    private func tint(for providerID: String) -> Color {
        switch providerID {
        case "venice": .purple
        case "boundless": .blue
        case "near": .teal
        case "zkapi": .indigo
        default: .secondary
        }
    }

    private func tone(for event: CloudSpendAnalytics.Event) -> Tone {
        if event.isUnresolved { return .attention }
        switch event.status {
        case "settled":
            return event.costSource == .estimated ? .off : .ready
        case "estimated":
            return .off
        case "reserved":
            return .attention
        case "failed":
            return .blocked
        default:
            return .off
        }
    }
}

private struct MetricTile: View {
    let title: String
    let value: String
    let subtitle: String
    let tint: Color
    let emphasized: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(title)
                .font(.caption2.weight(.semibold))
                .foregroundStyle(.secondary)
                .lineLimit(1)
            Text(value)
                .font(.headline.weight(.semibold))
                .monospacedDigit()
                .foregroundStyle(emphasized ? .primary : .secondary)
                .lineLimit(1)
                .minimumScaleFactor(0.75)
            Text(subtitle)
                .font(.caption2)
                .foregroundStyle(.tertiary)
                .lineLimit(1)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, 10)
        .padding(.vertical, 8)
        .background(
            (emphasized ? tint.opacity(0.08) : Color.primary.opacity(0.03)),
            in: RoundedRectangle(cornerRadius: 10, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 10, style: .continuous)
                .strokeBorder(emphasized ? tint.opacity(0.24) : Color.primary.opacity(0.07), lineWidth: 1))
    }
}
