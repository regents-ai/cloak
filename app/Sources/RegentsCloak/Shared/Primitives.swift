import AppKit
import CloakChat
import CloakControl
import SwiftUI

/// Writes sensitive material to the local pasteboard only (concealed + transient) and auto-clears it.
@MainActor
enum ConcealedClipboard {
    static func copy(_ value: String, clearAfter seconds: Int = 60) {
        let pb = NSPasteboard.general; pb.prepareForNewContents(with: .currentHostOnly)
        let item = NSPasteboardItem(); item.setString(value, forType: .string)
        item.setData(Data(), forType: NSPasteboard.PasteboardType("org.nspasteboard.ConcealedType"))
        item.setData(Data(), forType: NSPasteboard.PasteboardType("org.nspasteboard.TransientType"))
        pb.writeObjects([item]); let count = pb.changeCount
        Task { try? await Task.sleep(for: .seconds(seconds)); if NSPasteboard.general.changeCount == count { NSPasteboard.general.clearContents() } }
    }
}

/// Safe timestamp formatting that avoids 1970 epoch artifacts and clock-skewed relative dates.
enum CloakDateFormat {
    static let minValidUnix: TimeInterval = 1_577_836_800 // 2020-01-01T00:00:00Z

    static func isPlausible(_ date: Date) -> Bool {
        date.timeIntervalSince1970 >= minValidUnix
    }

    static func timestamp(_ date: Date) -> String {
        guard isPlausible(date) else { return "Unknown" }
        return date.formatted(date: .abbreviated, time: .shortened)
    }

    static func isoTimestamp(_ raw: String?) -> String? {
        guard let trimmed = raw?.trimmingCharacters(in: .whitespacesAndNewlines), !trimmed.isEmpty else { return nil }
        let parsed = (try? Date(trimmed, strategy: .iso8601))
            ?? (try? Date(trimmed, strategy: Date.ISO8601FormatStyle(includingFractionalSeconds: true)))
        return parsed.map(timestamp) ?? trimmed
    }

    static func relative(_ date: Date, now: Date = .now) -> String {
        guard isPlausible(date) else { return "Unknown" }
        let delta = now.timeIntervalSince(date)
        if delta < -45 || abs(delta) > 7 * 86_400 {
            return date.formatted(date: .abbreviated, time: .shortened)
        }
        if delta < 45 { return "just now" }
        return date.formatted(.relative(presentation: .named))
    }

    static func freshness(checkedAt: Date, now: Date = .now) -> String {
        guard isPlausible(checkedAt) else { return "check time unknown" }
        let e = Int(now.timeIntervalSince(checkedAt))
        if e < -45 { return "checked \(checkedAt.formatted(date: .abbreviated, time: .shortened))" }
        if e < 45 { return "checked just now" }
        if e < 3600 { return "checked \(max(1, e / 60))m ago" }
        return e / 3600 < 24 ? "checked \(e / 3600)h ago" : "checked \(checkedAt.formatted(date: .abbreviated, time: .shortened))"
    }
}

/// Zero-safe byte-count formatting (avoids Foundation's "Zero KB" and UInt64->Int64 overflow).
enum CloakByteFormat {
    static func string(_ bytes: UInt64) -> String {
        bytes == 0 ? "0 B" : ByteCountFormatter.string(fromByteCount: Int64(min(bytes, UInt64(Int64.max))), countStyle: .file)
    }
    static func string(_ bytes: Int64) -> String {
        bytes <= 0 ? "0 B" : ByteCountFormatter.string(fromByteCount: bytes, countStyle: .file)
    }
    static func string(_ bytes: Int) -> String { string(Int64(bytes)) }

    /// Returns folder display label disambiguated with parent directory when basenames collide.
    static func folderLabel(for path: String, among allPaths: [String]) -> String {
        let url = URL(fileURLWithPath: path)
        let base = url.lastPathComponent
        let collides = allPaths.filter { URL(fileURLWithPath: $0).lastPathComponent == base }.count > 1
        let parent = url.deletingLastPathComponent().lastPathComponent
        return (collides && !parent.isEmpty && parent != "/") ? "\(parent) / \(base)" : base
    }
}

