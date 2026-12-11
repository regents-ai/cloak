import AppKit
import SwiftUI

/// NSTextView-backed input for editable fields paired with a lightweight
/// SwiftUI text renderer for read-only message cards.
struct TextBox: View {
    enum Mark: Equatable, Hashable {
        case removed, added
        var tint: NSColor { self == .removed ? .systemRed : .systemGreen }
        var attributes: [NSAttributedString.Key: Any] {
            switch self {
            case .removed: [.backgroundColor: tint.withAlphaComponent(0.12), .underlineStyle: NSUnderlineStyle([.single, .patternDot]).rawValue, .underlineColor: tint]
            case .added: [.backgroundColor: tint.withAlphaComponent(0.2), .underlineStyle: NSUnderlineStyle.single.rawValue, .underlineColor: tint]
            }
        }
    }

    @Binding var text: String
    let label: String
    var editable = true; var marks: [NSRange] = []; var mark = Mark.added; var maxHeight: CGFloat = 320
    var autofocus = false; var focusTrigger: AnyHashable? = nil; var submit: (() -> Void)?; var onDropFiles: (([URL]) -> Void)? = nil

    var body: some View {
        if editable {
            EditableTextBox(text: $text, label: label, marks: marks, mark: mark, maxHeight: maxHeight, autofocus: autofocus, focusTrigger: focusTrigger, submit: submit, onDropFiles: onDropFiles)
        } else {
            ReadOnlyTextBox(text: text, label: label, marks: marks, mark: mark, maxHeight: maxHeight)
        }
    }
}

private struct ReadOnlyTextBox: View {
    let text: String; let label: String; let marks: [NSRange]; let mark: TextBox.Mark; let maxHeight: CGFloat
    @State private var expanded = false
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize

    @MainActor
    private enum AttributedCache {
        private struct Key: Hashable { let text: String; let mark: TextBox.Mark; let ranges: [Int]; let fontSizeTenths: Int }
        private static var store: [Key: AttributedString] = [:]
        static func attributed(text: String, marks: [NSRange], mark: TextBox.Mark, font: NSFont) -> AttributedString {
            var rangeInts: [Int] = []; rangeInts.reserveCapacity(marks.count * 2)
            for r in marks { rangeInts.append(r.location); rangeInts.append(r.length) }
            let key = Key(text: text, mark: mark, ranges: rangeInts, fontSizeTenths: Int((font.pointSize * 10).rounded()))
            if let hit = store[key] { return hit }
            let ns = NSMutableAttributedString(string: text, attributes: [.font: font, .foregroundColor: NSColor.textColor])
            let attrs = mark.attributes
            for range in marks where range.location >= 0 && NSMaxRange(range) <= ns.length { ns.addAttributes(attrs, range: range) }
            let built = AttributedString(ns)
            if store.count >= 256 { store.removeAll(keepingCapacity: true) }
            store[key] = built; return built
        }
    }

    private var isLong: Bool {
        if text.count > 1200 { return true }
        var lines = 1
        for ch in text where ch == "\n" { lines += 1; if lines > 12 { return true } }
        return false
    }

    var body: some View {
        let _ = dynamicTypeSize
        VStack(alignment: .leading, spacing: 6) {
            Group {
                if text.isEmpty {
                    Text("(Empty message)").font(.callout).italic().foregroundStyle(.secondary)
                } else if marks.isEmpty {
                    Text(text).font(.callout).foregroundStyle(.primary)
                } else {
                    Text(AttributedCache.attributed(text: text, marks: marks, mark: mark, font: NSFont.preferredFont(forTextStyle: .callout)))
                }
            }
            .lineLimit(isLong && !expanded ? 12 : nil)
            .fixedSize(horizontal: false, vertical: true)
            .frame(maxWidth: .infinity, alignment: .leading)
            .textSelection(.enabled)
            if isLong {
                Button(expanded ? "Show less" : "Show full message") { expanded.toggle() }
                    .buttonStyle(.link).font(.caption).fixedSize()
            }
        }
        .padding(.horizontal, 7).padding(.vertical, 6)
        .accessibilityLabel(label)
    }
}

private struct EditableTextBox: NSViewRepresentable {
    @Binding var text: String
    let label: String
    var marks: [NSRange]; var mark: TextBox.Mark; var maxHeight: CGFloat; var autofocus: Bool
    var focusTrigger: AnyHashable?; var submit: (() -> Void)?; var onDropFiles: (([URL]) -> Void)?
    private static let font = NSFont.systemFont(ofSize: 13)
    private static let inset = NSSize(width: 2, height: 6)

