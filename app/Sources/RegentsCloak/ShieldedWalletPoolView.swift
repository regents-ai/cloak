#if CLOAK_SHIELDED_WALLET_DEV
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

// MARK: - 1. Pool Anonymity Intelligence View

/// Native macOS pool-bucket summary showing common deposit/exit denominations,
/// freshness status, honest non-depositor disclaimer, and click-to-prefill.
struct ShieldedWalletPoolView: View {
    let snapshot: PoolAnonymitySnapshot?
    let isLoading: Bool
    let errorMessage: String?
    let onRefresh: (() -> Void)?
    /// Called with `(tokenSymbol, bucketAmountDecimal)` when the user chooses a bucket.
    let onSelectBucketAmount: ((String, String) -> Void)?

    @State private var selectedToken: String = ""
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    init(
        snapshot: PoolAnonymitySnapshot?,
        isLoading: Bool = false,
        errorMessage: String? = nil,
        onRefresh: (() -> Void)? = nil,
        onSelectBucketAmount: ((String, String) -> Void)? = nil
    ) {
        self.snapshot = snapshot
        self.isLoading = isLoading
        self.errorMessage = errorMessage
        self.onRefresh = onRefresh
        self.onSelectBucketAmount = onSelectBucketAmount
    }

    var body: some View {
        TimelineView(.everyMinute) { timeline in
            let nowUnix = Int64(timeline.date.timeIntervalSince1970)
            content(nowUnix: nowUnix)
        }
    }

    @ViewBuilder
    private func content(nowUnix: Int64) -> some View {
        VStack(alignment: .leading, spacing: 12) {
            header(nowUnix: nowUnix)

            if let errorMessage {
                ShieldedWalletProblemText(message: errorMessage)
            }

            if let snapshot {
                let symbols = snapshot.availableTokenSymbols
                let activeSymbol = resolveSelectedSymbol(from: symbols)
                let stale = snapshot.isStale(nowUnix: nowUnix)

                if symbols.count > 1 {
                    if symbols.count <= 4 {
                        Picker("Token", selection: tokenSelectionBinding(symbols: symbols)) {
                            ForEach(symbols, id: \.self) { symbol in
                                Text(symbol).tag(symbol)
                            }
                        }
                        .pickerStyle(.segmented)
                        .labelsHidden()
                        .accessibilityLabel("Pool token")
                    } else {
                        Picker("Pool token", selection: tokenSelectionBinding(symbols: symbols)) {
                            ForEach(symbols, id: \.self) { symbol in
                                Text(symbol).tag(symbol)
                            }
                        }
                        .pickerStyle(.menu)
                        .accessibilityLabel("Pool token")
                    }
                }

                if stale {
                    staleBanner(snapshot: snapshot, nowUnix: nowUnix)
                }

                let buckets = snapshot.buckets(forTokenSymbol: activeSymbol)
                if buckets.isEmpty {
                    emptyBucketsState(symbol: activeSymbol)
                } else {
                    let maxCount = max(1, snapshot.maxBucketEventCount(forTokenSymbol: activeSymbol))
                    VStack(spacing: 8) {
                        ForEach(buckets) { bucket in
                            PoolBucketRow(
                                bucket: bucket,
                                maxEventCount: maxCount,
                                isStale: stale,
                                canPrefill: !stale && onSelectBucketAmount != nil,
                                onSelect: {
                                    onSelectBucketAmount?(bucket.tokenSymbol, bucket.bucketAmountDecimal)
                                }
                            )
                        }
                    }
                    .animation(
                        reduceMotion ? .easeOut(duration: 0.15) : .spring(response: 0.3, dampingFraction: 1.0),
                        value: activeSymbol
                    )
                }

                disclaimerFooter(snapshot: snapshot)
            } else if isLoading {
                HStack(spacing: 8) {
                    ProgressView()
                        .controlSize(.small)
                    Text("Loading pool activity…")
                        .font(.callout)
                        .foregroundStyle(.secondary)
                }
                .padding(.vertical, 8)
            } else {
                emptySnapshotState
            }
        }
    }

    private func header(nowUnix: Int64) -> some View {
        HStack(spacing: 8) {
            Text("Common pool amounts")
                .font(.headline)

            if let snapshot {
                let stale = snapshot.isStale(nowUnix: nowUnix)
                if stale {
                    ShieldedWalletPill(words: "Stale", color: .orange)
                    InfoButton(
                        "Stale pool statistics",
                        note: "These counts are older than \(formatCutOff(snapshot.staleAfterSeconds)). Amount suggestions are paused until pool statistics are refreshed."
                    )
                } else {
                    Text("Updated \(formatRelativeAge(snapshot.ageSeconds(nowUnix: nowUnix)))")
                        .font(.caption)
                        .monospacedDigit()
                        .foregroundStyle(.secondary)
                }
            }

            Spacer()

            if isLoading {
                ProgressView()
                    .controlSize(.small)
                    .accessibilityLabel("Refreshing pool statistics")
            }

            if let onRefresh {
                Button("Refresh", action: onRefresh)
                    .controlSize(.small)
                    .disabled(isLoading)
            }
        }
    }