/// Standard sheet container with header, hairline dividers, content, and footer.
struct ActionSheetChrome<HeaderTrailing: View, Content: View, Footer: View>: View {
    let title: String; var subtitle: String? = nil; var symbol: String? = nil; var symbolTint: Color = .accentColor
    var width: CGFloat = 560; var minWidth: CGFloat? = nil; var minHeight: CGFloat? = nil; var height: CGFloat? = nil; var maxHeight: CGFloat? = nil
    var onDismissRequest: (() -> Void)? = nil
    @ViewBuilder var headerTrailing: () -> HeaderTrailing; @ViewBuilder var content: () -> Content; @ViewBuilder var footer: () -> Footer
    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            AdaptiveSplitRow(spacing: 10, verticalSpacing: 6, trailingWrap: .trailing) {
                HStack(alignment: .top, spacing: 10) {
                    if let symbol { Image(systemName: symbol).font(.title2).foregroundStyle(symbolTint).accessibilityHidden(true) }
                    VStack(alignment: .leading, spacing: 2) {
                        Text(verbatim: title).font(.headline).lineLimit(2).fixedSize(horizontal: false, vertical: true).help(title)
                        if let subtitle, !subtitle.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                            Text(verbatim: subtitle).font(.caption).monospacedDigit().foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        }
                    }.frame(minWidth: 0, alignment: .leading)
                }
            } trailing: {
                headerTrailing().fixedSize()
            }.padding(.horizontal, 18).padding(.vertical, 14)
            Divider(); content(); Divider()
            HStack(spacing: 10) { footer() }.padding(.horizontal, 18).padding(.vertical, 12)
        }
        .frame(minWidth: minWidth ?? min(width, 320), idealWidth: width, maxWidth: width, minHeight: minHeight ?? height.map { min($0, 440) }, idealHeight: height)
        .frame(maxHeight: maxHeight).buttonStyle(.cloakPush).dismissOnSheetRequest(onDismissRequest)
    }
}

extension ActionSheetChrome where HeaderTrailing == EmptyView {
    init(title: String, subtitle: String? = nil, symbol: String? = nil, symbolTint: Color = .accentColor, width: CGFloat = 560, minWidth: CGFloat? = nil, minHeight: CGFloat? = nil, height: CGFloat? = nil, maxHeight: CGFloat? = nil, onDismissRequest: (() -> Void)? = nil, @ViewBuilder content: @escaping () -> Content, @ViewBuilder footer: @escaping () -> Footer) {
        self.init(title: title, subtitle: subtitle, symbol: symbol, symbolTint: symbolTint, width: width, minWidth: minWidth, minHeight: minHeight, height: height, maxHeight: maxHeight, onDismissRequest: onDismissRequest, headerTrailing: { EmptyView() }, content: content, footer: footer)
    }
}

/// Reusable modal sheet for funding, send, withdraw, and swap flows.
struct FundActionSheet<Content: View, FooterLeading: View>: View {
    let title: String; var subtitle: String? = nil; var primaryTitle: String; var primaryDisabled = false; var busy = false
    var width: CGFloat = 460; var minWidth: CGFloat? = nil; var minHeight: CGFloat? = nil; var height: CGFloat? = nil; var maxHeight: CGFloat? = nil
    var cancelTitle = "Cancel"; let onCancel: () -> Void; let onPrimary: () -> Void
    @ViewBuilder var footerLeading: () -> FooterLeading; @ViewBuilder var content: () -> Content
    var body: some View {
        ActionSheetChrome(title: title, subtitle: subtitle, width: width, minWidth: minWidth, minHeight: minHeight, height: height, maxHeight: maxHeight, onDismissRequest: { if !busy { onCancel() } }) {
            Form { content() }.formStyle(.grouped)
        } footer: {
            if busy { ProgressView().controlSize(.small) }
            footerLeading(); Spacer(minLength: 0)
            Button(cancelTitle) { if !busy { onCancel() } }.keyboardShortcut(.cancelAction).disabled(busy).fixedSize()
            Button(primaryTitle, action: onPrimary).buttonStyle(.cloakProminent).keyboardShortcut(.defaultAction).disabled(primaryDisabled || busy).fixedSize()
        }.modalEditingGuard(busy)
    }
}

extension FundActionSheet where FooterLeading == EmptyView {
    init(title: String, subtitle: String? = nil, primaryTitle: String, primaryDisabled: Bool = false, busy: Bool = false, width: CGFloat = 460, minWidth: CGFloat? = nil, minHeight: CGFloat? = nil, height: CGFloat? = nil, maxHeight: CGFloat? = nil, cancelTitle: String = "Cancel", onCancel: @escaping () -> Void, onPrimary: @escaping () -> Void, @ViewBuilder content: @escaping () -> Content) {
        self.init(title: title, subtitle: subtitle, primaryTitle: primaryTitle, primaryDisabled: primaryDisabled, busy: busy, width: width, minWidth: minWidth, minHeight: minHeight, height: height, maxHeight: maxHeight, cancelTitle: cancelTitle, onCancel: onCancel, onPrimary: onPrimary, footerLeading: { EmptyView() }, content: content)
    }
}