    func makeCoordinator() -> Coordinator { Coordinator(self) }

    func makeNSView(context: Context) -> PassingScrollView {
        let textView = DroppingTextView(usingTextLayoutManager: false)
        textView.delegate = context.coordinator; textView.onDropFiles = onDropFiles
        textView.isRichText = false; textView.allowsUndo = true
        textView.isAutomaticQuoteSubstitutionEnabled = false; textView.isAutomaticDashSubstitutionEnabled = false
        textView.isAutomaticTextReplacementEnabled = false; textView.isAutomaticSpellingCorrectionEnabled = false
        textView.isContinuousSpellCheckingEnabled = false; textView.isAutomaticLinkDetectionEnabled = false
        textView.isAutomaticDataDetectionEnabled = false; textView.drawsBackground = false
        textView.font = Self.font; textView.textContainerInset = Self.inset
        textView.isVerticallyResizable = true; textView.isHorizontallyResizable = false
        textView.autoresizingMask = [.width]; textView.textContainer?.widthTracksTextView = true
        textView.maxSize = NSSize(width: CGFloat.greatestFiniteMagnitude, height: .greatestFiniteMagnitude)
        let scrollView = PassingScrollView()
        scrollView.documentView = textView; scrollView.hasVerticalScroller = true; scrollView.autohidesScrollers = true
        scrollView.drawsBackground = false; scrollView.automaticallyAdjustsContentInsets = false
        if #available(macOS 27.0, *) { scrollView.isTouchScrollingEnabled = true }
        if autofocus { DispatchQueue.main.async { textView.window?.makeFirstResponder(textView) } }
        context.coordinator.lastFocusTrigger = focusTrigger
        return scrollView
    }

    func updateNSView(_ scrollView: PassingScrollView, context: Context) {
        let coordinator = context.coordinator; coordinator.box = self
        let textView = scrollView.textView
        (textView as? DroppingTextView)?.onDropFiles = onDropFiles
        if focusTrigger != coordinator.lastFocusTrigger {
            coordinator.lastFocusTrigger = focusTrigger
            if autofocus, context.environment.isEnabled {
                DispatchQueue.main.async {
                    if textView.window?.isKeyWindow == true, textView.window?.firstResponder !== textView { textView.window?.makeFirstResponder(textView) }
                }
            }
        }
        let shouldBeEditable = context.environment.isEnabled
        if textView.isEditable != shouldBeEditable { textView.isEditable = shouldBeEditable }
        if textView.accessibilityLabel() != label { textView.setAccessibilityLabel(label) }
        let textChanged = textView.string != text
        if textChanged { textView.string = text }
        guard !textView.hasMarkedText(), let storage = textView.textStorage else { return }
        if !textChanged, coordinator.lastStyledText == text, coordinator.lastMarks == marks, coordinator.lastMark == mark { return }
        let plain: [NSAttributedString.Key: Any] = [.font: Self.font, .foregroundColor: NSColor.textColor]
        storage.beginEditing()
        storage.setAttributes(plain, range: NSRange(location: 0, length: storage.length))
        for range in marks where NSMaxRange(range) <= storage.length { storage.addAttributes(mark.attributes, range: range) }
        storage.endEditing(); textView.typingAttributes = plain
        coordinator.lastStyledText = text; coordinator.lastMarks = marks; coordinator.lastMark = mark
        coordinator.invalidateMeasureCache()
    }

    func sizeThatFits(_ proposal: ProposedViewSize, nsView scrollView: PassingScrollView, context: Context) -> CGSize? {
        guard let width = proposal.width, width.isFinite else { return nil }
        let coordinator = context.coordinator, roundedWidth = width.rounded(.toNearestOrAwayFromZero)
        if let cached = coordinator.cachedHeight(for: text, width: roundedWidth, maxHeight: maxHeight) { return CGSize(width: width, height: cached) }
        let measured = coordinator.measureHeight(text: text, width: max(width - 2 * Self.inset.width, 1), insetHeight: 2 * Self.inset.height, maxHeight: maxHeight, font: Self.font)
        coordinator.storeCachedHeight(measured, for: text, width: roundedWidth, maxHeight: maxHeight)
        return CGSize(width: width, height: measured)
    }

