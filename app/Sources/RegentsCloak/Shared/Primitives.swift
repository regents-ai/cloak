import AppKit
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
            HStack(alignment: .top, spacing: 10) {
                if let symbol { Image(systemName: symbol).font(.title2).foregroundStyle(symbolTint).accessibilityHidden(true) }
                VStack(alignment: .leading, spacing: 2) {
                    Text(title).font(.headline).lineLimit(2).fixedSize(horizontal: false, vertical: true).help(title)
                    if let subtitle, !subtitle.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                        Text(subtitle).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    }
                }.frame(minWidth: 0, alignment: .leading)
                Spacer(minLength: 8); headerTrailing().fixedSize()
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
    let url: URL; let onConfirm: () -> Void; let onClose: () -> Void
    @ScaledMetric(relativeTo: .caption) private var closeSide: CGFloat = 24
    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack(alignment: .top, spacing: 12) {
                Image(systemName: "arrow.up.right.square").font(.title2).foregroundStyle(Color.accentColor).accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 4) {
                    Text("Open external link in your default browser?").font(.headline).fixedSize(horizontal: false, vertical: true)
                    Text("Your browser will connect directly outside Cloak.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                }.frame(minWidth: 0, alignment: .leading)
                Spacer(minLength: 8)
                Button(action: onClose) {
                    Image(systemName: "xmark").font(.caption.weight(.semibold)).foregroundStyle(.secondary).frame(width: closeSide, height: closeSide)
                }.buttonStyle(.tactile(Circle(), pressScale: 0.92, hoverOpacity: 0.12)).accessibilityLabel("Close").accessibilityIdentifier("cloak.externalLink.close").keyboardShortcut(.cancelAction)
            }
            ScrollView {
                Text(url.absoluteString).font(.caption.monospaced()).fixedSize(horizontal: false, vertical: true).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
            }.frame(minHeight: 28, maxHeight: 120).padding(10).background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(.separator))
            HStack(spacing: 10) {
                Button("") { onClose() }.keyboardShortcut("w", modifiers: .command).frame(width: 0, height: 0).opacity(0).accessibilityHidden(true)
                Spacer(minLength: 0)
                Button("Cancel", action: onClose).fixedSize()
                Button("Open in Browser") { onConfirm(); onClose() }.buttonStyle(.borderedProminent).keyboardShortcut(.defaultAction).accessibilityIdentifier("cloak.externalLink.yes").fixedSize()
            }
        }.padding(20).frame(minWidth: 300, idealWidth: 440, maxWidth: 480).onExitCommand { onClose() }.dismissOnSheetRequest(onClose)
    }
}

/// Clean inline banner for notices, warnings, and errors without heavy nested cards.
struct InlineNoticeBanner<Trailing: View>: View {
    let text: String; var title: String? = nil; var tone: Tone = .attention; var symbol: String? = nil; var onDismiss: (() -> Void)? = nil
    @ViewBuilder var trailing: () -> Trailing
    var body: some View {
        HStack(alignment: title == nil ? .center : .top, spacing: 8) {
            Image(systemName: symbol ?? tone.symbol).font(.callout).foregroundStyle(tone.color).accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                if let title { Text(title).font(.callout.weight(.semibold)) }
                Text(text).font(title == nil ? .callout : .caption).foregroundStyle(title == nil ? .primary : .secondary).fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
            }
            Spacer(minLength: 4); trailing()
            if let onDismiss {
                Button(action: onDismiss) { Label("Dismiss", systemImage: "xmark").labelStyle(.iconOnly).foregroundStyle(.secondary).frame(width: 20, height: 20) }
                    .buttonStyle(.tactile(Circle(), pressScale: 0.92, hoverOpacity: 0.10))
            }
        }.padding(.horizontal, 12).padding(.vertical, 9).frame(maxWidth: .infinity, alignment: .leading).background(tone.color.opacity(0.08), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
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
    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Text(label).font(.caption).foregroundStyle(.secondary).frame(width: labelWidth.map { $0 * (captionScale / 100) }, alignment: .leading)
            Text(value).font(monospaced ? .system(.caption, design: .monospaced) : .caption).foregroundStyle(.primary).fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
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
            Text(value).font(.system(.caption, design: .monospaced)).lineLimit(wrap ? nil : 1).truncationMode(.middle).fixedSize(horizontal: false, vertical: wrap).textSelection(.enabled).help(value)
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
                if let badge { StatusPill(badge.text, badge.tone).fixedSize() }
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

/// Shared account/rail summary block for wallet and funding views.
struct RailAccountCard<Actions: View, Body: View>: View {
    let title: String; var subtitle: String? = nil; var balance: String? = nil; var badge: (text: String, tone: Tone)? = nil
    @ViewBuilder var actions: () -> Actions; @ViewBuilder var content: () -> Body
    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                VStack(alignment: .leading, spacing: 2) {
                    HStack(spacing: 6) { Text(title).font(.headline); if let badge { StatusPill(badge.text, badge.tone) } }
                    if let subtitle { Text(subtitle).font(.caption).foregroundStyle(.secondary) }
                }; Spacer(minLength: 8)
                if let balance { Text(balance).font(.title3.weight(.semibold).monospacedDigit()) }; actions()
            }; content()
        }.frame(maxWidth: .infinity, alignment: .leading)
    }
}