/// Confirmation sheet before opening an external URL in the user's default browser.
struct ExternalBrowserConfirmSheet: View {
    let url: URL
    let onConfirm: () -> Void
    let onClose: () -> Void
    @Bindable var settings: AppSettings = .standard
    @ScaledMetric(relativeTo: .caption) private var closeSide: CGFloat = 24
    private var offlineBlocked: Bool { settings.offlineSessionEnforced }
    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack(alignment: .top, spacing: 12) {
                Image(systemName: offlineBlocked ? "wifi.slash" : "arrow.up.right.square")
                    .font(.title2)
                    .foregroundStyle(offlineBlocked ? Color.orange : Color.accentColor)
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 4) {
                    Text(
                        offlineBlocked
                            ? "External link blocked during Offline Session"
                            : "Open external link in your default browser?"
                    )
                    .font(.headline)
                    .fixedSize(horizontal: false, vertical: true)
                    Text(
                        offlineBlocked
                            ? "Strict Offline Session is active. End Offline Session in Settings → General before opening external links."
                            : "Your browser will connect directly outside Cloak and reveal your IP address."
                    )
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                }
                .frame(minWidth: 0, alignment: .leading)
                Spacer(minLength: 8)
                Button(action: onClose) {
                    Image(systemName: "xmark")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(.secondary)
                        .frame(width: closeSide, height: closeSide)
                }
                .buttonStyle(.tactile(Circle(), pressScale: 0.92, hoverOpacity: 0.12))
                .accessibilityLabel("Close")
                .accessibilityIdentifier("cloak.externalLink.close")
                .keyboardShortcut(.cancelAction)
            }
            ScrollView {
                Text(url.absoluteString)
                    .font(.caption.monospaced())
                    .fixedSize(horizontal: false, vertical: true)
                    .textSelection(.enabled)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
            .frame(minHeight: 28, maxHeight: 120)
            .padding(10)
            .background(
                Color(nsColor: .textBackgroundColor),
                in: RoundedRectangle(cornerRadius: 8, style: .continuous)
            )
            .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(.separator))
            HStack(spacing: 10) {
                Button("") { onClose() }
                    .keyboardShortcut("w", modifiers: .command)
                    .frame(width: 0, height: 0)
                    .opacity(0)
                    .accessibilityHidden(true)
                Button("Copy Link") { Clipboard.copy(url.absoluteString) }.fixedSize()
                Spacer(minLength: 0)
                Button("Cancel", action: onClose).fixedSize()
                if !offlineBlocked {
                    Button("Open in Browser") {
                        guard !AppSettings.standard.offlineSessionEnforced else { return }
                        onConfirm()
                        onClose()
                    }
                    .buttonStyle(.borderedProminent)
                    .keyboardShortcut(.defaultAction)
                    .accessibilityIdentifier("cloak.externalLink.yes")
                    .fixedSize()
                }
            }
        }
        .padding(20)
        .frame(minWidth: 300, idealWidth: 440, maxWidth: 480)
        .onExitCommand { onClose() }
        .dismissOnSheetRequest(onClose)
    }
}

/// Clean inline banner for notices, warnings, and errors without heavy nested cards.
struct InlineNoticeBanner<Trailing: View>: View {
    let text: String; var title: String? = nil; var tone: Tone = .attention; var symbol: String? = nil; var onDismiss: (() -> Void)? = nil
    @ViewBuilder var trailing: () -> Trailing
    private var hasTrailingContent: Bool { Trailing.self != EmptyView.self || onDismiss != nil }
    private var leadingContent: some View {
        HStack(alignment: title == nil ? .center : .top, spacing: 8) {
            Image(systemName: symbol ?? tone.symbol).font(.callout).foregroundStyle(tone.color).accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                if let title { Text(verbatim: title).font(.callout.weight(.semibold)).fixedSize(horizontal: false, vertical: true) }
                Text(verbatim: text)
                    .font(title == nil ? .callout : .caption)
                    .foregroundStyle(title == nil ? .primary : .secondary)
                    .fixedSize(horizontal: false, vertical: true)
                    .textSelection(.enabled)
            }.frame(minWidth: 0, alignment: .leading)
        }
    }
    var body: some View {
        Group {
            if hasTrailingContent {
                AdaptiveSplitRow(
                    alignment: title == nil ? .center : .top,
                    spacing: 8,
                    verticalSpacing: 6,
                    minSpacer: 4,
                    leadingMinWidth: 140,
                    trailingWrap: .trailing
                ) {
                    leadingContent
                } trailing: {
                    HStack(spacing: 6) {
                        trailing()
                        if let onDismiss {
                            Button(action: onDismiss) {
                                Label("Dismiss", systemImage: "xmark")
                                    .labelStyle(.iconOnly)
                                    .foregroundStyle(.secondary)
                                    .frame(width: 20, height: 20)
                            }
                                .buttonStyle(.tactile(Circle(), pressScale: 0.92, hoverOpacity: 0.10))
                        }
                    }
                }
            } else {
                leadingContent
            }
        }
        .padding(.horizontal, 12).padding(.vertical, 9)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(tone.color.opacity(0.08), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
    }
}

extension InlineNoticeBanner where Trailing == EmptyView {
    init(_ text: String, title: String? = nil, tone: Tone = .attention, symbol: String? = nil, onDismiss: (() -> Void)? = nil) {
        self.init(text: text, title: title, tone: tone, symbol: symbol, onDismiss: onDismiss) { EmptyView() }
    }
}

