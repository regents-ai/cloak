import AppKit
import CloakChat
import CloakControl
import OSLog
import SwiftUI
import UniformTypeIdentifiers

private enum ShieldedPhase2Telemetry {
    static let logger = Logger(subsystem: "sh.regents.cloak", category: "ShieldedWalletPhase2")
    static let signposter = OSSignposter(logger: logger)
}

struct ShieldedWalletPoolView: View {
    let snapshot: PoolAnonymitySnapshot?; let isLoading: Bool; let errorMessage: String?
    let ownDepositAmounts: [String: [Decimal]]
    let onRefresh: (() -> Void)?; let onSelectBucketAmount: ((String, String) -> Void)?
    @State private var selectedToken = ""
    @State private var showExits = false
    @State private var minExactCount = 5
    @State private var includeMyNotes = false
    @State private var selectedTree: UInt32? = nil
    @State private var inspectedExactId: String? = nil
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    init(snapshot: PoolAnonymitySnapshot?, isLoading: Bool = false, errorMessage: String? = nil, ownDepositAmounts: [String: [Decimal]] = [:], onRefresh: (() -> Void)? = nil, onSelectBucketAmount: ((String, String) -> Void)? = nil) {
        self.snapshot = snapshot; self.isLoading = isLoading; self.errorMessage = errorMessage
        self.ownDepositAmounts = ownDepositAmounts; self.onRefresh = onRefresh; self.onSelectBucketAmount = onSelectBucketAmount
    }

    var body: some View {
        TimelineView(.everyMinute) { content(nowUnix: Int64($0.date.timeIntervalSince1970)) }
            .onChange(of: snapshot?.chainId) { selectedTree = nil; inspectedExactId = nil }
    }