    private func staleBanner(snapshot: PoolAnonymitySnapshot, nowUnix: Int64) -> some View {
        HStack(alignment: .top, spacing: 8) {
            Image(systemName: "clock.badge.exclamationmark")
                .foregroundStyle(.orange)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                Text(
                    snapshot.isAheadOfClock(nowUnix: nowUnix)
                        ? "Pool timestamp is ahead of this Mac’s clock"
                        : "Pool data is out of date (\(formatRelativeAge(snapshot.ageSeconds(nowUnix: nowUnix))))"
                )
                .font(.callout.weight(.medium))
                Text("Bucket prefills and unique-amount guidance are paused until fresh pool stats are loaded.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .padding(10)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Color.orange.opacity(0.08), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 8, style: .continuous)
                .strokeBorder(Color.orange.opacity(0.24), lineWidth: 1)
        )
        .accessibilityElement(children: .combine)
    }

    private func disclaimerFooter(snapshot: PoolAnonymitySnapshot) -> some View {
        HStack(alignment: .top, spacing: 6) {
            Image(systemName: "info.circle")
                .font(.caption)
                .foregroundStyle(.secondary)
                .padding(.top, 1)
                .accessibilityHidden(true)
            Text(snapshot.disclaimer)
                .font(.caption)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
        }
        .padding(.top, 2)
    }

    private func emptyBucketsState(symbol: String) -> some View {
        Text("No observed \(symbol) pool buckets in this window yet.")
            .font(.callout)
            .foregroundStyle(.secondary)
            .padding(.vertical, 6)
    }

    private var emptySnapshotState: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text("Pool statistics haven’t been loaded yet.")
                .font(.callout)
                .foregroundStyle(.secondary)
            if let onRefresh {
                Button("Load pool stats", action: onRefresh)
                    .controlSize(.small)
            }
        }
        .padding(.vertical, 4)
    }

    private func resolveSelectedSymbol(from symbols: [String]) -> String {
        if !selectedToken.isEmpty, symbols.contains(selectedToken) {
            return selectedToken
        }
        return symbols.first ?? ""
    }

    private func tokenSelectionBinding(symbols: [String]) -> Binding<String> {
        Binding(
            get: { resolveSelectedSymbol(from: symbols) },
            set: { selectedToken = $0 }
        )
    }

    private func formatRelativeAge(_ ageSeconds: Int64) -> String {
        if ageSeconds < 60 { return "just now" }
        let minutes = ageSeconds / 60
        if minutes < 60 { return "\(minutes)m ago" }
        let hours = minutes / 60
        if hours < 24 { return "\(hours)h ago" }
        let days = hours / 24
        return "\(days)d ago"
    }

    private func formatCutOff(_ seconds: Int) -> String {
        if seconds < 60 { return "\(seconds)s" }
        let minutes = seconds / 60
        if minutes < 60 { return "\(minutes) minutes" }
        let hours = minutes / 60
        return hours == 1 ? "1 hour" : "\(hours) hours"
    }
}

private struct PoolBucketRow: View {
    let bucket: PoolBucketStat
    let maxEventCount: Int
    let isStale: Bool
    let canPrefill: Bool
    let onSelect: () -> Void

    private var ratio: Double {
        guard maxEventCount > 0, bucket.totalEventCount > 0 else { return 0 }
        return min(1.0, max(0.04, Double(bucket.totalEventCount) / Double(maxEventCount)))
    }

    private var accessibilitySummary: String {
        let depWord = bucket.depositCount == 1 ? "deposit" : "deposits"
        let exitWord = bucket.exitCount == 1 ? "withdrawal" : "withdrawals"
        let dayWord = bucket.windowDays == 1 ? "day" : "days"
        return "\(bucket.depositCount) \(depWord), \(bucket.exitCount) \(exitWord) in \(bucket.windowDays) \(dayWord)"
    }

    var body: some View {
        let rowBody = VStack(alignment: .leading, spacing: 5) {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Text(bucket.formattedAmountLabel)
                    .font(.body.weight(.medium))
                    .monospacedDigit()

                Spacer()

                HStack(spacing: 10) {
                    Text("\(bucket.depositCount) in")
                        .monospacedDigit()
                    Text("\(bucket.exitCount) out")
                        .monospacedDigit()
                    Text("\(bucket.windowDays)d")
                        .monospacedDigit()
                }
                .font(.caption)
                .foregroundStyle(.secondary)

                if canPrefill {
                    Text("Use")
                        .font(.caption.weight(.medium))
                        .foregroundStyle(Color.accentColor)
                }
            }

            GeometryReader { proxy in
                ZStack(alignment: .leading) {
                    Capsule()
                        .fill(Color.primary.opacity(0.07))
                    Capsule()
                        .fill(isStale ? Color.secondary.opacity(0.35) : Color.accentColor.opacity(0.75))
                        .frame(width: ratio > 0 ? max(6, proxy.size.width * ratio) : 0)
                }
            }
            .frame(height: 5)
            .accessibilityHidden(true)
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 7)
        .contentShape(RoundedRectangle(cornerRadius: 7, style: .continuous))