/// Quiet hairline-separated section group (replaces stacked custom bordered cards).
struct SectionGroup<HeaderTrailing: View, Content: View>: View {
    let title: String; var symbol: String? = nil; @ViewBuilder var headerTrailing: () -> HeaderTrailing; @ViewBuilder var content: () -> Content
    init(title: String, symbol: String? = nil, @ViewBuilder headerTrailing: @escaping () -> HeaderTrailing, @ViewBuilder content: @escaping () -> Content) {
        self.title = title; self.symbol = symbol; self.headerTrailing = headerTrailing; self.content = content
    }
    init(_ title: String, symbol: String? = nil, @ViewBuilder headerTrailing: @escaping () -> HeaderTrailing, @ViewBuilder content: @escaping () -> Content) {
        self.init(title: title, symbol: symbol, headerTrailing: headerTrailing, content: content)
    }
    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 6) {
                if let symbol { Image(systemName: symbol).font(.caption).foregroundStyle(.secondary).accessibilityHidden(true) }
                Text(title).font(.headline); Spacer(minLength: 4); headerTrailing()
            }; content()
        }.frame(maxWidth: .infinity, alignment: .leading)
    }
}

extension SectionGroup where HeaderTrailing == EmptyView {
    init(_ title: String, symbol: String? = nil, @ViewBuilder content: @escaping () -> Content) { self.init(title, symbol: symbol, headerTrailing: { EmptyView() }, content: content) }
}

/// Compact key-value row with optional monospaced formatting and trailing content.
struct KeyValueRow<Trailing: View>: View {
    let label: String; let value: String; var monospaced = false; var labelWidth: CGFloat? = nil; @ViewBuilder var trailing: () -> Trailing
    @ScaledMetric(relativeTo: .caption) private var captionScale: CGFloat = 100
    @Environment(\.layoutDirection) private var layoutDirection
    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Text(label).font(.caption).foregroundStyle(.secondary).frame(width: labelWidth.map { $0 * (captionScale / 100) }, alignment: .leading)
            Text(verbatim: value)
                .font(monospaced ? .system(.caption, design: .monospaced) : .caption)
                .foregroundStyle(.primary)
                .fixedSize(horizontal: false, vertical: true)
                .environment(\.layoutDirection, monospaced ? .leftToRight : layoutDirection)
                .textSelection(.enabled)
            Spacer(minLength: 0); trailing()
        }
    }
}

extension KeyValueRow where Trailing == EmptyView {
    init(_ label: String, value: String, monospaced: Bool = false, labelWidth: CGFloat? = nil) { self.init(label: label, value: value, monospaced: monospaced, labelWidth: labelWidth) { EmptyView() } }
}

/// Monospaced address/digest row with copy button (supports standard or custom concealed pasteboard copy).
struct CopyableAddressRow: View {
    let label: String?; let value: String; var copyTitle = "Copy"; var wrap = false; var labelWidth: CGFloat? = nil; var onCopy: (() -> Void)? = nil
    @State private var copied = false
    init(_ label: String? = nil, value: String, copyTitle: String = "Copy", wrap: Bool = false, labelWidth: CGFloat? = nil, onCopy: (() -> Void)? = nil) {
        self.label = label; self.value = value; self.copyTitle = copyTitle; self.wrap = wrap; self.labelWidth = labelWidth; self.onCopy = onCopy
    }
    var body: some View {
        HStack(alignment: wrap ? .top : .firstTextBaseline, spacing: 8) {
            if let label { Text(label).font(.caption).foregroundStyle(.secondary).frame(width: labelWidth, alignment: .leading) }
            Text(verbatim: value).font(.system(.caption, design: .monospaced)).lineLimit(wrap ? nil : 1).truncationMode(.middle).fixedSize(horizontal: false, vertical: wrap).environment(\.layoutDirection, .leftToRight).textSelection(.enabled).help(value)
            Spacer(minLength: 4)
            if let onCopy {
                Button {
                    onCopy(); withAnimation(Motion.quick) { copied = true }
                    Task { try? await Task.sleep(for: .seconds(1.5)); withAnimation(Motion.quick) { copied = false } }
                } label: { Label(copied ? "Copied" : copyTitle, systemImage: copied ? "checkmark" : "doc.on.doc").labelStyle(.iconOnly).contentTransition(.symbolEffect(.replace)).frame(width: 22, height: 22) }
                    .buttonStyle(.tactile(Circle(), pressScale: 0.92)).tip(copied ? "Copied" : copyTitle)
            } else { CopyButton(copyTitle, side: 22, text: value) }
        }
    }
}