    @ViewBuilder private func content(nowUnix: Int64) -> some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 8) {
                Text(snapshot?.isPrivacyPoolsV2 == true ? "Privacy Pools Explorer" : "Pool Explorer").font(.headline)
                if let snapshot {
                    if snapshot.isStale(nowUnix: nowUnix) {
                        ShieldedWalletPill(words: "Stale", color: .orange)
                        InfoButton("Stale pool statistics", note: "These counts are older than \(formatCutOff(snapshot.staleAfterSeconds)). Amount suggestions are paused until pool statistics are refreshed.")
                    } else {
                        let blk = snapshot.asOfBlock > 0 ? " · block \(snapshot.asOfBlock.formatted())" : ""
                        Text("\(formatRelativeAge(snapshot.ageSeconds(nowUnix: nowUnix)))\(blk)").font(.caption).monospacedDigit().foregroundStyle(.secondary)
                    }
                }
                Spacer()
                if isLoading && snapshot != nil { ProgressView().controlSize(.small).accessibilityLabel("Refreshing pool statistics") }
                if let onRefresh, snapshot != nil || isLoading { Button("Refresh", action: onRefresh).controlSize(.small).disabled(isLoading) }
            }
            if let errorMessage { ShieldedWalletProblemText(message: errorMessage) }
            if let snapshot {
                let symbols = snapshot.availableTokenSymbols, activeSymbol = resolveSelectedSymbol(from: symbols), stale = snapshot.isStale(nowUnix: nowUnix)
                let tokenStats = snapshot.tokenStats(forSymbol: activeSymbol)
                let myDeposits = ownDepositAmounts[activeSymbol.uppercased()] ?? ownDepositAmounts[activeSymbol == "ETH" ? "WETH" : activeSymbol] ?? []

                HStack(spacing: 12) {
                    if symbols.count > 1 {
                        let binding = Binding(get: { resolveSelectedSymbol(from: symbols) }, set: { selectedToken = $0; selectedTree = nil; inspectedExactId = nil })
                        if symbols.count <= 3 {
                            Picker("Token", selection: binding) { ForEach(symbols, id: \.self) { Text($0).tag($0) } }
                                .pickerStyle(.segmented).labelsHidden().frame(maxWidth: 180).accessibilityLabel("Pool token")
                        } else {
                            Picker("Token", selection: binding) { ForEach(symbols, id: \.self) { Text($0).tag($0) } }
                                .pickerStyle(.menu).labelsHidden().frame(maxWidth: 140).accessibilityLabel("Pool token")
                        }
                    }
                    Picker("Flow", selection: $showExits) {
                        Text("Deposits").tag(false); Text("Exits").tag(true)
                    }.pickerStyle(.segmented).labelsHidden().frame(width: 146).accessibilityLabel("Deposits or exits")
                    Menu("At least \(minExactCount)") {
                        ForEach([2, 5, 10, 30], id: \.self) { n in Button("At least \(n)") { minExactCount = n } }
                    }.controlSize(.small).fixedSize()
                    Spacer()
                    if !myDeposits.isEmpty {
                        Toggle("Include my notes", isOn: $includeMyNotes).toggleStyle(.switch).controlSize(.mini).font(.caption)
                    }
                }

                if stale {
                    InlineNoticeBanner(
                        "Bucket prefills and unique-amount guidance are paused until fresh pool stats are loaded.",
                        title: snapshot.isAheadOfClock(nowUnix: nowUnix) ? "Pool timestamp is ahead of this Mac’s clock" : "Pool data is out of date (\(formatRelativeAge(snapshot.ageSeconds(nowUnix: nowUnix))))",
                        tone: .attention, symbol: "clock.badge.exclamationmark")
                }

                if let ts = tokenStats {
                    summaryStrip(ts: ts, snapshot: snapshot)
                    if snapshot.isPrivacyPoolsV2 {
                        aspSummaryBar(snapshot: snapshot)
                    } else if !ts.trees.isEmpty {
                        treeStrip(ts: ts)
                    }
                    if !ts.sizeRanges.isEmpty || !ts.exactAmounts.isEmpty {
                        PoolDistributionChart(
                            tokenStats: ts, showExits: showExits, selectedTree: showExits ? nil : selectedTree,
                            minExactCount: minExactCount, ownDeposits: includeMyNotes ? myDeposits : [],
                            inspectedId: $inspectedExactId,
                            onUseAmount: (!stale && onSelectBucketAmount != nil) ? { onSelectBucketAmount?(activeSymbol, $0) } : nil
                        )
                    }
                }

                let buckets = snapshot.buckets(forTokenSymbol: activeSymbol)
                if (tokenStats?.sizeRanges.isEmpty ?? true) && (tokenStats?.exactAmounts.isEmpty ?? true) {
                    if buckets.isEmpty {
                        Text("No observed \(activeSymbol) pool activity in this scan window yet.").font(.callout).foregroundStyle(.secondary).padding(.vertical, 6)
                    } else {
                        let maxCount = max(1, snapshot.maxBucketEventCount(forTokenSymbol: activeSymbol))
                        VStack(spacing: 8) {
                            ForEach(buckets) { b in
                                PoolBucketRow(bucket: b, maxEventCount: maxCount, isStale: stale, canPrefill: !stale && onSelectBucketAmount != nil) {
                                    onSelectBucketAmount?(b.tokenSymbol, b.bucketAmountDecimal)
                                }
                            }
                        }.animation(reduceMotion ? .easeOut(duration: 0.15) : .spring(response: 0.3, dampingFraction: 1.0), value: activeSymbol)
                    }
                }
                HStack(alignment: .top, spacing: 6) {
                    Image(systemName: "info.circle").font(.caption).foregroundStyle(.secondary).padding(.top, 1).accessibilityHidden(true)
                    Text(snapshot.disclaimer).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                }.padding(.top, 2)
            } else if isLoading {
                HStack(spacing: 8) { ProgressView().controlSize(.small); Text("Scanning on-chain pool activity over Tor…").font(.callout).foregroundStyle(.secondary) }.padding(.vertical, 8)
            } else {
                VStack(alignment: .leading, spacing: 6) {
                    Text("Pool statistics haven’t been loaded yet.").font(.callout).foregroundStyle(.secondary)
                    if let onRefresh { Button("Load pool stats", action: onRefresh).controlSize(.small) }
                }.padding(.vertical, 4)
            }
        }
    }

    private func summaryStrip(ts: PoolTokenStats, snapshot: PoolAnonymitySnapshot) -> some View {
        HStack(spacing: 18) {
            metricCell("Pool balance", value: "\(ShieldedDecimalParser.formattedDisplay(ts.poolBalanceDecimal, maxFractionDigits: 2)) \(ts.tokenSymbol)")
            metricCell("Deposits", value: "\(ts.deposits24h.formatted()) 24h · \(ts.deposits30d.formatted()) 30d")
            metricCell("Exits", value: "\(ts.exits24h.formatted()) 24h · \(ts.exits30d.formatted()) 30d")
            Spacer()
        }
        .padding(.horizontal, 10).padding(.vertical, 8)
        .background(Color.primary.opacity(0.035), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
    }

    private func metricCell(_ title: String, value: String) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(title).font(.caption2).foregroundStyle(.secondary)
            Text(value).font(.callout.weight(.semibold)).monospacedDigit()
        }
    }

    private func aspSummaryBar(snapshot: PoolAnonymitySnapshot) -> some View {
        HStack(spacing: 10) {
            Image(systemName: "checkmark.shield").foregroundStyle(.secondary)
            if let leaves = snapshot.aspApprovedLeafCount, leaves > 0 {
                Text("ASP Approved Set: \(leaves.formatted()) verified deposits").font(.caption.weight(.medium)).monospacedDigit()
            } else {
                Text("Run Sync ASP to load verified association-set leaf count.").font(.caption).foregroundStyle(.secondary)
            }
            Spacer()
            InfoButton("ASP Association Set", note: "Privacy Pools v2 verifies all approved deposit labels locally against ASPRegistry.latestASPRoot() via bulk download — never per-label queries.")
        }
        .padding(.horizontal, 10).padding(.vertical, 7)
        .background(Color.primary.opacity(0.03), in: RoundedRectangle(cornerRadius: 7, style: .continuous))
    }

    private func treeStrip(ts: PoolTokenStats) -> some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 8) {
                treeTile(title: "All trees", badge: nil, progress: nil, subtitle: "\(ts.totalDeposits.formatted()) deposits", selected: selectedTree == nil) { selectedTree = nil }
                ForEach(ts.trees) { t in
                    treeTile(
                        title: "#\(t.treeNumber)",
                        badge: t.isCurrent ? "current" : nil,
                        progress: Double(t.fillPercent) / 100.0,
                        subtitle: "\(t.depositCount.formatted()) deposits",
                        selected: selectedTree == t.treeNumber
                    ) { selectedTree = t.treeNumber }
                }
            }
        }
    }

    private func treeTile(title: String, badge: String?, progress: Double?, subtitle: String, selected: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            VStack(alignment: .leading, spacing: 5) {
                HStack(spacing: 5) {
                    Text(title).font(.caption.weight(.semibold)).monospacedDigit()
                    if let badge { Text(badge).font(.caption2).foregroundStyle(.secondary).padding(.horizontal, 5).padding(.vertical, 1).overlay(Capsule().strokeBorder(Color.secondary.opacity(0.35))) }
                }
                if let progress {
                    HStack(spacing: 5) {
                        ProgressView(value: min(1, max(0, progress))).progressViewStyle(.linear).frame(width: 56)
                        Text(progress >= 0.995 ? "Full" : "\(Int((progress * 100).rounded()))%").font(.caption2).monospacedDigit().foregroundStyle(.secondary)
                    }
                }
                Text(subtitle).font(.caption2).monospacedDigit().foregroundStyle(.secondary)
            }
            .padding(.horizontal, 10).padding(.vertical, 7)
            .frame(minWidth: 108, alignment: .leading)
            .background(selected ? Color.accentColor.opacity(0.12) : Color.primary.opacity(0.03), in: RoundedRectangle(cornerRadius: 7, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 7, style: .continuous).strokeBorder(selected ? Color.accentColor : Color.primary.opacity(0.1), lineWidth: selected ? 1.2 : 0.7))
        }.buttonStyle(.plain)
    }

    private func resolveSelectedSymbol(from symbols: [String]) -> String { (!selectedToken.isEmpty && symbols.contains(selectedToken)) ? selectedToken : (symbols.first ?? "") }
    private func formatRelativeAge(_ s: Int64) -> String { s < 60 ? "just now" : (s < 3600 ? "\(s / 60)m ago" : (s < 86400 ? "\(s / 3600)h ago" : "\(s / 86400)d ago")) }
    private func formatCutOff(_ s: Int) -> String { s < 60 ? "\(s)s" : (s < 3600 ? "\(s / 60) minutes" : (s / 3600 == 1 ? "1 hour" : "\(s / 3600) hours")) }
}

private struct PoolDistributionChart: View {
    let tokenStats: PoolTokenStats; let showExits: Bool; let selectedTree: UInt32?; let minExactCount: Int
    let ownDeposits: [Decimal]; @Binding var inspectedId: String?; let onUseAmount: ((String) -> Void)?

    private var visibleRanges: [PoolSizeRangeBucket] { tokenStats.sizeRanges.filter { $0.count(isExit: showExits, tree: selectedTree) > 0 && $0.minValue > 0 && $0.maxValue > $0.minValue } }
    private var visibleExacts: [PoolExactAmountStat] { tokenStats.exactAmounts.filter { $0.count(isExit: showExits, tree: selectedTree) >= minExactCount && $0.doubleValue > 0 } }

    private var domainLog: (minLog: Double, maxLog: Double) {
        var vals: [Double] = []
        for r in visibleRanges { vals.append(log10(r.minValue)); vals.append(log10(r.maxValue)) }
        for e in visibleExacts { vals.append(log10(e.doubleValue)) }
        guard let lo = vals.min(), let hi = vals.max() else { return (-3, 3) }
        return hi > lo ? (floor(lo), max(floor(lo) + 1, ceil(hi))) : (floor(lo) - 1, floor(lo) + 1)
    }

    private var maxY: Int {
        max(1, max(visibleRanges.map { $0.count(isExit: showExits, tree: selectedTree) }.max() ?? 0,
                   visibleExacts.map { $0.count(isExit: showExits, tree: selectedTree) }.max() ?? 0))
    }