    @MainActor
    final class Coordinator: NSObject, NSTextViewDelegate {
        var box: EditableTextBox; var lastFocusTrigger: AnyHashable?; var lastStyledText: String?
        var lastMarks: [NSRange] = []; var lastMark: TextBox.Mark = .added
        private lazy var measureStorage = NSTextStorage()
        private lazy var measureContainer = NSTextContainer(size: .zero)
        private lazy var measureLayout: NSLayoutManager = {
            let layout = NSLayoutManager(); layout.addTextContainer(measureContainer); measureStorage.addLayoutManager(layout); return layout
        }()
        private var cachedKey: (text: String, width: CGFloat, maxHeight: CGFloat)?; private var cachedValue: CGFloat?

        init(_ box: EditableTextBox) { self.box = box }
        func invalidateMeasureCache() { cachedKey = nil; cachedValue = nil }
        func cachedHeight(for text: String, width: CGFloat, maxHeight: CGFloat) -> CGFloat? {
            guard let key = cachedKey, let value = cachedValue, key.width == width, key.maxHeight == maxHeight, key.text == text else { return nil }
            return value
        }
        func storeCachedHeight(_ height: CGFloat, for text: String, width: CGFloat, maxHeight: CGFloat) { cachedKey = (text, width, maxHeight); cachedValue = height }
        func measureHeight(text: String, width: CGFloat, insetHeight: CGFloat, maxHeight: CGFloat, font: NSFont) -> CGFloat {
            let layout = measureLayout
            if text.isEmpty { return min(ceil(layout.defaultLineHeight(for: font)) + insetHeight, maxHeight) }
            measureContainer.containerSize = NSSize(width: width, height: .greatestFiniteMagnitude)
            measureStorage.setAttributedString(NSAttributedString(string: text, attributes: [.font: font]))
            layout.ensureLayout(for: measureContainer)
            return min(ceil(max(layout.usedRect(for: measureContainer).height, layout.defaultLineHeight(for: font))) + insetHeight, maxHeight)
        }
        func textDidChange(_ notification: Notification) {
            guard let textView = notification.object as? NSTextView else { return }
            invalidateMeasureCache(); box.text = textView.string
        }
        func textView(_ textView: NSTextView, doCommandBy selector: Selector) -> Bool {
            switch selector {
            case #selector(NSResponder.insertNewline(_:)):
                guard let submit = box.submit else { return false }
                if NSApp.currentEvent?.modifierFlags.contains(.shift) == true { textView.insertNewlineIgnoringFieldEditor(nil) }
                else { DispatchQueue.main.async { submit() } }
                return true
            case #selector(NSResponder.insertTab(_:)): textView.window?.selectNextKeyView(nil); return true
            case #selector(NSResponder.insertBacktab(_:)): textView.window?.selectPreviousKeyView(nil); return true
            default: return false
            }
        }
    }
}

private final class DroppingTextView: NSTextView {
    var onDropFiles: (([URL]) -> Void)?
    override func draggingEntered(_ sender: any NSDraggingInfo) -> NSDragOperation {
        onDropFiles != nil && !droppedFileURLs(from: sender).isEmpty ? .copy : super.draggingEntered(sender)
    }
    override func prepareForDragOperation(_ sender: any NSDraggingInfo) -> Bool {
        onDropFiles != nil && !droppedFileURLs(from: sender).isEmpty ? true : super.prepareForDragOperation(sender)
    }
    override func performDragOperation(_ sender: any NSDraggingInfo) -> Bool {
        if let onDropFiles { let urls = droppedFileURLs(from: sender); if !urls.isEmpty { onDropFiles(urls); return true } }
        return super.performDragOperation(sender)
    }
    private func droppedFileURLs(from info: any NSDraggingInfo) -> [URL] {
        (info.draggingPasteboard.readObjects(forClasses: [NSURL.self], options: [.urlReadingFileURLsOnly: true]) as? [URL]) ?? []
    }
}

/// Scrolls only when its text is taller than it; otherwise passes scroll to parent.
final class PassingScrollView: NSScrollView {
    var textView: NSTextView { documentView as! NSTextView }
    override func scrollWheel(with event: NSEvent) {
        if textView.frame.height > contentView.bounds.height + 1 { super.scrollWheel(with: event) }
        else { nextResponder?.scrollWheel(with: event) }
    }
}