/// Verification/proof status row combining label, optional status pill, detail/hash, and copy/trailing controls.
struct ProofBadgeRow<Trailing: View>: View {
    let label: String; var badge: (text: String, tone: Tone)? = nil; var detail: String? = nil; var monospacedDetail = false
    var copyValue: String? = nil; var copyTitle = "Copy"; @ViewBuilder var trailing: () -> Trailing
    var body: some View {
        LabeledContent(label) {
            HStack(spacing: 6) {
                if let badge { CalmStatusLabel(badge.text, badge.tone).fixedSize() }
                if let detail { Text(detail).font(monospacedDetail ? .system(.caption, design: .monospaced) : .caption).foregroundStyle(monospacedDetail ? .primary : .secondary).lineLimit(monospacedDetail ? 1 : 2).truncationMode(.middle).textSelection(.enabled).help(detail) }
                if let copyValue { CopyButton(copyTitle, side: 22, text: copyValue) }; trailing()
            }
        }
    }
}

extension ProofBadgeRow where Trailing == EmptyView {
    init(_ label: String, badge: (String, Tone)? = nil, detail: String? = nil, monospacedDetail: Bool = false, copyValue: String? = nil, copyTitle: String = "Copy") {
        self.init(label: label, badge: badge.map { ($0.0, $0.1) }, detail: detail, monospacedDetail: monospacedDetail, copyValue: copyValue, copyTitle: copyTitle) { EmptyView() }
    }
}

/// Clean horizontal typographic hairline strip for summary KPIs.
struct MetricStripItem: Identifiable {
    let id, label, value, detail: String
    init(_ label: String, value: String, detail: String) { self.id = label; self.label = label; self.value = value; self.detail = detail }
}

struct MetricHairlineStrip: View {
    let items: [MetricStripItem]
    @ScaledMetric(relativeTo: .title3) private var twoColMinWidth: CGFloat = 340
    private func cell(_ item: MetricStripItem, leadingPad: CGFloat) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(verbatim: item.label).font(.caption).foregroundStyle(.secondary).lineLimit(1).help(item.label)
            Text(verbatim: item.value)
                .font(.title3.weight(.semibold).monospacedDigit())
                .lineLimit(1)
                .minimumScaleFactor(0.55)
                .help(item.value)
            Text(verbatim: item.detail)
                .font(.caption2)
                .foregroundStyle(.secondary)
                .lineLimit(2)
                .fixedSize(horizontal: false, vertical: true)
                .help(item.detail)
        }.frame(maxWidth: .infinity, alignment: .leading).padding(.vertical, 10).padding(.leading, leadingPad).padding(.trailing, 8)
    }
    var body: some View {
        VStack(spacing: 0) {
            Divider()
            ViewThatFits(in: .horizontal) {
                HStack(alignment: .top, spacing: 0) {
                    ForEach(Array(items.enumerated()), id: \.element.id) { idx, item in
                        if idx > 0 { Divider().padding(.vertical, 8) }
                        cell(item, leadingPad: idx == 0 ? 0 : 12).fixedSize(horizontal: true, vertical: false).frame(maxWidth: .infinity, alignment: .leading)
                    }
                }
                LazyVGrid(
                    columns: [
                        GridItem(.flexible(minimum: 140), spacing: 10, alignment: .top),
                        GridItem(.flexible(minimum: 140), spacing: 10, alignment: .top),
                    ],
                    alignment: .leading,
                    spacing: 6
                ) {
                    ForEach(items) { item in cell(item, leadingPad: 0) }
                }.frame(minWidth: twoColMinWidth)
                VStack(alignment: .leading, spacing: 0) {
                    ForEach(Array(items.enumerated()), id: \.element.id) { idx, item in
                        if idx > 0 { Divider() }
                        cell(item, leadingPad: 0)
                    }
                }
            }
            Divider()
        }
    }
}

/// Labeled copy button with temporary "Copied" confirmation state.
struct CopyActionButton: View {
    let title: String; var copiedTitle = "Copied"; let copy: () -> Void
    @State private var copied = false; @Environment(\.accessibilityReduceMotion) private var reduceMotion
    init(_ title: String = "Copy", copiedTitle: String = "Copied", text: String) { self.title = title; self.copiedTitle = copiedTitle; self.copy = { Clipboard.copy(text) } }
    init(_ title: String = "Copy", copiedTitle: String = "Copied", text: String, concealedClearAfter seconds: Int) { self.title = title; self.copiedTitle = copiedTitle; self.copy = { ConcealedClipboard.copy(text, clearAfter: seconds) } }
    init(_ title: String = "Copy", copiedTitle: String = "Copied", copy: @escaping () -> Void) { self.title = title; self.copiedTitle = copiedTitle; self.copy = copy }
    var body: some View {
        Button {
            copy(); withAnimation(reduceMotion ? nil : Motion.quick) { copied = true }
            Task { try? await Task.sleep(for: .seconds(1.5)); withAnimation(reduceMotion ? nil : Motion.quick) { copied = false } }
        } label: { Label(copied ? copiedTitle : title, systemImage: copied ? "checkmark" : "doc.on.doc").contentTransition(reduceMotion ? .opacity : .symbolEffect(.replace)) }
    }
}