        if canPrefill {
            Button(action: onSelect) {
                rowBody
            }
            .buttonStyle(.plain)
            .hover(RoundedRectangle(cornerRadius: 7, style: .continuous))
            .accessibilityElement(children: .ignore)
            .accessibilityLabel("\(bucket.formattedAmountLabel) bucket")
            .accessibilityValue(accessibilitySummary)
            .accessibilityHint("Prefills \(bucket.formattedAmountLabel)")
        } else {
            rowBody
                .opacity(isStale ? 0.65 : 1)
                .accessibilityElement(children: .ignore)
                .accessibilityLabel("\(bucket.formattedAmountLabel) bucket")
                .accessibilityValue("\(accessibilitySummary)\(isStale ? ", stale" : "")")
        }
    }
}

// MARK: - 2. Inline Non-Blocking Privacy Hints Banner

/// Reusable inline advisory banner for Shield / Send / Withdraw action sheets.
/// Never blocks submission; offers optional one-click prefill for suggested common buckets.
struct ShieldedPrivacyHintsBanner: View {
    let hints: [PrivacyHint]
    let tokenSymbol: String
    let onApplySuggestedAmount: ((String) -> Void)?

    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    init(
        hints: [PrivacyHint],
        tokenSymbol: String,
        onApplySuggestedAmount: ((String) -> Void)? = nil
    ) {
        self.hints = hints
        self.tokenSymbol = tokenSymbol
        self.onApplySuggestedAmount = onApplySuggestedAmount
    }

    init(
        context: ShieldedHintContext,
        thresholds: ShieldedPrivacyHintEngine.Thresholds = .standard,
        onApplySuggestedAmount: ((String) -> Void)? = nil
    ) {
        self.hints = ShieldedPrivacyHintEngine.evaluate(context, thresholds: thresholds)
        self.tokenSymbol = context.tokenSymbol
        self.onApplySuggestedAmount = onApplySuggestedAmount
    }

    var body: some View {
        if !hints.isEmpty {
            VStack(alignment: .leading, spacing: 8) {
                ForEach(hints) { hint in
                    PrivacyHintRow(
                        hint: hint,
                        tokenSymbol: tokenSymbol,
                        onApplySuggestedAmount: onApplySuggestedAmount
                    )
                }
            }
            .animation(
                reduceMotion ? .easeOut(duration: 0.15) : .spring(response: 0.28, dampingFraction: 1.0),
                value: hints
            )
        }
    }
}

private struct PrivacyHintRow: View {
    let hint: PrivacyHint
    let tokenSymbol: String
    let onApplySuggestedAmount: ((String) -> Void)?

    private var accentColor: Color {
        hint.severity == .caution ? .orange : .secondary
    }

    private var iconName: String {
        hint.severity == .caution ? "exclamationmark.triangle.fill" : "info.circle.fill"
    }

