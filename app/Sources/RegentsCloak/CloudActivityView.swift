import AppKit
import CloakChat
import SwiftUI
import UniformTypeIdentifiers

struct CloudActivityView: View {
    let conversations: [Conversation]; let initialSpendReceipts: [SpendReceipt]; let loadAllSpendReceipts: (() async -> [SpendReceipt])?
    @State private var timeframe: CloudSpendAnalytics.Timeframe = .thirtyDays
    @State private var provider: CloudSpendAnalytics.ProviderFilter = .all
    @State private var loadedReceipts: [SpendReceipt]?; @State private var exportStatus: String?; @State private var exportFailed = false

    private var summary: CloudSpendAnalytics.Summary {
        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
        let receipts = BreakUIStore.shared.cloudSpendReceipts ?? (loadedReceipts ?? initialSpendReceipts)
        #else
        let receipts = loadedReceipts ?? initialSpendReceipts
        #endif
        return CloudSpendAnalytics.summarize(conversations: conversations, spendReceipts: receipts, timeframe: timeframe, provider: provider)
    }

    var body: some View {
        let current = summary
        Section {
            let timeframePicker = Picker("Timeframe", selection: $timeframe) { ForEach(CloudSpendAnalytics.Timeframe.allCases) { Text($0.title).tag($0) } }.pickerStyle(.segmented).labelsHidden()
            let providerPicker = Picker("Provider", selection: $provider) { ForEach(CloudSpendAnalytics.ProviderFilter.allCases) { Text($0.title).tag($0) } }.labelsHidden().frame(minWidth: 140, idealWidth: 160, maxWidth: 220)
            let exportMenu = Menu {
                Button { exportReport(current, csv: true) } label: { Label("Export CSV…", systemImage: "tablecells") }
                Button { exportReport(current, csv: false) } label: { Label("Export JSON…", systemImage: "curlybraces") }
            } label: { Label("Export", systemImage: "square.and.arrow.up") }
                .controlSize(.small).disabled(current.events.isEmpty).help("Export metadata-only accounting log (0600 permissions, zero prompts or keys)")
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 10) { timeframePicker.fixedSize(); providerPicker; Spacer(minLength: 8); exportMenu.fixedSize() }
                VStack(alignment: .leading, spacing: 8) {
                    timeframePicker
                    HStack(spacing: 8) { providerPicker; Spacer(minLength: 8); exportMenu.fixedSize() }
                }
            }
            if let exportStatus { InlineNoticeBanner(exportStatus, tone: exportFailed ? .attention : .ready, onDismiss: { self.exportStatus = nil }) }
            MetricHairlineStrip(items: [
                MetricStripItem("DIEM Credits", value: current.diemCreditsMicroUSD > 0 ? "\(SpendReceipt.formatDIEM(microUnits: current.diemCreditsMicroUSD)) DIEM" : "0 DIEM", detail: "Venice daily credit"),
                MetricStripItem("Account Credits", value: ArcUSDC(microUnits: current.accountCreditsUSDMicroUSD).formattedUSD, detail: "Venice USD & NEAR"),
                MetricStripItem("Wallet Stablecoins", value: ArcUSDC(microUnits: current.walletStablecoinMicroUSD).formattedUSD, detail: "Tempo & Base USDC"),
                MetricStripItem("zkAPI ETH", value: current.ethSpentGwei > 0 ? UnifiedBalanceSummary.formatETH(gwei: current.ethSpentGwei) : "0 ETH", detail: "Anon Inference"),
            ])
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 10) {
                    Text(summaryFootnote(for: current)).font(.caption).foregroundStyle(.secondary).monospacedDigit().fixedSize(horizontal: true, vertical: false)
                    Spacer(minLength: 6)
                    if current.unresolvedCount > 0 { StatusPill("\(current.unresolvedCount.formatted()) unresolved", .attention).fixedSize().help("Interrupted or unpriced replies where exact provider cost could not be established.") }
                }
                VStack(alignment: .leading, spacing: 6) {
                    Text(summaryFootnote(for: current)).font(.caption).foregroundStyle(.secondary).monospacedDigit().fixedSize(horizontal: false, vertical: true)
                    if current.unresolvedCount > 0 { StatusPill("\(current.unresolvedCount.formatted()) unresolved", .attention).fixedSize().help("Interrupted or unpriced replies where exact provider cost could not be established.") }
                }
            }
        } header: {
            VStack(alignment: .leading, spacing: 2) {
                Text("Cloud usage & spend")
                Text("Recurring DIEM credits, account credits, on-chain stablecoins, and zkAPI ETH are tracked separately.").font(.caption).foregroundStyle(.secondary).textCase(nil)
            }
        }.task { if let loader = loadAllSpendReceipts { let all = await loader(); if !Task.isCancelled { loadedReceipts = all } } }

        if !current.providerBreakdowns.isEmpty {
            Section("By provider") {
                ForEach(current.providerBreakdowns) { row in
                    VStack(alignment: .leading, spacing: 6) {
                        HStack(alignment: .firstTextBaseline, spacing: 8) {
                            providerIcon(for: row.id, size: 14)
                            Text(row.providerName).font(.callout.weight(.medium)).lineLimit(1)
                            Text("\(row.requestCount.formatted()) \(row.requestCount == 1 ? "request" : "requests")").font(.caption).foregroundStyle(.secondary).monospacedDigit().lineLimit(1)
                            Spacer(minLength: 6)
                            Text(row.primaryUsageText).font(.callout.weight(.medium)).monospacedDigit().lineLimit(1).minimumScaleFactor(0.8)
                        }
                        GeometryReader { geo in
                            let f = min(1.0, max(row.shareOfCompute, row.requestCount > 0 ? 0.04 : 0))
                            ZStack(alignment: .leading) {
                                Capsule().fill(Color.primary.opacity(0.08))
                                Capsule().fill(tint(for: row.id).opacity(0.85)).frame(width: max(4, geo.size.width * f))
                            }
                        }.frame(height: 5).accessibilityHidden(true)
                        HStack(spacing: 8) {
                            Text(accountingDetail(for: row)).font(.caption2).monospacedDigit().foregroundStyle(.secondary).lineLimit(1); Spacer(minLength: 6)
                            if row.totalComputeMicroUSD > 0 { Text("Compute value \(ArcUSDC(microUnits: row.totalComputeMicroUSD).formattedUSD)").font(.caption2).foregroundStyle(.secondary).monospacedDigit().lineLimit(1).minimumScaleFactor(0.8) }
                        }
                    }.padding(.vertical, 3)
                }
            }
        }

        Section {
            if current.events.isEmpty {
                VStack(alignment: .leading, spacing: 6) {
                    Label("No cloud activity in \(timeframe.title.lowercased())", systemImage: "tray").font(.callout.weight(.medium)).foregroundStyle(.secondary)
                    Text("Completed cloud chats (Venice, Boundless, NEAR AI, Anon Inference) and External Apps requests appear here with exact funding rails and accounting status.")
                        .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                }.padding(.vertical, 6)
            } else {
                ForEach(current.events.prefix(60)) { ev in
                    HStack(alignment: .top, spacing: 8) {
                        providerIcon(for: ev.providerID, size: 16).padding(.top, 2)
                        VStack(alignment: .leading, spacing: 3) {
                            HStack(spacing: 6) {
                                Text(ev.providerName).font(.callout.weight(.medium)).lineLimit(1).layoutPriority(1)
                                Text(ev.source.label).font(.caption2.weight(.medium)).foregroundStyle(.secondary).fixedSize(horizontal: true, vertical: false).padding(.horizontal, 6).padding(.vertical, 1).background(Color.primary.opacity(0.06), in: Capsule())
                                if ev.source == .connectedApp && !ev.serviceLabel.isEmpty { Text(ev.serviceLabel).font(.caption).foregroundStyle(.secondary).lineLimit(1).truncationMode(.tail) }
                            }
                            Text(ev.railLabel).font(.caption).foregroundStyle(.secondary).lineLimit(1)
                            let ts = ev.timestamp.formatted(date: .abbreviated, time: .shortened)
                            Text(ev.promptTokens.flatMap { i in ev.answerTokens.map { "\(i.formatted(.number)) in / \($0.formatted(.number)) out tokens · \(ts)" } } ?? ts)
                                .font(.caption2).foregroundStyle(.tertiary).monospacedDigit().lineLimit(1)
                        }.frame(minWidth: 0, maxWidth: .infinity, alignment: .leading)
                        VStack(alignment: .trailing, spacing: 4) {
                            Text(ev.formattedAmount).font(.callout.weight(.semibold)).monospacedDigit().lineLimit(1).minimumScaleFactor(0.8).foregroundStyle(ev.isUnresolved ? .orange : .primary)
                            StatusPill(ev.statusDisplay, tone(for: ev)).fixedSize(horizontal: true, vertical: false)
                        }.fixedSize(horizontal: true, vertical: false)
                    }.padding(.vertical, 2).help(ev.note ?? ev.railLabel)
                }
                if current.events.count > 60 { Text("Showing latest 60 of \(current.events.count.formatted()) events. Export CSV or JSON for the complete list.").font(.caption).monospacedDigit().foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) }
            }
        } header: {
            HStack {
                Text("Recent activity"); Spacer()
                if !current.events.isEmpty { Text("\(current.events.count.formatted()) \(current.events.count == 1 ? "entry" : "entries")").font(.caption).foregroundStyle(.secondary).monospacedDigit().textCase(nil) }
            }
        } footer: {
            Text("Activity exports contain only timestamps, provider rails, token counts, and credit totals — never prompts, replies, chat titles, or keys. Saved with owner-only (0600) permissions.").foregroundStyle(.secondary)
        }
    }

    private func exportReport(_ s: CloudSpendAnalytics.Summary, csv: Bool) {
        Task {
            let panel = NSSavePanel(), stamp = Date.now.formatted(.iso8601.year().month().day())
            panel.title = csv ? "Export Cloud Activity (CSV)" : "Export Cloud Activity (JSON)"
            panel.allowedContentTypes = [csv ? .commaSeparatedText : .json]
            panel.nameFieldStringValue = "cloak-cloud-activity-\(stamp).\(csv ? "csv" : "json")"
            guard await panel.presentAsync() == .OK, let url = panel.url else { return }
            do {
                if csv { try CloudSpendAnalytics.saveCSVOwnerOnly(summary: s, to: url) } else { try CloudSpendAnalytics.saveJSONOwnerOnly(summary: s, to: url) }
                exportFailed = false; exportStatus = "Exported \(s.events.count.formatted()) \(s.events.count == 1 ? "entry" : "entries") to \(url.lastPathComponent)."
            } catch { exportFailed = true; exportStatus = "Export failed: \(error.localizedDescription)" }
        }
    }

    private func summaryFootnote(for s: CloudSpendAnalytics.Summary) -> String {
        var bits = ["\(s.totalRequests.formatted()) \(s.totalRequests == 1 ? "request" : "requests")"]
        if s.chatRequestCount > 0 || s.connectedAppRequestCount > 0 { bits.append("\(s.chatRequestCount.formatted()) chat · \(s.connectedAppRequestCount.formatted()) \(s.connectedAppRequestCount == 1 ? "external app" : "external apps")") }
        if s.totalComputeMicroUSD > 0 { bits.append("Total compute \(ArcUSDC(microUnits: s.totalComputeMicroUSD).formattedUSD)") }
        if s.totalInputTokens > 0 || s.totalOutputTokens > 0 {
            let totalTokens = s.totalInputTokens + s.totalOutputTokens
            bits.append("\(totalTokens.formatted(.number)) \(totalTokens == 1 ? "token" : "tokens")")
        }
        return bits.joined(separator: " · ")
    }
    private func accountingDetail(for r: CloudSpendAnalytics.ProviderBreakdown) -> String {
        let p = [r.reportedCount > 0 ? "\(r.reportedCount.formatted()) reported" : nil, r.estimatedCount > 0 ? "\(r.estimatedCount.formatted()) estimated" : nil, r.unresolvedCount > 0 ? "\(r.unresolvedCount.formatted()) unresolved" : nil].compactMap { $0 }
        return p.isEmpty ? "Pending or released" : p.joined(separator: " · ")
    }
    @ViewBuilder
    private func providerIcon(for id: String, size: CGFloat) -> some View {
        switch id.lowercased() {
        case "boundless": CloudProviderLogo(provider: .boundless, size: size)
        case "near": CloudProviderLogo(provider: .near, size: size)
        case "surplus": CloudProviderLogo(provider: .surplus, size: size)
        case "venice": CloudProviderLogo(provider: .venice, size: size)
        case "zkapi": CloudProviderLogo(provider: .zkapi, size: size)
        default: Image(systemName: "cloud").font(.caption).foregroundStyle(tint(for: id)).frame(width: size).accessibilityHidden(true)
        }
    }
    private func tint(for id: String) -> Color { switch id { case "venice": .purple; case "boundless": .blue; case "near": .teal; case "zkapi": .indigo; default: .secondary } }
    private func tone(for ev: CloudSpendAnalytics.Event) -> Tone {
        if ev.isUnresolved { return .attention }
        switch ev.status { case "settled": return ev.costSource == .estimated ? .off : .ready; case "reserved": return .attention; case "failed": return .blocked; default: return .off }
    }
}
