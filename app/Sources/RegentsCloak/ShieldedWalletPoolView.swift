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

struct ShieldedWalletPoolView: View {
    let snapshot: PoolAnonymitySnapshot?; let isLoading: Bool; let errorMessage: String?
    let onRefresh: (() -> Void)?; let onSelectBucketAmount: ((String, String) -> Void)?
    @State private var selectedToken = ""
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    init(snapshot: PoolAnonymitySnapshot?, isLoading: Bool = false, errorMessage: String? = nil, onRefresh: (() -> Void)? = nil, onSelectBucketAmount: ((String, String) -> Void)? = nil) {
        self.snapshot = snapshot; self.isLoading = isLoading; self.errorMessage = errorMessage; self.onRefresh = onRefresh; self.onSelectBucketAmount = onSelectBucketAmount
    }

    var body: some View { TimelineView(.everyMinute) { content(nowUnix: Int64($0.date.timeIntervalSince1970)) } }

    @ViewBuilder private func content(nowUnix: Int64) -> some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 8) {
                Text("Common pool amounts").font(.headline)
                if let snapshot {
                    if snapshot.isStale(nowUnix: nowUnix) {
                        ShieldedWalletPill(words: "Stale", color: .orange)
                        InfoButton("Stale pool statistics", note: "These counts are older than \(formatCutOff(snapshot.staleAfterSeconds)). Amount suggestions are paused until pool statistics are refreshed.")
                    } else {
                        Text("Updated \(formatRelativeAge(snapshot.ageSeconds(nowUnix: nowUnix)))").font(.caption).monospacedDigit().foregroundStyle(.secondary)
                    }
                }
                Spacer()
                if isLoading { ProgressView().controlSize(.small).accessibilityLabel("Refreshing pool statistics") }
                if let onRefresh { Button("Refresh", action: onRefresh).controlSize(.small).disabled(isLoading) }
            }
            if let errorMessage { ShieldedWalletProblemText(message: errorMessage) }
            if let snapshot {
                let symbols = snapshot.availableTokenSymbols, activeSymbol = resolveSelectedSymbol(from: symbols), stale = snapshot.isStale(nowUnix: nowUnix)
                if symbols.count > 1 {
                    let binding = Binding(get: { resolveSelectedSymbol(from: symbols) }, set: { selectedToken = $0 })
                    if symbols.count <= 4 {
                        Picker("Token", selection: binding) { ForEach(symbols, id: \.self) { Text($0).tag($0) } }.pickerStyle(.segmented).labelsHidden().accessibilityLabel("Pool token")
                    } else {
                        Picker("Pool token", selection: binding) { ForEach(symbols, id: \.self) { Text($0).tag($0) } }.pickerStyle(.menu).accessibilityLabel("Pool token")
                    }
                }
                if stale {
                    InlineNoticeBanner(
                        "Bucket prefills and unique-amount guidance are paused until fresh pool stats are loaded.",
                        title: snapshot.isAheadOfClock(nowUnix: nowUnix) ? "Pool timestamp is ahead of this Mac’s clock" : "Pool data is out of date (\(formatRelativeAge(snapshot.ageSeconds(nowUnix: nowUnix))))",
                        tone: .attention, symbol: "clock.badge.exclamationmark")
                }
                let buckets = snapshot.buckets(forTokenSymbol: activeSymbol)
                if buckets.isEmpty {
                    Text("No observed \(activeSymbol) pool buckets in this window yet.").font(.callout).foregroundStyle(.secondary).padding(.vertical, 6)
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
                HStack(alignment: .top, spacing: 6) {
                    Image(systemName: "info.circle").font(.caption).foregroundStyle(.secondary).padding(.top, 1).accessibilityHidden(true)
                    Text(snapshot.disclaimer).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                }.padding(.top, 2)
            } else if isLoading {
                HStack(spacing: 8) { ProgressView().controlSize(.small); Text("Loading pool activity…").font(.callout).foregroundStyle(.secondary) }.padding(.vertical, 8)
            } else {
                VStack(alignment: .leading, spacing: 6) {
                    Text("Pool statistics haven’t been loaded yet.").font(.callout).foregroundStyle(.secondary)
                    if let onRefresh { Button("Load pool stats", action: onRefresh).controlSize(.small) }
                }.padding(.vertical, 4)
            }
        }
    }

    private func resolveSelectedSymbol(from symbols: [String]) -> String { (!selectedToken.isEmpty && symbols.contains(selectedToken)) ? selectedToken : (symbols.first ?? "") }
    private func formatRelativeAge(_ s: Int64) -> String { s < 60 ? "just now" : (s < 3600 ? "\(s / 60)m ago" : (s < 86400 ? "\(s / 3600)h ago" : "\(s / 86400)d ago")) }
    private func formatCutOff(_ s: Int) -> String { s < 60 ? "\(s)s" : (s < 3600 ? "\(s / 60) minutes" : (s / 3600 == 1 ? "1 hour" : "\(s / 3600) hours")) }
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
                            Button("Use \(ShieldedDecimalParser.formattedDisplay(suggested)) \(tokenSymbol)") { onApplySuggestedAmount(suggested) }.controlSize(.small).buttonStyle(.bordered)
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

    var body: some View { TimelineView(.everyMinute) { content(nowUnix: Int64($0.date.timeIntervalSince1970)) } }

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
    @State private var saveError: String?; @State private var savedNotice: String?; @State private var isWriting = false

    private func renderPayload(for slice: [ShieldedActivityEntry]) -> String {
        format == .csv ? ShieldedActivityExporter.exportCSV(slice, mode: redactionMode)
            : ShieldedActivityExporter.exportPlainText(slice, mode: redactionMode, chainId: chainId, exportedAtUnix: Int64(Date().timeIntervalSince1970))
    }
    private var previewText: String {
        let lines = renderPayload(for: Array(entries.prefix(6))).split(separator: "\n", omittingEmptySubsequences: false)
        let head = lines.prefix(6).joined(separator: "\n")
        return (entries.count > 6 || lines.count > 6) ? "\(head)\n…" : head
    }

    var body: some View {
        ActionSheetChrome(title: "Export shielded activity", width: 540, height: 520) {
            VStack(alignment: .leading, spacing: 10) {
                Form {
                    Section {
                        Picker("Format", selection: $format) { ForEach(ShieldedActivityExporter.Format.allCases) { Text($0.title).tag($0) } }.pickerStyle(.segmented)
                        Picker("Privacy", selection: $redactionMode) { ForEach(ActivityRedactionMode.allCases) { Text($0.title).tag($0) } }.pickerStyle(.radioGroup)
                    } footer: { Text(redactionMode.summary) }
                    if redactionMode == .full {
                        Section { InlineNoticeBanner("Unredacted exports contain full 0zk addresses, public 0x addresses, and transaction hashes. Store the file securely.", tone: .attention) }
                    }
                    Section("Preview (\(entries.count) \(entries.count == 1 ? "entry" : "entries"))") {
                        ScrollView([.horizontal, .vertical]) { Text(previewText).font(.caption.monospaced()).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading) }
                            .frame(height: 110).privacySensitive(redactionMode == .full)
                    }
                }.formStyle(.grouped)
                if let saveError { ShieldedWalletProblemText(message: saveError).padding(.horizontal, 18) }
                else if let savedNotice { Label(savedNotice, systemImage: "checkmark.circle.fill").font(.callout).foregroundStyle(.green).padding(.horizontal, 18) }
            }
        } footer: {
            ShieldedCopyButton(text: renderPayload(for: entries), sensitive: redactionMode == .full, label: "Copy")
            Spacer()
            Button("Cancel") { dismiss() }.keyboardShortcut(.cancelAction)
            Button(isWriting ? "Saving…" : "Save…", action: presentSavePanel).keyboardShortcut(.defaultAction).disabled(isWriting || entries.isEmpty)
        }
    }

    private func presentSavePanel() {
        saveError = nil; savedNotice = nil
        let panel = NSSavePanel(); panel.canCreateDirectories = true
        panel.allowedContentTypes = format == .csv ? [.commaSeparatedText] : [.plainText]
        panel.nameFieldStringValue = "cloak-shielded-activity-\(redactionMode == .redacted ? "redacted" : "full").\(format.fileExtension)"
        let data = Data(renderPayload(for: entries).utf8)
        panel.begin { res in
            guard res == .OK, let dest = panel.url else { return }
            isWriting = true
            Task {
                defer { isWriting = false }
                do {
                    try await Self.writeOwnerOnlyAtomically(data, to: dest)
                    savedNotice = "Saved \(dest.lastPathComponent)"
                    AccessibilityNotification.Announcement("Saved \(dest.lastPathComponent)").post()
                } catch { saveError = "Couldn’t save file: \(error.localizedDescription)" }
            }
        }
    }

    nonisolated private static func writeOwnerOnlyAtomically(_ data: Data, to url: URL) async throws {
        try await Task.detached(priority: .userInitiated) {
            let state = ShieldedPhase2Telemetry.signposter.beginInterval("ExportActivityWrite")
            defer { ShieldedPhase2Telemetry.signposter.endInterval("ExportActivityWrite", state) }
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

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Picker("Section", selection: $selectedTab) { ForEach(Tab.allCases) { Text($0.rawValue).tag($0) } }
                .pickerStyle(.segmented).labelsHidden().accessibilityLabel("Shielded wallet details")
            switch selectedTab {
            case .pool: ShieldedWalletPoolView(snapshot: poolSnapshot, isLoading: loadingTab == .pool, errorMessage: errorByTab[.pool], onRefresh: { Task { await load(.pool) } }, onSelectBucketAmount: onSelectBucketAmount)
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
        let iv = ShieldedPhase2Telemetry.signposter.beginInterval("LoadPhase2Tab"); defer { ShieldedPhase2Telemetry.signposter.endInterval("LoadPhase2Tab", iv) }
        loadingTab = tab; errorByTab[tab] = nil; defer { if loadingTab == tab { loadingTab = nil } }
        do {
            switch tab {
            case .pool: poolSnapshot = try await dataSource.loadPoolStats(chainId: chainId)
            case .notes: notesSnapshot = try await dataSource.loadNotesAndUTXOs(chainId: chainId)
            case .activity: activitySnapshot = try await dataSource.loadActivityHistory(chainId: chainId)
            }
        } catch { errorByTab[tab] = ShieldedWallet.message(for: error) ?? error.localizedDescription }
    }
}
#endif