    var body: some View {
        HStack(alignment: .top, spacing: 8) {
            Image(systemName: iconName)
                .font(.callout)
                .foregroundStyle(accentColor)
                .padding(.top, 1)
                .accessibilityHidden(true)

            VStack(alignment: .leading, spacing: 4) {
                HStack(alignment: .firstTextBaseline, spacing: 6) {
                    Text(hint.title)
                        .font(.callout.weight(.medium))
                    Spacer(minLength: 4)
                    if let suggested = hint.suggestedBucketAmount,
                       let onApplySuggestedAmount
                    {
                        Button("Use \(ShieldedDecimalParser.formattedDisplay(suggested)) \(tokenSymbol)") {
                            onApplySuggestedAmount(suggested)
                        }
                        .controlSize(.small)
                        .buttonStyle(.bordered)
                    }
                }

                Text(hint.detail)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .padding(10)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(
            accentColor.opacity(hint.severity == .caution ? 0.08 : 0.06),
            in: RoundedRectangle(cornerRadius: 8, style: .continuous)
        )
        .overlay(
            RoundedRectangle(cornerRadius: 8, style: .continuous)
                .strokeBorder(accentColor.opacity(hint.severity == .caution ? 0.25 : 0.16), lineWidth: 1)
        )
        .accessibilityElement(children: .contain)
    }
}

// MARK: - 3. UTXOs / Locked Notes Drawer View

/// Native macOS view grouping shielded notes into Spendable vs Locked (with exact
/// lock reason & live Proof-of-Innocence standby countdown) and optional Spent notes.
struct ShieldedWalletNotesView: View {
    let snapshot: ShieldedNotesSnapshot?
    let isLoading: Bool
    let errorMessage: String?
    let onRefresh: (() -> Void)?

    @State private var showSpentNotes = false
    @State private var visibleSpendableCount = 50
    @State private var visibleLockedCount = 50
    @State private var visibleSpentCount = 50

    private static let pageSize = 50

    init(
        snapshot: ShieldedNotesSnapshot?,
        isLoading: Bool = false,
        errorMessage: String? = nil,
        onRefresh: (() -> Void)? = nil
    ) {
        self.snapshot = snapshot
        self.isLoading = isLoading
        self.errorMessage = errorMessage
        self.onRefresh = onRefresh
    }

    var body: some View {
        TimelineView(.everyMinute) { timeline in
            let nowUnix = Int64(timeline.date.timeIntervalSince1970)
            content(nowUnix: nowUnix)
        }
    }

    @ViewBuilder
    private func content(nowUnix: Int64) -> some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack(spacing: 8) {
                Text("Shielded notes")
                    .font(.headline)

                if let snapshot {
                    Text("Block \(snapshot.asOfBlock.formatted())")
                        .font(.caption)
                        .monospacedDigit()
                        .foregroundStyle(.secondary)
                }

                Spacer()

                if isLoading {
                    ProgressView()
                        .controlSize(.small)
                        .accessibilityLabel("Refreshing shielded notes")
                }

                if let onRefresh {
                    Button("Refresh", action: onRefresh)
                        .controlSize(.small)
                        .disabled(isLoading)
                }
            }

            if let errorMessage {
                ShieldedWalletProblemText(message: errorMessage)
            }

            if let snapshot {
                let spendable = snapshot.spendableNotes
                let locked = snapshot.lockedNotes
                let spent = snapshot.spentNotes

                if spendable.isEmpty && locked.isEmpty && spent.isEmpty {
                    Text("No shielded notes found for this wallet yet.")
                        .font(.callout)
                        .foregroundStyle(.secondary)
                        .padding(.vertical, 6)
                } else {
                    noteGroup(
                        title: "Spendable",
                        count: spendable.count,
                        emptyText: "No spendable notes right now.",
                        notes: spendable,
                        visibleCount: $visibleSpendableCount,
                        nowUnix: nowUnix
                    )

                    noteGroup(
                        title: "Locked",
                        count: locked.count,
                        emptyText: "No locked or pending notes.",
                        notes: locked,
                        visibleCount: $visibleLockedCount,
                        nowUnix: nowUnix
                    )

                    if !spent.isEmpty {
                        DisclosureGroup(isExpanded: $showSpentNotes) {
                            LazyVStack(spacing: 6) {
                                ForEach(spent.prefix(visibleSpentCount)) { note in
                                    ShieldedNoteRow(note: note, nowUnix: nowUnix)
                                }
                                if spent.count > visibleSpentCount {
                                    let remaining = spent.count - visibleSpentCount
                                    Button("Load \(min(Self.pageSize, remaining)) more (\(remaining) remaining)") {
                                        visibleSpentCount += Self.pageSize
                                    }
                                    .controlSize(.small)
                                    .padding(.top, 4)
                                }
                            }
                            .padding(.top, 6)
                        } label: {
                            HStack(spacing: 6) {
                                Text("Spent notes")
                                    .font(.subheadline.weight(.medium))
                                    .foregroundStyle(.secondary)
                                Text("\(spent.count)")
                                    .font(.caption)
                                    .monospacedDigit()
                                    .foregroundStyle(.secondary)
                            }
                        }
                    }
                }
            } else if isLoading {
                HStack(spacing: 8) {
                    ProgressView()
                        .controlSize(.small)
                    Text("Loading shielded notes…")
                        .font(.callout)
                        .foregroundStyle(.secondary)
                }
                .padding(.vertical, 8)
            } else {
                Text("Sync the wallet to inspect individual spendable and locked notes.")
                    .font(.callout)
                    .foregroundStyle(.secondary)
            }
        }
    }

    @ViewBuilder
    private func noteGroup(
        title: String,
        count: Int,
        emptyText: String,
        notes: [ShieldedNoteRecord],
        visibleCount: Binding<Int>,
        nowUnix: Int64
    ) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 6) {
                Text(title)
                    .font(.subheadline.weight(.semibold))
                Text("\(count)")
                    .font(.caption)
                    .monospacedDigit()
                    .foregroundStyle(.secondary)
            }

            if notes.isEmpty {
                Text(emptyText)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .padding(.vertical, 2)
            } else {
                LazyVStack(spacing: 6) {
                    ForEach(notes.prefix(visibleCount.wrappedValue)) { note in
                        ShieldedNoteRow(note: note, nowUnix: nowUnix)
                    }
                    if notes.count > visibleCount.wrappedValue {
                        let remaining = notes.count - visibleCount.wrappedValue
                        Button("Load \(min(Self.pageSize, remaining)) more (\(remaining) remaining)") {
                            visibleCount.wrappedValue += Self.pageSize
                        }
                        .controlSize(.small)
                        .padding(.top, 4)
                    }
                }
            }
        }
    }
}