    var body: some View {
        let dom = domainLog, span = max(0.5, dom.maxLog - dom.minLog), peak = maxY
        let inspected = visibleExacts.first { $0.id == inspectedId } ?? visibleExacts.max { $0.count(isExit: showExits, tree: selectedTree) < $1.count(isExit: showExits, tree: selectedTree) }
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text("\(showExits ? "Exits" : "Deposits") · \(selectedTree.map { "tree #\($0)" } ?? "all trees") · lines: amounts ≥ \(minExactCount)")
                    .font(.caption).foregroundStyle(.secondary)
                Spacer()
                if inspectedId != nil { Button("Reset") { inspectedId = nil }.font(.caption).buttonStyle(.plain).foregroundStyle(Color.accentColor) }
            }
            if visibleRanges.isEmpty && visibleExacts.isEmpty {
                Text("No \(showExits ? "exits" : "deposits") match the current filter.").font(.caption).foregroundStyle(.secondary).padding(.vertical, 12)
            } else {
            GeometryReader { geo in
                let w = max(1, geo.size.width), h = max(1, geo.size.height - 18)
                ZStack(alignment: .bottomLeading) {
                    // Subtle gridlines
                    ForEach([0.25, 0.5, 0.75, 1.0], id: \.self) { frac in
                        Path { p in let y = h * (1 - frac); p.move(to: CGPoint(x: 0, y: y)); p.addLine(to: CGPoint(x: w, y: y)) }
                            .stroke(Color.primary.opacity(0.06), lineWidth: 0.7)
                    }
                    // Coarse power-of-2 range bars
                    ForEach(visibleRanges) { r in
                        let x0 = CGFloat((log10(r.minValue) - dom.minLog) / span) * w
                        let x1 = CGFloat((log10(r.maxValue) - dom.minLog) / span) * w
                        let bh = max(2, CGFloat(Double(r.count(isExit: showExits, tree: selectedTree)) / Double(peak)) * (h - 6))
                        RoundedRectangle(cornerRadius: 2, style: .continuous)
                            .fill(Color.primary.opacity(0.14))
                            .frame(width: max(3, x1 - x0 - 2), height: bh)
                            .position(x: (x0 + x1) / 2, y: h - bh / 2)
                    }
                    // Own note markers (and ±5% correlation band when viewing Exits)
                    ForEach(Array(ownDeposits.enumerated()), id: \.offset) { _, dep in
                        let dv = NSDecimalNumber(decimal: dep).doubleValue
                        if dv > 0 {
                            let x = CGFloat((log10(dv) - dom.minLog) / span) * w
                            if x >= 0 && x <= w {
                                if showExits {
                                    let xLo = CGFloat((log10(dv * 0.95) - dom.minLog) / span) * w
                                    let xHi = CGFloat((log10(dv * 1.05) - dom.minLog) / span) * w
                                    Rectangle().fill(Color.orange.opacity(0.16)).frame(width: max(6, xHi - xLo), height: h).position(x: (xLo + xHi) / 2, y: h / 2)
                                }
                                Rectangle().fill(Color.orange.opacity(0.85)).frame(width: 1.5, height: h).position(x: x, y: h / 2)
                            }
                        }
                    }
                    // Bright vertical exact-amount spikes
                    ForEach(visibleExacts) { e in
                        let x = CGFloat((log10(e.doubleValue) - dom.minLog) / span) * w
                        let c = e.count(isExit: showExits, tree: selectedTree)
                        let sh = max(4, CGFloat(Double(c) / Double(peak)) * (h - 6))
                        let isSel = inspected?.id == e.id
                        Button { inspectedId = e.id } label: {
                            Capsule().fill(isSel ? Color.accentColor : Color.primary.opacity(0.72))
                                .frame(width: isSel ? 3.5 : 2, height: sh)
                                .padding(.horizontal, 3).contentShape(Rectangle())
                        }.buttonStyle(.plain).position(x: x, y: h - sh / 2)
                            .help("\(ShieldedDecimalParser.formattedDisplay(e.amountDecimal)) \(tokenStats.tokenSymbol): \(c) \(showExits ? "exits" : "deposits")")
                    }
                    // Log10 X-axis ticks
                    let minP = Int(dom.minLog), maxP = Int(dom.maxLog), stepP = max(1, (maxP - minP + 7) / 8)
                    ForEach(Array(stride(from: minP, through: maxP, by: stepP)), id: \.self) { p in
                        let x = CGFloat((Double(p) - dom.minLog) / span) * w
                        Text(formatTick(pow(10.0, Double(p)))).font(.system(size: 9)).monospacedDigit().foregroundStyle(.secondary)
                            .position(x: min(max(18, x), max(18, w - 18)), y: h + 10)
                    }
                }
            }.frame(height: 154).clipped()
            }

            if let sel = inspected {
                let matchingRange = visibleRanges.first { sel.doubleValue >= $0.minValue && sel.doubleValue <= $0.maxValue }
                HStack(alignment: .top, spacing: 14) {
                    VStack(alignment: .leading, spacing: 3) {
                        Text("\(ShieldedDecimalParser.formattedDisplay(sel.amountDecimal)) \(tokenStats.tokenSymbol)").font(.callout.weight(.semibold)).monospacedDigit()
                        Text("\(showExits ? "Exits" : "Deposits"): \(sel.count(isExit: showExits, tree: selectedTree).formatted()) · Last 30d: \((showExits ? sel.exitCount30d : sel.depositCount30d).formatted())")
                            .font(.caption).monospacedDigit().foregroundStyle(.secondary)
                        if let mr = matchingRange {
                            Text("Size range \(mr.minDecimal)–\(mr.maxDecimal) \(tokenStats.tokenSymbol): \(mr.count(isExit: showExits, tree: selectedTree).formatted()) total")
                                .font(.caption2).monospacedDigit().foregroundStyle(.secondary)
                        }
                        if !showExits && !sel.depositsByTree.isEmpty {
                            let breakdown = sel.depositsByTree.keys.sorted { (Int($0) ?? 0) < (Int($1) ?? 0) }
                                .map { "Tree #\($0): \(sel.depositsByTree[$0] ?? 0)" }.joined(separator: " · ")
                            Text(breakdown).font(.caption2).monospacedDigit().foregroundStyle(.tertiary)
                        }
                    }
                    Spacer()
                    if let onUseAmount {
                        Button("Use \(ShieldedDecimalParser.formattedDisplay(sel.amountDecimal))") { onUseAmount(sel.amountDecimal) }.controlSize(.small).buttonStyle(.cloakPush)
                    }
                }
                .padding(.horizontal, 10).padding(.vertical, 8)
                .background(Color.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 7, style: .continuous))
            }