/// Compact selectable code snippet block with integrated copy action.
struct CodeSnippetBox: View {
    let title, code: String; var buttonTitle = "Copy"; var caption: String? = nil
    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 8) { Text(title).font(.caption.weight(.semibold)).foregroundStyle(.secondary); Spacer(); CopyActionButton(buttonTitle, text: code).controlSize(.small).fixedSize() }
            Text(code).font(.caption.monospaced()).textSelection(.enabled).fixedSize(horizontal: false, vertical: true).padding(10).frame(maxWidth: .infinity, alignment: .leading)
                .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 8, style: .continuous)).overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(.separator))
            if let caption { Text(caption).font(.caption2).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) }
        }
    }
}

/// Animated rotating-chevron disclosure button with built-in Reduce Motion support.
struct DisclosureHeader<Trailing: View>: View {
    let title: String; @Binding var isExpanded: Bool; var secondaryTitle = false; var symbol: String? = nil; @ViewBuilder var trailing: () -> Trailing
    @Environment(\.accessibilityReduceMotion) private var reduceMotion; @ScaledMetric(relativeTo: .caption) private var chevronWidth: CGFloat = 12
    var body: some View {
        Button { withAnimation(reduceMotion ? nil : Motion.settle) { isExpanded.toggle() } } label: {
            HStack(spacing: 6) {
                Image(systemName: "chevron.right").flipsForRightToLeftLayoutDirection(true).font(.caption.weight(.semibold)).foregroundStyle(.secondary).rotationEffect(.degrees(isExpanded ? 90 : 0)).frame(width: chevronWidth).accessibilityHidden(true)
                if let symbol { Image(systemName: symbol).foregroundStyle(.secondary).accessibilityHidden(true) }
                Text(title).font(secondaryTitle ? .callout : .body).foregroundStyle(secondaryTitle ? .secondary : .primary).lineLimit(1).truncationMode(.tail)
                Spacer(minLength: 4); trailing()
            }.frame(maxWidth: .infinity, alignment: .leading).contentShape(.rect).textSelection(.disabled)
        }.buttonStyle(.tactile(cornerRadius: 6, pressScale: 0.99, hoverOpacity: 0.08, outset: 4)).accessibilityValue(isExpanded ? "Expanded" : "Collapsed")
    }
}

extension DisclosureHeader where Trailing == EmptyView {
    init(_ title: String, isExpanded: Binding<Bool>, secondaryTitle: Bool = false, symbol: String? = nil) { self.init(title: title, isExpanded: isExpanded, secondaryTitle: secondaryTitle, symbol: symbol) { EmptyView() } }
}

/// Compact capsule chip for counts, RAM budgets, and capability tags.
struct MetricPill: View {
    let text: String; var tint: Color = .secondary; var fillOpacity: Double = 0.08
    init(_ text: String, tint: Color = .secondary, fillOpacity: Double = 0.08) { self.text = text; self.tint = tint; self.fillOpacity = fillOpacity }
    var body: some View {
        Text(text).font(.caption2.weight(.medium)).foregroundStyle(tint).monospacedDigit().padding(.horizontal, 6).padding(.vertical, 1.5).background(tint.opacity(fillOpacity), in: Capsule()).fixedSize()
    }
}

/// Compact inline notice/status row for grouped `Form` sections.
struct BannerBox<Trailing: View>: View {
    let symbol: String; var tint: Color = .orange; var title: String? = nil; let detail: String; @ViewBuilder var trailing: () -> Trailing
    var body: some View {
        AdaptiveSplitRow(spacing: 8, verticalSpacing: 6, trailingWrap: .trailing) {
            HStack(alignment: title == nil ? .center : .top, spacing: 8) {
                Image(systemName: symbol).foregroundStyle(tint).accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 2) {
                    if let title { Text(verbatim: title).font(.callout.weight(.medium)) }
                    Text(verbatim: detail).font(.caption).foregroundStyle(title == nil ? .primary : .secondary).fixedSize(horizontal: false, vertical: true)
                }.frame(minWidth: 0, alignment: .leading)
            }
        } trailing: {
            trailing()
        }.padding(.vertical, 2)
    }
}

extension BannerBox where Trailing == EmptyView {
    init(symbol: String, tint: Color = .orange, title: String? = nil, detail: String) { self.init(symbol: symbol, tint: tint, title: title, detail: detail) { EmptyView() } }
}

/// Section header with optional info popover and trailing content.
struct SectionHeader<Trailing: View>: View {
    let title: String; var infoTitle: String? = nil; var infoNote: String? = nil; @ViewBuilder var trailing: () -> Trailing
    var body: some View {
        HStack(spacing: 4) { Text(title); if let infoNote { InfoButton(infoTitle ?? "About \(title)", note: infoNote) }; Spacer(minLength: 0); trailing() }
    }
}

extension SectionHeader where Trailing == EmptyView {
    init(_ title: String, infoTitle: String? = nil, infoNote: String? = nil) { self.init(title: title, infoTitle: infoTitle, infoNote: infoNote) { EmptyView() } }
}