private struct ShieldedNoteRow: View {
    let note: ShieldedNoteRecord
    let nowUnix: Int64

    private var statusColor: Color {
        switch note.lockReason {
        case .spendable: .green
        case .poiStandby: .orange
        case .inFlightBroadcast: .blue
        case .unconfirmedBlock: .orange
        case .spent: .secondary
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Image(systemName: note.lockReason.systemImage)
                    .font(.callout)
                    .foregroundStyle(statusColor)
                    .accessibilityHidden(true)

                Text(note.formattedAmount)
                    .font(.body.weight(.medium))
                    .monospacedDigit()
                    .privacySensitive()

                ShieldedWalletPill(words: note.lockReason.shortTitle, color: statusColor)

                Spacer()

                HStack(spacing: 4) {
                    Text(ShieldedActivityRedactor.shortenIdentifier(note.commitmentPrefix))
                        .font(.caption.monospaced())
                        .foregroundStyle(.secondary)
                        .tip("Note commitment prefix: \(note.commitmentPrefix)")
                    ShieldedCopyButton(text: note.commitmentPrefix, sensitive: true)
                        .buttonStyle(.borderless)
                        .accessibilityLabel("Copy commitment prefix")
                }
            }

            HStack(spacing: 8) {
                Text(note.lockReason.liveDetail(nowUnix: nowUnix))
                    .font(.caption)
                    .monospacedDigit()
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                Spacer()
                if note.receivedAtUnix > 0 {
                    Text(Date(timeIntervalSince1970: TimeInterval(note.receivedAtUnix)), format: .relative(presentation: .named))
                        .font(.caption)
                        .monospacedDigit()
                        .foregroundStyle(.tertiary)
                } else {
                    Text("Unknown time")
                        .font(.caption)
                        .foregroundStyle(.tertiary)
                }
            }
            .padding(.leading, 22)
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 8)
        .background(Color.primary.opacity(0.03), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 8, style: .continuous)
                .strokeBorder(Color.primary.opacity(0.06), lineWidth: 1)
        )
        .accessibilityElement(children: .contain)
    }
}

// MARK: - 4. Local Encrypted Activity Timeline & Redacted-by-Default Export Sheet

/// Native macOS shielded activity timeline with kind filter chips, encryption
/// indicator, and a Redacted-by-Default Export sheet.
struct ShieldedWalletActivityView: View {
    let snapshot: ShieldedActivitySnapshot?
    let isLoading: Bool
    let errorMessage: String?
    let onRefresh: (() -> Void)?

    @State private var selectedFilter: ShieldedActionKind? = nil
    @State private var showingExportSheet = false
    @State private var visibleEntryCount = 50

    private static let pageSize = 50

    init(
        snapshot: ShieldedActivitySnapshot?,
        isLoading: Bool = false,
        errorMessage: String? = nil,
        onRefresh: (() -> Void)? = nil
    ) {
        self.snapshot = snapshot
        self.isLoading = isLoading
        self.errorMessage = errorMessage
        self.onRefresh = onRefresh
    }

    private var filteredEntries: [ShieldedActivityEntry] {
        guard let entries = snapshot?.entries else { return [] }
        let sorted = entries.sorted { lhs, rhs in
            if lhs.timestampUnix != rhs.timestampUnix {
                return lhs.timestampUnix > rhs.timestampUnix
            }
            return lhs.id < rhs.id
        }
        guard let selectedFilter else { return sorted }
        return sorted.filter { $0.kind == selectedFilter }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            header

            if let errorMessage {
                ShieldedWalletProblemText(message: errorMessage)
            }

            if let snapshot {
                filterBar(allEntries: snapshot.entries)

                let entries = filteredEntries
                if entries.isEmpty {
                    Text(selectedFilter == nil ? "No shielded activity recorded yet." : "No \(selectedFilter!.title.lowercased()) entries.")
                        .font(.callout)
                        .foregroundStyle(.secondary)
                        .padding(.vertical, 8)
                } else {
                    LazyVStack(spacing: 6) {
                        ForEach(entries.prefix(visibleEntryCount)) { entry in
                            ShieldedActivityRow(entry: entry)
                        }
                        if entries.count > visibleEntryCount {
                            let remaining = entries.count - visibleEntryCount
                            Button("Load \(min(Self.pageSize, remaining)) more (\(remaining) remaining)") {
                                visibleEntryCount += Self.pageSize
                            }
                            .controlSize(.small)
                            .padding(.top, 4)
                        }
                    }
                }
            } else if isLoading {
                HStack(spacing: 8) {
                    ProgressView()
                        .controlSize(.small)
                    Text("Loading encrypted activity…")
                        .font(.callout)
                        .foregroundStyle(.secondary)
                }
                .padding(.vertical, 8)
            } else {
                Text("Activity history stays encrypted on this Mac once recorded.")
                    .font(.callout)
                    .foregroundStyle(.secondary)
            }
        }
        .onChange(of: selectedFilter) {
            visibleEntryCount = Self.pageSize
        }
        .sheet(isPresented: $showingExportSheet) {
            if let snapshot {
                ShieldedActivityExportSheet(
                    entries: filteredEntries,
                    chainId: snapshot.chainId
                )
            }
        }
    }

    private var header: some View {
        HStack(spacing: 8) {
            Text("Activity")
                .font(.headline)

            if snapshot?.isEncryptedAtRest == true {
                Label("Encrypted locally", systemImage: "lock.fill")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .tip("Saved encrypted on this Mac. Never uploaded or shared.")
            }

            Spacer()

            if isLoading {
                ProgressView()
                    .controlSize(.small)
                    .accessibilityLabel("Refreshing activity history")
            }

            if let snapshot, !snapshot.entries.isEmpty {
                Button("Export…") {
                    showingExportSheet = true
                }
                .controlSize(.small)
            }

            if let onRefresh {
                Button("Refresh", action: onRefresh)
                    .controlSize(.small)
                    .disabled(isLoading)
            }
        }
    }

    private func filterBar(allEntries: [ShieldedActivityEntry]) -> some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 6) {
                ActivityFilterChip(
                    title: "All",
                    count: allEntries.count,
                    isSelected: selectedFilter == nil
                ) {
                    selectedFilter = nil
                }

                ForEach(ShieldedActionKind.allCases) { kind in
                    let count = allEntries.count { $0.kind == kind }
                    if count > 0 || selectedFilter == kind {
                        ActivityFilterChip(
                            title: kind.title,
                            count: count,
                            isSelected: selectedFilter == kind
                        ) {
                            selectedFilter = kind
                        }
                    }
                }
            }
            .padding(.vertical, 1)
        }
        .accessibilityLabel("Filter activity by type")
    }
}