/// Clean horizontal typographic hairline strip for summary KPIs.
struct MetricStripItem: Identifiable {
    let id, label, value, detail: String
    init(_ label: String, value: String, detail: String) { self.id = label; self.label = label; self.value = value; self.detail = detail }
}

struct MetricHairlineStrip: View {
    let items: [MetricStripItem]
    private func cell(_ item: MetricStripItem, leadingPad: CGFloat) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(item.label).font(.caption).foregroundStyle(.secondary).lineLimit(1)
            Text(item.value).font(.title3.weight(.semibold).monospacedDigit()).lineLimit(1).minimumScaleFactor(0.75)
            Text(item.detail).font(.caption2).foregroundStyle(.secondary).lineLimit(2)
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
                LazyVGrid(columns: [GridItem(.flexible(), spacing: 10, alignment: .top), GridItem(.flexible(), spacing: 10, alignment: .top)], alignment: .leading, spacing: 6) {
                    ForEach(items) { item in cell(item, leadingPad: 0) }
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
    let title: String; @Binding var isExpanded: Bool; var secondaryTitle = false; @ViewBuilder var trailing: () -> Trailing
    @Environment(\.accessibilityReduceMotion) private var reduceMotion; @ScaledMetric(relativeTo: .caption) private var chevronWidth: CGFloat = 12
    var body: some View {
        Button { withAnimation(reduceMotion ? nil : Motion.settle) { isExpanded.toggle() } } label: {
            HStack(spacing: 6) {
                Image(systemName: "chevron.right").font(.caption.weight(.semibold)).foregroundStyle(.secondary).rotationEffect(.degrees(isExpanded ? 90 : 0)).frame(width: chevronWidth).accessibilityHidden(true)
                Text(title).font(secondaryTitle ? .callout : .body).foregroundStyle(secondaryTitle ? .secondary : .primary); Spacer(minLength: 0); trailing()
            }.frame(maxWidth: .infinity, alignment: .leading).contentShape(.rect)
        }.buttonStyle(.tactile(cornerRadius: 6, pressScale: 0.99, hoverOpacity: 0.08, outset: 4)).accessibilityValue(isExpanded ? "Expanded" : "Collapsed")
    }
}

extension DisclosureHeader where Trailing == EmptyView {
    init(_ title: String, isExpanded: Binding<Bool>, secondaryTitle: Bool = false) { self.init(title: title, isExpanded: isExpanded, secondaryTitle: secondaryTitle) { EmptyView() } }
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
        HStack(alignment: title == nil ? .center : .top, spacing: 8) {
            Image(systemName: symbol).foregroundStyle(tint).accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                if let title { Text(title).font(.callout.weight(.medium)) }
                Text(detail).font(.caption).foregroundStyle(title == nil ? .primary : .secondary).fixedSize(horizontal: false, vertical: true)
            }; Spacer(minLength: 4); trailing()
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
    let label: String; let value: String; var copyTitle = "Copy"; var maxWidth: CGFloat? = 230; var pill: (String, Tone)? = nil; var buttonSide: CGFloat = 26
    var body: some View {
        LabeledContent(label) {
            HStack(spacing: 4) {
                if let pill { StatusPill(pill.0, pill.1).fixedSize() }
                Text(value).font(.caption.monospaced()).textSelection(.enabled).lineLimit(1).truncationMode(.middle).frame(maxWidth: maxWidth, alignment: .trailing).help(value)
                CopyButton(copyTitle, side: buttonSide, text: value).overhanging()
            }
        }
    }
}