            HStack(spacing: 14) {
                HStack(spacing: 5) { RoundedRectangle(cornerRadius: 2).fill(Color.primary.opacity(0.2)).frame(width: 10, height: 10); Text("All \(showExits ? "exits" : "deposits") in size range").font(.caption2).foregroundStyle(.secondary) }
                HStack(spacing: 5) { Capsule().fill(Color.primary.opacity(0.75)).frame(width: 2.5, height: 10); Text("\(showExits ? "Exits" : "Deposits") of exactly this amount").font(.caption2).foregroundStyle(.secondary) }
                if !ownDeposits.isEmpty {
                    HStack(spacing: 5) { Rectangle().fill(Color.orange).frame(width: 2, height: 10); Text(showExits ? "Your deposits (±5%)" : "Your deposits").font(.caption2).foregroundStyle(.secondary) }
                }
            }
        }
    }

    private func formatTick(_ v: Double) -> String {
        if !v.isFinite || v <= 0 { return "0" }
        if v >= 1e15 { return String(format: "%.0e", v) }
        if v >= 1000 { return Int(v.rounded()).formatted() }
        if v >= 1 { return String(format: "%.0f", v) }
        if v < 1e-6 { return String(format: "%.0e", v) }
        return ShieldedDecimalParser.formattedDisplay(String(format: "%.6f", v))
    }
}

struct ShieldedPrivacyChecksCard: View {
    let report: PoolAdviceReport
    let onSelectAmount: ((String) -> Void)?
    @State private var showingCommonPopover = false

    var body: some View {
        if !report.factors.isEmpty {
            VStack(alignment: .leading, spacing: 7) {
                let (label, tint): (String, Color) = switch report.linkabilityRisk {
                    case .low: ("Low linkability risk", .green)
                    case .medium: ("Medium linkability risk", .orange)
                    case .high: ("High linkability risk", .red)
                }
                let waitLabel = report.recommendedWaitHours.map { $0 >= 48 ? "Wait ~\($0 / 24)d+" : "Wait ~\($0)h+" }
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 6) {
                        ShieldedWalletPill(words: label, color: tint).fixedSize()
                        if let waitLabel { ShieldedWalletPill(words: waitLabel, color: .orange).fixedSize() }
                        Spacer(minLength: 6)
                        if let safe = report.suggestedSafeAmount, let onSelectAmount {
                            Button("Snap to \(safe) \(report.tokenSymbol)") { onSelectAmount(safe) }.buttonStyle(.cloakPush).controlSize(.mini).fixedSize()
                        }
                    }
                    VStack(alignment: .leading, spacing: 5) {
                        HStack(spacing: 6) {
                            ShieldedWalletPill(words: label, color: tint).fixedSize()
                            if let waitLabel { ShieldedWalletPill(words: waitLabel, color: .orange).fixedSize() }
                        }
                        if let safe = report.suggestedSafeAmount, let onSelectAmount {
                            Button("Snap to \(safe) \(report.tokenSymbol)") { onSelectAmount(safe) }.buttonStyle(.cloakPush).controlSize(.mini).fixedSize()
                        }
                    }
                }
                ForEach(report.factors) { row in
                    VStack(alignment: .leading, spacing: 5) {
                        HStack(alignment: .top, spacing: 7) {
                            Image(systemName: icon(for: row.level)).font(.caption).foregroundStyle(color(for: row.level)).padding(.top, 2).accessibilityHidden(true)
                            Text(row.text).font(.caption).foregroundStyle(.primary).fixedSize(horizontal: false, vertical: true)
                            Spacer(minLength: 4)
                            if row.detailKind == .railgunTrees {
                                InfoButton("RAILGUN Merkle trees", note: "RAILGUN stores shielded commitments in 65,536-leaf Merkle trees. Notes only mix with other deposits inside the same tree.")
                            } else if row.detailKind == .privacyPoolsAsp {
                                InfoButton("ASP Association Set", note: "Privacy Pools v2 verifies approved deposits in bulk against ASPRegistry.latestASPRoot() over isolated Tor circuits.")
                            }
                        }
                        if row.detailKind == .commonAmounts && !report.commonAmounts.isEmpty && !report.isExitMode {
                            commonAmountsButton(label: "Show common amounts").padding(.leading, 20)
                        }
                    }
                }
                if report.isExitMode && !report.commonAmounts.isEmpty {
                    commonAmountsButton(label: "Show common exit amounts").padding(.top, 2)
                }
            }
            .padding(10)
            .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(Color.secondary.opacity(0.32), style: StrokeStyle(lineWidth: 1, dash: [3, 3])))
        }
    }

    private func commonAmountsButton(label: String) -> some View {
        Button { showingCommonPopover = true } label: {
            Label(label, systemImage: "chart.bar.xaxis").font(.caption)
        }
        .buttonStyle(.cloakPush).controlSize(.small)
        .popover(isPresented: $showingCommonPopover, arrowEdge: .bottom) {
            CommonAmountsPopover(tokenSymbol: report.tokenSymbol, isExit: report.isExitMode, options: report.commonAmounts) { chosen in
                onSelectAmount?(chosen)
                showingCommonPopover = false
            }
        }
    }

    private func icon(for level: PrivacyFactorLevel) -> String {
        switch level { case .good: "checkmark.circle"; case .caution: "exclamationmark.triangle"; case .bad: "exclamationmark.circle" }
    }
    private func color(for level: PrivacyFactorLevel) -> Color {
        switch level { case .good: .green; case .caution: .orange; case .bad: .red }
    }
}

struct CommonAmountsPopover: View {
    let tokenSymbol: String; let isExit: Bool; let options: [CommonAmountOption]; let onSelect: (String) -> Void
    private var maxCount: Int { max(1, options.map(\.count).max() ?? 1) }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(isExit ? "Common \(tokenSymbol) exit amounts" : "Common \(tokenSymbol) amounts").font(.subheadline.weight(.semibold))
            VStack(spacing: 4) {
                ForEach(options) { opt in
                    let barRatio = opt.count > 0 ? max(0.06, Double(opt.count) / Double(maxCount)) : 0
                    let isAlert = opt.isEntered && opt.count <= 1
                    Button {
                        if !opt.isEntered { onSelect(opt.amountDecimal) }
                    } label: {
                        HStack(spacing: 10) {
                            Text(opt.isEntered ? "\(ShieldedDecimalParser.formattedDisplay(opt.amountDecimal)) · yours" : ShieldedDecimalParser.formattedDisplay(opt.amountDecimal))
                                .font(.caption.monospacedDigit().weight(opt.isEntered ? .semibold : .regular))
                                .foregroundStyle(isAlert ? Color.red : (opt.isEntered ? Color.accentColor : .primary))
                                .frame(width: 112, alignment: .trailing)
                            GeometryReader { g in
                                if barRatio > 0 {
                                    Capsule().fill(opt.isEntered ? Color.accentColor.opacity(0.8) : Color.secondary.opacity(0.55))
                                        .frame(width: max(6, g.size.width * barRatio), height: 6)
                                        .frame(maxHeight: .infinity, alignment: .center)
                                }
                            }.frame(width: 110, height: 14)
                            Text(opt.count.formatted()).font(.caption.monospacedDigit().weight(opt.isEntered ? .semibold : .regular))
                                .foregroundStyle(isAlert ? Color.red : .secondary).frame(width: 38, alignment: .trailing)
                        }
                        .padding(.horizontal, 6).padding(.vertical, 3)
                        .contentShape(RoundedRectangle(cornerRadius: 5))
                    }
                    .buttonStyle(.plain)
                    .opacity(opt.withinBalance || opt.isEntered ? 1 : 0.42)
                    .disabled(opt.isEntered)
                }
            }
            Text("Click an amount to use it.").font(.caption2).foregroundStyle(.secondary).padding(.top, 2)
        }.padding(14).frame(minWidth: 296)
    }
}