private struct ActivityFilterChip: View {
    let title: String
    let count: Int
    let isSelected: Bool
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            HStack(spacing: 4) {
                if isSelected {
                    Image(systemName: "checkmark")
                        .font(.caption2.weight(.semibold))
                        .accessibilityHidden(true)
                }
                Text(title)
                Text("\(count)")
                    .monospacedDigit()
                    .foregroundStyle(isSelected ? Color.white.opacity(0.85) : .secondary)
            }
            .font(.caption.weight(isSelected ? .semibold : .regular))
            .foregroundStyle(isSelected ? Color.white : Color.primary)
            .padding(.horizontal, 10)
            .padding(.vertical, 4)
            .background(
                isSelected ? Color.accentColor : Color.primary.opacity(0.06),
                in: Capsule()
            )
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(isSelected ? [.isSelected] : [])
        .accessibilityLabel("\(title), \(count) \(count == 1 ? "entry" : "entries")")
    }
}

private struct ShieldedActivityRow: View {
    let entry: ShieldedActivityEntry

    private var statusColor: Color {
        switch entry.status {
        case .confirmed: .green
        case .poiStandby, .pending: .orange
        case .failed: .red
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Image(systemName: entry.kind.systemImage)
                    .font(.callout)
                    .foregroundStyle(.secondary)
                    .accessibilityHidden(true)

                Text(entry.kind.title)
                    .font(.body.weight(.medium))

                ShieldedWalletPill(words: entry.status.title, color: statusColor)

                Spacer()

                Text(entry.formattedSignedAmount)
                    .font(.body.weight(.medium))
                    .monospacedDigit()
                    .privacySensitive()
            }

            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Text(entry.broadcastMode.title)
                    .font(.caption)
                    .foregroundStyle(.secondary)

                if !entry.counterpartyLabel.isEmpty {
                    let redactedCounterparty = ShieldedActivityRedactor.redactFreeText(entry.counterpartyLabel)
                    Text("·")
                        .font(.caption)
                        .foregroundStyle(.tertiary)
                        .accessibilityHidden(true)
                    Text(redactedCounterparty)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                        .truncationMode(.middle)
                        .tip(redactedCounterparty)
                        .privacySensitive()
                }

                Spacer()

                if !entry.txHash.isEmpty {
                    HStack(spacing: 3) {
                        Text(ShieldedActivityRedactor.shortenIdentifier(entry.txHash))
                            .font(.caption.monospaced())
                            .foregroundStyle(.secondary)
                            .tip(entry.txHash)
                        ShieldedCopyButton(text: entry.txHash, sensitive: true)
                            .buttonStyle(.borderless)
                            .accessibilityLabel("Copy transaction hash")
                    }
                }
            }
            .padding(.leading, 22)