/// Standard row with optional leading symbol, title/subtitle, and trailing controls.
struct ActionRow<Trailing: View>: View {
    let title: String; var subtitle: String? = nil; var symbol: String? = nil; var symbolTint: Color = .secondary; @ViewBuilder var trailing: () -> Trailing
    var body: some View {
        HStack(alignment: .center, spacing: 10) {
            if let symbol { Image(systemName: symbol).foregroundStyle(symbolTint).accessibilityHidden(true) }
            VStack(alignment: .leading, spacing: 2) { Text(title).font(.callout.weight(.medium)); if let subtitle, !subtitle.isEmpty { Text(subtitle).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) } }
            Spacer(minLength: 8); trailing()
        }.padding(.vertical, 2)
    }
}

/// Labeled monospaced value row with optional status pill and copy button.
struct CopyableMonoRow: View {
    let label: String; let value: String; var display: String? = nil; var tooltip: String? = nil; var copyTitle = "Copy"; var maxWidth: CGFloat? = 230; var pill: (String, Tone)? = nil; var buttonSide: CGFloat = 26
    var body: some View {
        LabeledContent(label) {
            HStack(spacing: 4) {
                if let pill { CalmStatusLabel(pill.0, pill.1).fixedSize() }
                Text(display ?? value).font(.caption.monospaced()).textSelection(.enabled).lineLimit(1).truncationMode(.middle).frame(maxWidth: maxWidth, alignment: .trailing).help(tooltip ?? value)
                CopyButton(copyTitle, side: buttonSide, text: value).overhanging()
            }
        }
    }
}

/// Reusable incremental pagination button ("Show N more (M remaining)").
struct PagedListFooter: View {
    enum Style { case standard, push, pushFullWidth, link, borderless }
    let total: Int
    @Binding var visible: Int
    var step = 50
    var verb = "Show"
    var noun: String? = nil
    var singularNoun: String? = nil
    var suffix = "remaining"
    var style: Style = .standard
    var controlSize: ControlSize = .small
    private func resolvedNoun(for shown: Int) -> String? {
        guard let noun else { return nil }
        guard shown == 1 else { return noun }
        if let singularNoun { return singularNoun }
        if noun.hasSuffix("ies") && noun.count > 3 { return String(noun.dropLast(3)) + "y" }
        if noun.hasSuffix("s") && !noun.hasSuffix("ss") && noun.count > 1 { return String(noun.dropLast()) }
        return noun
    }
    var body: some View {
        let rem = total - visible
        if rem > 0 {
            let shown = min(step, rem)
            let label = "\(verb) \(shown.formatted()) more\(resolvedNoun(for: shown).map { " \($0)" } ?? "") (\(rem.formatted()) \(suffix))"
            switch style {
            case .standard: Button(label) { visible += step }.controlSize(controlSize).monospacedDigit()
            case .push: Button(label) { visible += step }.buttonStyle(.cloakPush).controlSize(controlSize).monospacedDigit()
            case .pushFullWidth: Button(label) { visible += step }.buttonStyle(.cloakPush).controlSize(controlSize).monospacedDigit().frame(maxWidth: .infinity)
            case .link: Button(label) { visible += step }.buttonStyle(.link).font(.caption).monospacedDigit()
            case .borderless: Button(label) { visible += step }.buttonStyle(.borderless).font(.caption2).monospacedDigit()
            }
        }
    }
}

/// Privacy-sensitive numbered recovery phrase grid shared by Shielded EVM and Zcash wallets.
struct PhraseGrid: View {
    let words: [String]; var compact = false
    @ScaledMetric(relativeTo: .body) private var indexWidth: CGFloat = 22
    var body: some View {
        if words.isEmpty {
            Text("No recovery phrase words available.").font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
        } else {
            LazyVGrid(columns: [GridItem(.adaptive(minimum: 120), spacing: compact ? 8 : 12, alignment: .leading)], alignment: .leading, spacing: compact ? 6 : 10) {
                ForEach(Array(words.enumerated()), id: \.offset) { i, word in
                    HStack(spacing: compact ? 4 : 6) {
                        Text(compact ? "\(i + 1)." : "\(i + 1)").font(compact ? .caption : .body).monospacedDigit().foregroundStyle(.secondary).frame(minWidth: indexWidth, alignment: .trailing)
                        Text(verbatim: word).font(compact ? .caption.monospaced().weight(.medium) : .body.monospaced()).lineLimit(1).minimumScaleFactor(0.85)
                    }
                    .padding(.horizontal, compact ? 6 : 0).padding(.vertical, compact ? 3 : 0)
                    .frame(maxWidth: compact ? .infinity : nil, alignment: .leading)
                    .background(compact ? Color.primary.opacity(0.04) : .clear, in: RoundedRectangle(cornerRadius: 5, style: .continuous))
                }
            }.privacySensitive().padding(.vertical, compact ? 0 : 6)
        }
    }
}