private struct PoolBucketRow: View {
    let bucket: PoolBucketStat; let maxEventCount: Int; let isStale, canPrefill: Bool; let onSelect: () -> Void
    private var ratio: Double { maxEventCount > 0 && bucket.totalEventCount > 0 ? min(1, max(0.04, Double(bucket.totalEventCount) / Double(maxEventCount))) : 0 }
    private var a11y: String { "\(bucket.depositCount) \(bucket.depositCount == 1 ? "deposit" : "deposits"), \(bucket.exitCount) \(bucket.exitCount == 1 ? "withdrawal" : "withdrawals") in \(bucket.windowDays) \(bucket.windowDays == 1 ? "day" : "days")" }
    var body: some View {
        let content = VStack(alignment: .leading, spacing: 5) {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Text(bucket.formattedAmountLabel).font(.body.weight(.medium)).monospacedDigit(); Spacer()
                HStack(spacing: 10) { Text("\(bucket.depositCount) in"); Text("\(bucket.exitCount) out"); Text("\(bucket.windowDays)d") }.monospacedDigit().font(.caption).foregroundStyle(.secondary)
                if canPrefill { Text("Use").font(.caption.weight(.medium)).foregroundStyle(Color.accentColor) }
            }
            GeometryReader { p in
                ZStack(alignment: .leading) {
                    Capsule().fill(Color.primary.opacity(0.07))
                    Capsule().fill(isStale ? Color.secondary.opacity(0.35) : Color.accentColor.opacity(0.75)).frame(width: ratio > 0 ? max(6, p.size.width * ratio) : 0)
                }
            }.frame(height: 5).accessibilityHidden(true)
        }.padding(.horizontal, 10).padding(.vertical, 7).contentShape(RoundedRectangle(cornerRadius: 7, style: .continuous))
        if canPrefill {
            Button(action: onSelect) { content }.buttonStyle(.plain).hover(RoundedRectangle(cornerRadius: 7, style: .continuous))
                .accessibilityElement(children: .ignore).accessibilityLabel("\(bucket.formattedAmountLabel) bucket").accessibilityValue(a11y).accessibilityHint("Prefills \(bucket.formattedAmountLabel)")
        } else {
            content.opacity(isStale ? 0.65 : 1).accessibilityElement(children: .ignore).accessibilityLabel("\(bucket.formattedAmountLabel) bucket").accessibilityValue("\(a11y)\(isStale ? ", stale" : "")")
        }
    }
}

struct ShieldedPrivacyHintsBanner: View {
    let hints: [PrivacyHint]; let tokenSymbol: String; let onApplySuggestedAmount: ((String) -> Void)?
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    init(hints: [PrivacyHint], tokenSymbol: String, onApplySuggestedAmount: ((String) -> Void)? = nil) {
        self.hints = hints; self.tokenSymbol = tokenSymbol; self.onApplySuggestedAmount = onApplySuggestedAmount
    }
    init(context: ShieldedHintContext, thresholds: ShieldedPrivacyHintEngine.Thresholds = .standard, onApplySuggestedAmount: ((String) -> Void)? = nil) {
        self.init(hints: ShieldedPrivacyHintEngine.evaluate(context, thresholds: thresholds), tokenSymbol: context.tokenSymbol, onApplySuggestedAmount: onApplySuggestedAmount)
    }

    var body: some View {
        if !hints.isEmpty {
            VStack(alignment: .leading, spacing: 8) {
                ForEach(hints) { hint in
                    InlineNoticeBanner(text: hint.detail, title: hint.title, tone: hint.severity == .caution ? .attention : .off,
                        symbol: hint.severity == .caution ? "exclamationmark.triangle.fill" : "info.circle.fill") {
                        if let suggested = hint.suggestedBucketAmount, let onApplySuggestedAmount {
                            Button("Use \(ShieldedDecimalParser.formattedDisplay(suggested)) \(tokenSymbol)") { onApplySuggestedAmount(suggested) }.controlSize(.small).buttonStyle(.cloakPush)
                        }
                    }
                }
            }.animation(reduceMotion ? .easeOut(duration: 0.15) : .spring(response: 0.28, dampingFraction: 1.0), value: hints)
        }
    }
}

struct ShieldedWalletNotesView: View {
    let snapshot: ShieldedNotesSnapshot?; let isLoading: Bool; let errorMessage: String?; let onRefresh: (() -> Void)?
    @State private var showSpentNotes = false
    @State private var visibleSpendableCount = 50; @State private var visibleLockedCount = 50; @State private var visibleSpentCount = 50
    private static let pageSize = 50

    init(snapshot: ShieldedNotesSnapshot?, isLoading: Bool = false, errorMessage: String? = nil, onRefresh: (() -> Void)? = nil) {
        self.snapshot = snapshot; self.isLoading = isLoading; self.errorMessage = errorMessage; self.onRefresh = onRefresh
    }

    var body: some View {
        TimelineView(.everyMinute) { content(nowUnix: Int64($0.date.timeIntervalSince1970)) }
            .onChange(of: snapshot?.chainId) { visibleSpendableCount = Self.pageSize; visibleLockedCount = Self.pageSize; visibleSpentCount = Self.pageSize }
    }