            HStack(spacing: 8) {
                Text("Fee: \(ShieldedDecimalParser.formattedDisplay(entry.feeDecimal)) \(entry.tokenSymbol)")
                    .font(.caption)
                    .monospacedDigit()
                    .foregroundStyle(.tertiary)
                Spacer()
                if entry.timestampUnix > 0 {
                    Text(Date(timeIntervalSince1970: TimeInterval(entry.timestampUnix)), format: .relative(presentation: .named))
                        .font(.caption)
                        .monospacedDigit()
                        .foregroundStyle(.tertiary)
                        .tip(Date(timeIntervalSince1970: TimeInterval(entry.timestampUnix)).formatted(date: .abbreviated, time: .shortened))
                } else {
                    Text("Unknown time")
                        .font(.caption)
                        .foregroundStyle(.tertiary)
                }
            }
            .padding(.leading, 22)
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 8)
        .background(Color.primary.opacity(0.03), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 8, style: .continuous)
                .strokeBorder(Color.primary.opacity(0.06), lineWidth: 1)
        )
        .accessibilityElement(children: .contain)
    }
}

/// Redacted-by-default export sheet writing CSV or plain text via native `NSSavePanel`.
struct ShieldedActivityExportSheet: View {
    let entries: [ShieldedActivityEntry]
    let chainId: UInt64

    @Environment(\.dismiss) private var dismiss
    @State private var format: ShieldedActivityExporter.Format = .csv
    @State private var redactionMode: ActivityRedactionMode = .redacted
    @State private var saveError: String?
    @State private var savedNotice: String?
    @State private var isWriting = false

    private func renderPayload(for slice: [ShieldedActivityEntry]) -> String {
        switch format {
        case .csv:
            ShieldedActivityExporter.exportCSV(slice, mode: redactionMode)
        case .plainText:
            ShieldedActivityExporter.exportPlainText(
                slice,
                mode: redactionMode,
                chainId: chainId,
                exportedAtUnix: Int64(Date().timeIntervalSince1970)
            )
        }
    }

    private var previewText: String {
        // Render only the top 6 entries for instant O(1) preview even on 10,000+ row histories;
        // full export is serialized lazily on Copy or Save.
        let sample = Array(entries.prefix(6))
        let lines = renderPayload(for: sample).split(separator: "\n", omittingEmptySubsequences: false)
        let head = lines.prefix(6).joined(separator: "\n")
        return (entries.count > 6 || lines.count > 6) ? "\(head)\n…" : head
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text("Export shielded activity")
                .font(.title2.weight(.semibold))

            Form {
                Section {
                    Picker("Format", selection: $format) {
                        ForEach(ShieldedActivityExporter.Format.allCases) { item in
                            Text(item.title).tag(item)
                        }
                    }
                    .pickerStyle(.segmented)

                    Picker("Privacy", selection: $redactionMode) {
                        ForEach(ActivityRedactionMode.allCases) { item in
                            Text(item.title).tag(item)
                        }
                    }
                    .pickerStyle(.radioGroup)
                } footer: {
                    Text(redactionMode.summary)
                }

                if redactionMode == .full {
                    Section {
                        HStack(alignment: .top, spacing: 8) {
                            Image(systemName: "exclamationmark.triangle.fill")
                                .foregroundStyle(.orange)
                                .accessibilityHidden(true)
                            Text("Unredacted exports contain full 0zk addresses, public 0x addresses, and transaction hashes. Store the file securely.")
                                .font(.callout)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                    }
                }

                Section("Preview (\(entries.count) \(entries.count == 1 ? "entry" : "entries"))") {
                    ScrollView([.horizontal, .vertical]) {
                        Text(previewText)
                            .font(.caption.monospaced())
                            .textSelection(.enabled)
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .frame(height: 110)
                    .privacySensitive(redactionMode == .full)
                }
            }
            .formStyle(.grouped)

            if let saveError {
                ShieldedWalletProblemText(message: saveError)
            } else if let savedNotice {
                Label(savedNotice, systemImage: "checkmark.circle.fill")
                    .font(.callout)
                    .foregroundStyle(.green)
            }

            HStack {
                ShieldedCopyButton(
                    text: renderPayload(for: entries),
                    sensitive: redactionMode == .full,
                    label: "Copy"
                )

                Spacer()

                Button("Cancel") { dismiss() }
                    .keyboardShortcut(.cancelAction)

                Button(isWriting ? "Saving…" : "Save…") {
                    presentSavePanel()
                }
                .keyboardShortcut(.defaultAction)
                .disabled(isWriting || entries.isEmpty)
            }
        }
        .padding(24)
        .frame(minWidth: 500, idealWidth: 540, minHeight: 460, idealHeight: 540)
    }

    private func presentSavePanel() {
        saveError = nil
        savedNotice = nil

        let panel = NSSavePanel()
        panel.canCreateDirectories = true
        panel.allowedContentTypes = format == .csv ? [.commaSeparatedText] : [.plainText]
        let modeSuffix = redactionMode == .redacted ? "redacted" : "full"
        panel.nameFieldStringValue = "cloak-shielded-activity-\(modeSuffix).\(format.fileExtension)"

        let payloadData = Data(renderPayload(for: entries).utf8)
        panel.begin { response in
            guard response == .OK, let destination = panel.url else { return }
            isWriting = true
            Task {
                defer { isWriting = false }
                do {
                    try await Self.writeOwnerOnlyAtomically(payloadData, to: destination)
                    savedNotice = "Saved \(destination.lastPathComponent)"
                    AccessibilityNotification.Announcement("Saved \(destination.lastPathComponent)").post()
                } catch {
                    saveError = "Couldn’t save file: \(error.localizedDescription)"
                }
            }
        }
    }

    nonisolated private static func writeOwnerOnlyAtomically(_ data: Data, to url: URL) async throws {
        try await Task.detached(priority: .userInitiated) {
            let state = ShieldedPhase2Telemetry.signposter.beginInterval("ExportActivityWrite")
            defer { ShieldedPhase2Telemetry.signposter.endInterval("ExportActivityWrite", state) }
            // Atomic 0o600 creation (O_CREAT|O_EXCL + fsync + rename) — zero TOCTOU chmod window.
            try Places.writeOwnerOnlyAtomically(data, to: url)
        }.value
    }
}

// MARK: - 5. Data-Source Convenience Container (Drop-In Wiring Seam)

/// Self-contained tabbed container wired to any `ShieldedWalletPhase2DataSource`,
/// ready for `ShieldedWalletView` integration in a few lines.
struct ShieldedWalletPhase2Panel: View {
    enum Tab: String, CaseIterable, Identifiable {
        case pool = "Pool"
        case notes = "Notes"
        case activity = "Activity"