/// Shared Local-Only disabled form for Cloud and Wallet surfaces.
struct LocalOnlyDisabledPane: View {
    let title, message: String; let profile: SecurityProfile; var showOffPill = true; var showGeneral: (() -> Void)? = nil; var arrivalTarget: ArrivalTarget? = nil
    var body: some View {
        Form {
            Section {
                HStack(alignment: .top, spacing: 10) {
                    Image(systemName: profile.symbol).font(.title2).foregroundStyle(.orange).accessibilityHidden(true)
                    VStack(alignment: .leading, spacing: 6) {
                        TMFlowLayout(spacing: 8) { Text(title).font(.headline); if showOffPill { CalmStatusLabel("Off", .off).fixedSize() } }
                        Text(message).font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        if let showGeneral {
                            let btn = Button("Open Connections…", action: showGeneral).buttonStyle(.cloakProminent).controlSize(.small)
                            if let arrivalTarget { btn.arrivalPulse(arrivalTarget, cornerRadius: 7) } else { btn }
                        }
                    }
                }.padding(.vertical, 4)
            }
        }
    }
}

struct TokenTorToggleRow: View {
    @Bindable var settings: AppSettings
    var body: some View {
        let required = settings.securityProfile.enforcesTorAndCover || settings.paranoidModeEnabled
        let route = settings.tokenTor ? "Currently using Tor. Providers can not see your IP address."
            : "Currently using direct HTTPS. Providers can see your IP address."
        SubtitledSwitchRow(title: "Route through Tor",
            subtitle: required ? "Required by your privacy settings." : route, isOn: $settings.tokenTor).disabled(required)
    }
}

/// Switch toggle with primary title and secondary explanatory caption.
struct SubtitledSwitchRow: View {
    let title, subtitle: String; @Binding var isOn: Bool; var mediumTitle = false
    var body: some View {
        Toggle(isOn: $isOn) {
            VStack(alignment: .leading, spacing: 2) {
                Text(title).font(mediumTitle ? .callout.weight(.medium) : .body).fixedSize(horizontal: false, vertical: true)
                Text(subtitle).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
        }.toggleStyle(.switch)
    }
}

/// Horizontal info-plus-actions row that wraps actions below on narrow widths.
struct ResponsiveActionRow<Info: View, Actions: View>: View {
    var alignment: VerticalAlignment = .center; var minWidth: CGFloat = 160; var idealWidth: CGFloat = 220; var hSpacing: CGFloat = 10; var vSpacing: CGFloat = 6
    @ViewBuilder let info: () -> Info; @ViewBuilder let actions: () -> Actions
    var body: some View {
        ViewThatFits(in: .horizontal) {
            HStack(alignment: alignment, spacing: hSpacing) { info().frame(minWidth: minWidth, idealWidth: idealWidth, maxWidth: .infinity, alignment: .leading); actions() }
            VStack(alignment: .leading, spacing: vSpacing) { info(); HStack { Spacer(minLength: 0); actions() } }
        }
    }
}

/// Wrapping horizontal flow layout with vertically centered rows.
struct TMFlowLayout: SwiftUI.Layout {
    var spacing: CGFloat = 6, lineSpacing: CGFloat? = nil
    private var rowGap: CGFloat { lineSpacing ?? spacing }
    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let maxW = proposal.width ?? .infinity, child = maxW.isFinite ? ProposedViewSize(width: maxW, height: nil) : .unspecified
        var x: CGFloat = 0, y: CGFloat = 0, rowH: CGFloat = 0, usedW: CGFloat = 0
        for s in subviews {
            let sz = s.sizeThatFits(child), w = min(sz.width, maxW)
            if x > 0 && x + w > maxW { y += rowH + rowGap; x = 0; rowH = 0 }
            usedW = max(usedW, x + w); x += w + spacing; rowH = max(rowH, sz.height)
        }
        return CGSize(width: min(usedW, maxW), height: y + rowH)
    }
    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        let maxW = bounds.width, child = ProposedViewSize(width: maxW, height: nil)
        var rows: [[(LayoutSubview, CGSize)]] = [], cur: [(LayoutSubview, CGSize)] = [], x: CGFloat = 0
        for s in subviews {
            let sz = s.sizeThatFits(child), w = min(sz.width, maxW)
            if !cur.isEmpty && x + w > maxW { rows.append(cur); cur = []; x = 0 }
            cur.append((s, CGSize(width: w, height: sz.height))); x += w + spacing
        }
        if !cur.isEmpty { rows.append(cur) }
        var y = bounds.minY
        for row in rows {
            let rowH = row.map(\.1.height).max() ?? 0; var rx = bounds.minX
            for (s, sz) in row { s.place(at: CGPoint(x: rx, y: y + (rowH - sz.height) / 2), proposal: ProposedViewSize(width: sz.width, height: sz.height)); rx += sz.width + spacing }
            y += rowH + rowGap
        }
    }
}