    @ViewBuilder private func content(nowUnix: Int64) -> some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack(spacing: 8) {
                Text("Shielded notes").font(.headline)
                if let snapshot { Text("Block \(snapshot.asOfBlock.formatted())").font(.caption).monospacedDigit().foregroundStyle(.secondary) }
                Spacer()
                if isLoading { ProgressView().controlSize(.small).accessibilityLabel("Refreshing shielded notes") }
                if let onRefresh { Button("Refresh", action: onRefresh).controlSize(.small).disabled(isLoading) }
            }
            if let errorMessage { ShieldedWalletProblemText(message: errorMessage) }
            if let snapshot {
                let spendable = snapshot.spendableNotes, locked = snapshot.lockedNotes, spent = snapshot.spentNotes
                if spendable.isEmpty && locked.isEmpty && spent.isEmpty {
                    Text("No shielded notes found for this wallet yet.").font(.callout).foregroundStyle(.secondary).padding(.vertical, 6)
                } else {
                    noteGroup(title: "Spendable", emptyText: "No spendable notes right now.", notes: spendable, visibleCount: $visibleSpendableCount, nowUnix: nowUnix)
                    noteGroup(title: "Locked", emptyText: "No locked or pending notes.", notes: locked, visibleCount: $visibleLockedCount, nowUnix: nowUnix)
                    if !spent.isEmpty {
                        DisclosureGroup(isExpanded: $showSpentNotes) {
                            pagedNotesList(spent, visibleCount: $visibleSpentCount, nowUnix: nowUnix).padding(.top, 6)
                        } label: {
                            HStack(spacing: 6) {
                                Text("Spent notes").font(.subheadline.weight(.medium)).foregroundStyle(.secondary)
                                Text("\(spent.count)").font(.caption).monospacedDigit().foregroundStyle(.secondary)
                            }
                        }
                    }
                }
            } else if isLoading {
                HStack(spacing: 8) { ProgressView().controlSize(.small); Text("Loading shielded notes…").font(.callout).foregroundStyle(.secondary) }.padding(.vertical, 8)
            } else {
                Text("Sync the wallet to inspect individual spendable and locked notes.").font(.callout).foregroundStyle(.secondary)
            }
        }
    }

    private func noteGroup(title: String, emptyText: String, notes: [ShieldedNoteRecord], visibleCount: Binding<Int>, nowUnix: Int64) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 6) { Text(title).font(.subheadline.weight(.semibold)); Text("\(notes.count)").font(.caption).monospacedDigit().foregroundStyle(.secondary) }
            if notes.isEmpty { Text(emptyText).font(.caption).foregroundStyle(.secondary).padding(.vertical, 2) }
            else { pagedNotesList(notes, visibleCount: visibleCount, nowUnix: nowUnix) }
        }
    }

    private func pagedNotesList(_ notes: [ShieldedNoteRecord], visibleCount: Binding<Int>, nowUnix: Int64) -> some View {
        let visible = Array(notes.prefix(visibleCount.wrappedValue))
        return LazyVStack(spacing: 0) {
            ForEach(Array(visible.enumerated()), id: \.element.id) { idx, note in
                if idx > 0 { Divider() }
                ShieldedNoteRow(note: note, nowUnix: nowUnix)
            }
            if notes.count > visibleCount.wrappedValue {
                let rem = notes.count - visibleCount.wrappedValue
                Button("Load \(min(Self.pageSize, rem)) more (\(rem) remaining)") { visibleCount.wrappedValue += Self.pageSize }.controlSize(.small).padding(.top, 8)
            }
        }
    }
}

private struct ShieldedNoteRow: View {
    let note: ShieldedNoteRecord; let nowUnix: Int64
    private var statusColor: Color { switch note.lockReason { case .spendable: .green; case .poiStandby, .unconfirmedBlock: .orange; case .inFlightBroadcast: .blue; case .spent: .secondary } }
    private var showsPill: Bool { note.lockReason != .spendable && note.lockReason != .spent }
    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Image(systemName: note.lockReason.systemImage).font(.callout).foregroundStyle(showsPill ? statusColor : .secondary).accessibilityHidden(true)
                Text(note.formattedAmount).font(.body.weight(.medium)).monospacedDigit().privacySensitive()
                if showsPill { ShieldedWalletPill(words: note.lockReason.shortTitle, color: statusColor) }
                Spacer()
                HStack(spacing: 4) {
                    Text(ShieldedActivityRedactor.shortenIdentifier(note.commitmentPrefix)).font(.caption.monospaced()).foregroundStyle(.secondary).tip("Note commitment prefix: \(note.commitmentPrefix)")
                    ShieldedCopyButton(text: note.commitmentPrefix, sensitive: true).buttonStyle(.borderless).accessibilityLabel("Copy commitment prefix")
                }
            }
            HStack(spacing: 8) {
                Text(note.lockReason.liveDetail(nowUnix: nowUnix)).font(.caption).monospacedDigit().foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                Spacer()
                if note.receivedAtUnix > 0 { Text(Date(timeIntervalSince1970: TimeInterval(note.receivedAtUnix)), format: .relative(presentation: .named)).font(.caption).monospacedDigit().foregroundStyle(.tertiary) }
                else { Text("Unknown time").font(.caption).foregroundStyle(.tertiary) }
            }.padding(.leading, 22)
        }.padding(.vertical, 8).accessibilityElement(children: .contain)
    }
}

struct ShieldedWalletActivityView: View {
    let snapshot: ShieldedActivitySnapshot?; let isLoading: Bool; let errorMessage: String?; let onRefresh: (() -> Void)?
    @State private var selectedFilter: ShieldedActionKind? = nil; @State private var showingExportSheet = false; @State private var visibleEntryCount = 50
    private static let pageSize = 50

    init(snapshot: ShieldedActivitySnapshot?, isLoading: Bool = false, errorMessage: String? = nil, onRefresh: (() -> Void)? = nil) {
        self.snapshot = snapshot; self.isLoading = isLoading; self.errorMessage = errorMessage; self.onRefresh = onRefresh
    }

    private var filteredEntries: [ShieldedActivityEntry] {
        guard let entries = snapshot?.entries else { return [] }
        let sorted = entries.sorted { $0.timestampUnix != $1.timestampUnix ? $0.timestampUnix > $1.timestampUnix : $0.id < $1.id }
        return selectedFilter.map { f in sorted.filter { $0.kind == f } } ?? sorted
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 8) {
                Text("Activity").font(.headline); Spacer()
                if isLoading { ProgressView().controlSize(.small).accessibilityLabel("Refreshing activity history") }
                if let snapshot, !snapshot.entries.isEmpty { Button("Export…") { showingExportSheet = true }.controlSize(.small) }
                if let onRefresh { Button("Refresh", action: onRefresh).controlSize(.small).disabled(isLoading) }
            }
            if let errorMessage { ShieldedWalletProblemText(message: errorMessage) }
            if let snapshot {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 6) {
                        ActivityFilterChip(title: "All", count: snapshot.entries.count, isSelected: selectedFilter == nil) { selectedFilter = nil }
                        ForEach(ShieldedActionKind.allCases) { k in
                            let c = snapshot.entries.count { $0.kind == k }
                            if c > 0 || selectedFilter == k { ActivityFilterChip(title: k.title, count: c, isSelected: selectedFilter == k) { selectedFilter = k } }
                        }
                    }.padding(.vertical, 1)
                }.accessibilityLabel("Filter activity by type")
                let entries = filteredEntries
                if entries.isEmpty {
                    Text(selectedFilter == nil ? "No shielded activity recorded yet." : "No \(selectedFilter!.title.lowercased()) entries.").font(.callout).foregroundStyle(.secondary).padding(.vertical, 8)
                } else {
                    LazyVStack(spacing: 0) {
                        ForEach(Array(entries.prefix(visibleEntryCount).enumerated()), id: \.element.id) { idx, e in
                            if idx > 0 { Divider() }
                            ShieldedActivityRow(entry: e)
                        }
                        if entries.count > visibleEntryCount {
                            let rem = entries.count - visibleEntryCount
                            Button("Load \(min(Self.pageSize, rem)) more (\(rem) remaining)") { visibleEntryCount += Self.pageSize }.controlSize(.small).padding(.top, 8)
                        }
                    }
                }
            } else if isLoading {
                HStack(spacing: 8) { ProgressView().controlSize(.small); Text("Loading encrypted activity…").font(.callout).foregroundStyle(.secondary) }.padding(.vertical, 8)
            } else {
                Text("Activity history stays encrypted on this Mac once recorded.").font(.callout).foregroundStyle(.secondary)
            }
        }
        .onChange(of: selectedFilter) { visibleEntryCount = Self.pageSize }
        .sheet(isPresented: $showingExportSheet) { if let snapshot { ShieldedActivityExportSheet(entries: filteredEntries, chainId: snapshot.chainId) } }
    }
}