        var id: Self { self }
    }

    let dataSource: any ShieldedWalletPhase2DataSource
    let chainId: UInt64
    let onSelectBucketAmount: ((String, String) -> Void)?

    @State private var selectedTab: Tab = .pool
    @State private var poolSnapshot: PoolAnonymitySnapshot?
    @State private var notesSnapshot: ShieldedNotesSnapshot?
    @State private var activitySnapshot: ShieldedActivitySnapshot?
    @State private var loadingTab: Tab?
    @State private var errorByTab: [Tab: String] = [:]

    init(
        dataSource: any ShieldedWalletPhase2DataSource,
        chainId: UInt64,
        onSelectBucketAmount: ((String, String) -> Void)? = nil
    ) {
        self.dataSource = dataSource
        self.chainId = chainId
        self.onSelectBucketAmount = onSelectBucketAmount
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Picker("Section", selection: $selectedTab) {
                ForEach(Tab.allCases) { tab in
                    Text(tab.rawValue).tag(tab)
                }
            }
            .pickerStyle(.segmented)
            .labelsHidden()
            .accessibilityLabel("Shielded wallet details")

            switch selectedTab {
            case .pool:
                ShieldedWalletPoolView(
                    snapshot: poolSnapshot,
                    isLoading: loadingTab == .pool,
                    errorMessage: errorByTab[.pool],
                    onRefresh: { refresh(.pool) },
                    onSelectBucketAmount: onSelectBucketAmount
                )
            case .notes:
                ShieldedWalletNotesView(
                    snapshot: notesSnapshot,
                    isLoading: loadingTab == .notes,
                    errorMessage: errorByTab[.notes],
                    onRefresh: { refresh(.notes) }
                )
            case .activity:
                ShieldedWalletActivityView(
                    snapshot: activitySnapshot,
                    isLoading: loadingTab == .activity,
                    errorMessage: errorByTab[.activity],
                    onRefresh: { refresh(.activity) }
                )
            }
        }
        .onChange(of: chainId) {
            poolSnapshot = nil
            notesSnapshot = nil
            activitySnapshot = nil
            errorByTab = [:]
        }
        .task(id: "\(chainId)-\(selectedTab.rawValue)") {
            await loadIfNeeded(selectedTab)
        }
    }

    private func refresh(_ tab: Tab) {
        Task { await load(tab) }
    }

    private func loadIfNeeded(_ tab: Tab) async {
        let alreadyLoaded = switch tab {
        case .pool: poolSnapshot != nil
        case .notes: notesSnapshot != nil
        case .activity: activitySnapshot != nil
        }
        guard !alreadyLoaded else { return }
        await load(tab)
    }

    private func load(_ tab: Tab) async {
        let interval = ShieldedPhase2Telemetry.signposter.beginInterval("LoadPhase2Tab")
        defer { ShieldedPhase2Telemetry.signposter.endInterval("LoadPhase2Tab", interval) }

        loadingTab = tab
        errorByTab[tab] = nil
        defer {
            if loadingTab == tab { loadingTab = nil }
        }

        do {
            switch tab {
            case .pool:
                poolSnapshot = try await dataSource.loadPoolStats(chainId: chainId)
            case .notes:
                notesSnapshot = try await dataSource.loadNotesAndUTXOs(chainId: chainId)
            case .activity:
                activitySnapshot = try await dataSource.loadActivityHistory(chainId: chainId)
            }
        } catch {
            errorByTab[tab] = ShieldedWallet.message(for: error) ?? error.localizedDescription
        }
    }
}
#endif