private struct ActivityFilterChip: View {
    let title: String; let count: Int; let isSelected: Bool; let action: () -> Void
    var body: some View {
        Button(action: action) {
            HStack(spacing: 4) {
                if isSelected { Image(systemName: "checkmark").font(.caption2.weight(.semibold)).accessibilityHidden(true) }
                Text(title); Text("\(count)").monospacedDigit().foregroundStyle(isSelected ? Color.white.opacity(0.85) : .secondary)
            }.font(.caption.weight(isSelected ? .semibold : .regular)).foregroundStyle(isSelected ? Color.white : .primary)
                .padding(.horizontal, 10).padding(.vertical, 4).background(isSelected ? Color.accentColor : Color.primary.opacity(0.06), in: Capsule())
        }.buttonStyle(.plain).accessibilityAddTraits(isSelected ? [.isSelected] : []).accessibilityLabel("\(title), \(count) \(count == 1 ? "entry" : "entries")")
    }
}

private struct ShieldedActivityRow: View {
    let entry: ShieldedActivityEntry
    private var statusColor: Color { switch entry.status { case .confirmed: .green; case .poiStandby, .pending: .orange; case .failed: .red } }
    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Image(systemName: entry.kind.systemImage).font(.callout).foregroundStyle(.secondary).accessibilityHidden(true)
                Text(entry.kind.title).font(.body.weight(.medium))
                if entry.status != .confirmed { ShieldedWalletPill(words: entry.status.title, color: statusColor) }
                Spacer()
                Text(entry.formattedSignedAmount).font(.body.weight(.medium)).monospacedDigit().privacySensitive()
            }
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Text(entry.broadcastMode.title).font(.caption).foregroundStyle(.secondary)
                if !entry.counterpartyLabel.isEmpty {
                    let red = ShieldedActivityRedactor.redactFreeText(entry.counterpartyLabel)
                    Text("·").font(.caption).foregroundStyle(.tertiary).accessibilityHidden(true)
                    Text(red).font(.caption).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle).tip(red).privacySensitive()
                }
                Spacer()
                if !entry.txHash.isEmpty {
                    HStack(spacing: 3) {
                        Text(ShieldedActivityRedactor.shortenIdentifier(entry.txHash)).font(.caption.monospaced()).foregroundStyle(.secondary).tip(entry.txHash)
                        ShieldedCopyButton(text: entry.txHash, sensitive: true).buttonStyle(.borderless).accessibilityLabel("Copy transaction hash")
                    }
                }
            }.padding(.leading, 22)
            HStack(spacing: 8) {
                Text("Fee: \(ShieldedDecimalParser.formattedDisplay(entry.feeDecimal)) \(entry.tokenSymbol)").font(.caption).monospacedDigit().foregroundStyle(.tertiary)
                Spacer()
                if entry.timestampUnix > 0 {
                    let dt = Date(timeIntervalSince1970: TimeInterval(entry.timestampUnix))
                    Text(dt, format: .relative(presentation: .named)).font(.caption).monospacedDigit().foregroundStyle(.tertiary).tip(dt.formatted(date: .abbreviated, time: .shortened))
                } else { Text("Unknown time").font(.caption).foregroundStyle(.tertiary) }
            }.padding(.leading, 22)
        }.padding(.vertical, 8).accessibilityElement(children: .contain)
    }
}

struct ShieldedActivityExportSheet: View {
    let entries: [ShieldedActivityEntry]; let chainId: UInt64
    @Environment(\.dismiss) private var dismiss
    @State private var format: ShieldedActivityExporter.Format = .csv
    @State private var redactionMode: ActivityRedactionMode = .redacted
    @State private var saveError: String?; @State private var savedNotice: String?
    @State private var isWriting = false; @State private var isCopying = false; @State private var copied = false
    @State private var previewTimestampUnix = Int64(Date().timeIntervalSince1970)

    private var busy: Bool { isWriting || isCopying }

    nonisolated private static func renderPayload(
        entries: [ShieldedActivityEntry],
        format: ShieldedActivityExporter.Format,
        mode: ActivityRedactionMode,
        chainId: UInt64,
        exportedAtUnix: Int64,
        totalEntryCount: Int? = nil
    ) -> String {
        format == .csv
            ? ShieldedActivityExporter.exportCSV(entries, mode: mode)
            : ShieldedActivityExporter.exportPlainText(entries, mode: mode, chainId: chainId, exportedAtUnix: exportedAtUnix, totalEntryCount: totalEntryCount)
    }

    private var previewText: String {
        let limit = format == .csv ? 5 : 3
        let slice = ShieldedActivityExporter.topDeterministically(entries, limit: limit)
        let body = Self.renderPayload(
            entries: slice, format: format, mode: redactionMode,
            chainId: chainId, exportedAtUnix: previewTimestampUnix, totalEntryCount: entries.count
        ).trimmingCharacters(in: .newlines)
        return entries.count > slice.count ? "\(body)\n…" : body
    }

    var body: some View {
        ActionSheetChrome(title: "Export shielded activity", width: 540, minWidth: 340, minHeight: 440, height: 540, onDismissRequest: { if !busy { dismiss() } }) {
            VStack(alignment: .leading, spacing: 10) {
                Form {
                    Section {
                        Picker("Format", selection: $format) { ForEach(ShieldedActivityExporter.Format.allCases) { Text($0.title).tag($0) } }.pickerStyle(.segmented).disabled(busy)
                        Picker("Privacy", selection: $redactionMode) { ForEach(ActivityRedactionMode.allCases) { Text($0.title).tag($0) } }.pickerStyle(.radioGroup).disabled(busy)
                    } footer: { Text(redactionMode.summary) }
                    if redactionMode == .full {
                        Section { InlineNoticeBanner("Unredacted exports contain full 0zk addresses, public 0x addresses, and transaction hashes. Store the file securely.", tone: .attention) }
                    }
                    Section("Preview (\(entries.count.formatted()) \(entries.count == 1 ? "entry" : "entries"))") {
                        if entries.isEmpty {
                            Text("No shielded activity entries match the current filter.")
                                .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        } else {
                            ScrollView([.horizontal, .vertical]) {
                                Text(previewText).font(.caption.monospaced()).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
                            }
                            .frame(minHeight: 110, idealHeight: 140).privacySensitive(redactionMode == .full)
                        }
                    }
                }.formStyle(.grouped)
                if let saveError { ShieldedWalletProblemText(message: saveError).padding(.horizontal, 18) }
                else if let savedNotice {
                    Label(savedNotice, systemImage: "checkmark.circle.fill")
                        .font(.callout).foregroundStyle(.green)
                        .lineLimit(1).truncationMode(.middle).help(savedNotice)
                        .padding(.horizontal, 18)
                }
            }
        } footer: {
            Button(action: copyPayloadLazily) {
                Label(copied ? (redactionMode == .full ? "Copied · 30s" : "Copied") : (isCopying ? "Copying…" : "Copy"), systemImage: copied ? "checkmark" : "doc.on.doc")
            }
            .controlSize(.small).fixedSize()
            .disabled(entries.isEmpty || busy)
            .help(redactionMode == .full ? "Copy (this Mac only · clears automatically after 30s)" : "Copy (this Mac only)")
            Spacer()
            Button("Cancel") { dismiss() }.keyboardShortcut(.cancelAction).disabled(busy).fixedSize()
            Button(isWriting ? "Saving…" : "Save…", action: presentSavePanel).keyboardShortcut(.defaultAction).disabled(busy || entries.isEmpty).fixedSize()
        }
        .modalEditingGuard(busy)
    }

    private func copyPayloadLazily() {
        guard !entries.isEmpty, !busy else { return }
        let snapshotEntries = entries, fmt = format, mode = redactionMode, cid = chainId
        let nowUnix = Int64(Date().timeIntervalSince1970)
        isCopying = true
        Task {
            let payload = await Task.detached(priority: .userInitiated) {
                Self.renderPayload(entries: snapshotEntries, format: fmt, mode: mode, chainId: cid, exportedAtUnix: nowUnix)
            }.value
            ShieldedWalletClipboard.shared.copy(payload, sensitive: mode == .full)
            isCopying = false
            copied = true
            try? await Task.sleep(for: .seconds(2))
            copied = false
        }
    }

    private func presentSavePanel() {
        saveError = nil; savedNotice = nil
        let panel = NSSavePanel(); panel.canCreateDirectories = true
        panel.allowedContentTypes = format == .csv ? [.commaSeparatedText] : [.plainText]
        panel.nameFieldStringValue = "cloak-shielded-activity-\(redactionMode == .redacted ? "redacted" : "full").\(format.fileExtension)"
        let snapshotEntries = entries, fmt = format, mode = redactionMode, cid = chainId
        let nowUnix = Int64(Date().timeIntervalSince1970)
        panel.begin { res in
            guard res == .OK, let dest = panel.url else { return }
            isWriting = true
            Task {
                defer { isWriting = false }
                do {
                    try await Self.renderAndWriteOwnerOnlyAtomically(entries: snapshotEntries, format: fmt, mode: mode, chainId: cid, exportedAtUnix: nowUnix, to: dest)
                    savedNotice = "Saved \(dest.lastPathComponent)"
                    AccessibilityNotification.Announcement("Saved \(dest.lastPathComponent)").post()
                } catch { saveError = "Couldn’t save file: \(error.localizedDescription)" }
            }
        }
    }

    nonisolated private static func renderAndWriteOwnerOnlyAtomically(
        entries: [ShieldedActivityEntry],
        format: ShieldedActivityExporter.Format,
        mode: ActivityRedactionMode,
        chainId: UInt64,
        exportedAtUnix: Int64,
        to url: URL
    ) async throws {
        try await Task.detached(priority: .userInitiated) {
            let state = ShieldedPhase2Telemetry.signposter.beginInterval("ExportActivityWrite")
            defer { ShieldedPhase2Telemetry.signposter.endInterval("ExportActivityWrite", state) }
            let data = Data(renderPayload(entries: entries, format: format, mode: mode, chainId: chainId, exportedAtUnix: exportedAtUnix).utf8)
            try Places.writeOwnerOnlyAtomically(data, to: url)
        }.value
    }
}

struct ShieldedWalletPhase2Panel: View {
    enum Tab: String, CaseIterable, Identifiable { case pool = "Pool", notes = "Notes", activity = "Activity"; var id: Self { self } }
    let dataSource: any ShieldedWalletPhase2DataSource; let chainId: UInt64; let onSelectBucketAmount: ((String, String) -> Void)?
    @State private var selectedTab: Tab = .pool
    @State private var poolSnapshot: PoolAnonymitySnapshot?; @State private var notesSnapshot: ShieldedNotesSnapshot?; @State private var activitySnapshot: ShieldedActivitySnapshot?
    @State private var loadingTab: Tab?; @State private var errorByTab: [Tab: String] = [:]

    init(dataSource: any ShieldedWalletPhase2DataSource, chainId: UInt64, onSelectBucketAmount: ((String, String) -> Void)? = nil) {
        self.dataSource = dataSource; self.chainId = chainId; self.onSelectBucketAmount = onSelectBucketAmount
    }

    private var ownDepositsByToken: [String: [Decimal]] {
        var map: [String: [Decimal]] = [:]
        for n in notesSnapshot?.notes ?? [] where n.lockReason != .spent {
            if let d = ShieldedDecimalParser.parsePositiveAmount(n.amountDecimal) {
                let k = n.tokenSymbol.uppercased() == "WETH" ? "ETH" : n.tokenSymbol.uppercased()
                map[k, default: []].append(d)
            }
        }
        return map
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Picker("Section", selection: $selectedTab) { ForEach(Tab.allCases) { Text($0.rawValue).tag($0) } }
                .pickerStyle(.segmented).labelsHidden().accessibilityLabel("Cloak Private Funds Wallet details")
            switch selectedTab {
            case .pool: ShieldedWalletPoolView(snapshot: poolSnapshot, isLoading: loadingTab == .pool, errorMessage: errorByTab[.pool], ownDepositAmounts: ownDepositsByToken, onRefresh: { Task { await load(.pool) } }, onSelectBucketAmount: onSelectBucketAmount)
            case .notes: ShieldedWalletNotesView(snapshot: notesSnapshot, isLoading: loadingTab == .notes, errorMessage: errorByTab[.notes], onRefresh: { Task { await load(.notes) } })
            case .activity: ShieldedWalletActivityView(snapshot: activitySnapshot, isLoading: loadingTab == .activity, errorMessage: errorByTab[.activity], onRefresh: { Task { await load(.activity) } })
            }
        }
        .onChange(of: chainId) { poolSnapshot = nil; notesSnapshot = nil; activitySnapshot = nil; errorByTab = [:] }
        .task(id: "\(chainId)-\(selectedTab.rawValue)") {
            let loaded = switch selectedTab { case .pool: poolSnapshot != nil; case .notes: notesSnapshot != nil; case .activity: activitySnapshot != nil }
            if !loaded { await load(selectedTab) }
        }
    }

    private func load(_ tab: Tab) async {
        let targetChain = chainId
        let iv = ShieldedPhase2Telemetry.signposter.beginInterval("LoadPhase2Tab"); defer { ShieldedPhase2Telemetry.signposter.endInterval("LoadPhase2Tab", iv) }
        loadingTab = tab; errorByTab[tab] = nil; defer { if loadingTab == tab { loadingTab = nil } }
        do {
            switch tab {
            case .pool:
                let s = try await dataSource.loadPoolStats(chainId: targetChain)
                guard chainId == targetChain else { return }; poolSnapshot = s
            case .notes:
                let n = try await dataSource.loadNotesAndUTXOs(chainId: targetChain)
                guard chainId == targetChain else { return }; notesSnapshot = n
            case .activity:
                let a = try await dataSource.loadActivityHistory(chainId: targetChain)
                guard chainId == targetChain else { return }; activitySnapshot = a
            }
        } catch {
            guard chainId == targetChain else { return }
            errorByTab[tab] = ShieldedWallet.message(for: error) ?? error.localizedDescription
        }
    }
}
