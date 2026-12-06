import AppKit
import SwiftUI

/// A text box on NSTextView for editable inputs (Compose and open Rewritten cards),
/// paired with a lightweight SwiftUI text renderer for read-only message cards so
/// long conversations virtualize at 120fps without spawning dozens of AppKit
/// `NSScrollView` + `NSTextView` + `NSLayoutManager` instances.
struct TextBox: View {
    /// How a marked word looks. Each has a line of its own shape besides its
    /// colour, so the marks never rest on colour alone.
    enum Mark: Equatable, Hashable {
        /// Lightly tinted red, with a dotted underline: quiet enough that an
        /// original whose words were nearly all taken out still reads easily.
        case removed
        /// Tinted green, with a solid underline.
        case added

        var tint: NSColor {
            switch self {
            case .removed: .systemRed
            case .added: .systemGreen
            }
        }

        var attributes: [NSAttributedString.Key: Any] {
            switch self {
            case .removed:
                [.backgroundColor: tint.withAlphaComponent(0.12),
                 .underlineStyle: NSUnderlineStyle([.single, .patternDot]).rawValue, .underlineColor: tint]
            case .added:
                [.backgroundColor: tint.withAlphaComponent(0.2), .underlineStyle: NSUnderlineStyle.single.rawValue,
                 .underlineColor: tint]
            }
        }
    }

    @Binding var text: String
    let label: String
    var editable = true
    var marks: [NSRange] = []
    var mark = Mark.added
    var maxHeight: CGFloat = 320
    /// Takes the keyboard when it first appears.
    var autofocus = false
    /// Whenever this value changes, takes the keyboard again (for example,
    /// switching conversations or pressing Command-N).
    var focusTrigger: AnyHashable? = nil
    /// When set, Return calls it and Shift-Return starts a new line.
    var submit: (() -> Void)?
    /// Optional handler for files dropped directly onto the text view (used in
    /// Local Mode so dragging a file onto the message field attaches it cleanly
    /// instead of inserting a file path).
    var onDropFiles: (([URL]) -> Void)? = nil

    var body: some View {
        if editable {
            EditableTextBox(
                text: $text,
                label: label,
                marks: marks,
                mark: mark,
                maxHeight: maxHeight,
                autofocus: autofocus,
                focusTrigger: focusTrigger,
                submit: submit,
                onDropFiles: onDropFiles
            )
        } else {
            ReadOnlyTextBox(
                text: text,
                label: label,
                marks: marks,
                mark: mark,
                maxHeight: maxHeight
            )
        }
    }
}

/// Fast SwiftUI read-only message renderer preserving exact WordDiff highlight
/// and underline styling with zero `NSTextView` / `NSLayoutManager` overhead.
private struct ReadOnlyTextBox: View {
    let text: String
    let label: String
    let marks: [NSRange]
    let mark: TextBox.Mark
    let maxHeight: CGFloat

    @MainActor
    private enum AttributedCache {
        private struct Key: Hashable {
            let text: String
            let mark: TextBox.Mark
            let ranges: [Int]
        }

        private static var store: [Key: AttributedString] = [:]

        static func attributed(text: String, marks: [NSRange], mark: TextBox.Mark) -> AttributedString {
            var rangeInts: [Int] = []
            rangeInts.reserveCapacity(marks.count * 2)
            for r in marks {
                rangeInts.append(r.location)
                rangeInts.append(r.length)
            }
            let key = Key(text: text, mark: mark, ranges: rangeInts)
            if let hit = store[key] {
                return hit
            }
            let ns = NSMutableAttributedString(
                string: text,
                attributes: [
                    .font: NSFont.systemFont(ofSize: 13),
                    .foregroundColor: NSColor.textColor,
                ]
            )
            let length = ns.length
            let attrs = mark.attributes
            for range in marks where range.location >= 0 && NSMaxRange(range) <= length {
                ns.addAttributes(attrs, range: range)
            }
            let built = AttributedString(ns)
            if store.count >= 256 {
                store.removeAll(keepingCapacity: true)
            }
            store[key] = built
            return built
        }
    }

    var body: some View {
        Group {
            if text.count > 1200 {
                ScrollView {
                    renderedText
                }
                .frame(maxHeight: maxHeight)
            } else {
                renderedText
            }
        }
        .accessibilityLabel(label)
    }

    @ViewBuilder
    private var renderedText: some View {
        Group {
            if marks.isEmpty {
                Text(text)
                    .font(.system(size: 13))
                    .foregroundStyle(.primary)
            } else {
                Text(AttributedCache.attributed(text: text, marks: marks, mark: mark))
            }
        }
        .fixedSize(horizontal: false, vertical: true)
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, 7)
        .padding(.vertical, 6)
        .textSelection(.enabled)
    }
}

/// Editable `NSTextView` backing `TextBox` with cached `sizeThatFits` height and
/// change-guarded attribute styling so layout passes never reallocate `NSLayoutManager`.
private struct EditableTextBox: NSViewRepresentable {
    @Binding var text: String
    let label: String
    var marks: [NSRange]
    var mark: TextBox.Mark
    var maxHeight: CGFloat
    var autofocus: Bool
    var focusTrigger: AnyHashable?
    var submit: (() -> Void)?
    var onDropFiles: (([URL]) -> Void)?

    private static let font = NSFont.systemFont(ofSize: 13)
    private static let inset = NSSize(width: 2, height: 6)

    func makeCoordinator() -> Coordinator {
        Coordinator(self)
    }

    func makeNSView(context: Context) -> PassingScrollView {
        let textView = DroppingTextView(usingTextLayoutManager: false)
        textView.delegate = context.coordinator
        textView.onDropFiles = onDropFiles
        textView.isRichText = false
        textView.allowsUndo = true
        textView.isAutomaticQuoteSubstitutionEnabled = false
        textView.isAutomaticDashSubstitutionEnabled = false
        textView.isAutomaticTextReplacementEnabled = false
        textView.isAutomaticSpellingCorrectionEnabled = false
        textView.isContinuousSpellCheckingEnabled = false
        textView.isAutomaticLinkDetectionEnabled = false
        textView.isAutomaticDataDetectionEnabled = false
        textView.drawsBackground = false
        textView.font = Self.font
        textView.textContainerInset = Self.inset
        textView.isVerticallyResizable = true
        textView.isHorizontallyResizable = false
        textView.autoresizingMask = [.width]
        textView.textContainer?.widthTracksTextView = true
        textView.maxSize = NSSize(width: CGFloat.greatestFiniteMagnitude, height: .greatestFiniteMagnitude)

        let scrollView = PassingScrollView()
        scrollView.documentView = textView
        scrollView.hasVerticalScroller = true
        scrollView.autohidesScrollers = true
        scrollView.drawsBackground = false
        scrollView.automaticallyAdjustsContentInsets = false
        if #available(macOS 27.0, *) {
            scrollView.isTouchScrollingEnabled = true
        }
        if autofocus {
            DispatchQueue.main.async { textView.window?.makeFirstResponder(textView) }
        }
        context.coordinator.lastFocusTrigger = focusTrigger
        return scrollView
    }

    func updateNSView(_ scrollView: PassingScrollView, context: Context) {
        let coordinator = context.coordinator
        coordinator.box = self
        let textView = scrollView.textView
        if let dropping = textView as? DroppingTextView {
            dropping.onDropFiles = onDropFiles
        }
        if focusTrigger != coordinator.lastFocusTrigger {
            coordinator.lastFocusTrigger = focusTrigger
            if autofocus, context.environment.isEnabled {
                DispatchQueue.main.async {
                    if textView.window?.isKeyWindow == true, textView.window?.firstResponder !== textView {
                        textView.window?.makeFirstResponder(textView)
                    }
                }
            }
        }
        let shouldBeEditable = context.environment.isEnabled
        if textView.isEditable != shouldBeEditable {
            textView.isEditable = shouldBeEditable
        }
        if textView.accessibilityLabel() != label {
            textView.setAccessibilityLabel(label)
        }
        let textChanged = textView.string != text
        if textChanged {
            textView.string = text
        }
        // Marks wait while a character is being composed.
        guard !textView.hasMarkedText(), let storage = textView.textStorage else { return }
        if !textChanged, coordinator.lastStyledText == text, coordinator.lastMarks == marks, coordinator.lastMark == mark {
            return
        }
        let plain: [NSAttributedString.Key: Any] = [.font: Self.font, .foregroundColor: NSColor.textColor]
        storage.beginEditing()
        storage.setAttributes(plain, range: NSRange(location: 0, length: storage.length))
        for range in marks where NSMaxRange(range) <= storage.length {
            storage.addAttributes(mark.attributes, range: range)
        }
        storage.endEditing()
        textView.typingAttributes = plain
        coordinator.lastStyledText = text
        coordinator.lastMarks = marks
        coordinator.lastMark = mark
        coordinator.invalidateMeasureCache()
    }

    /// As wide as offered, as tall as the text laid out at that width. Uses a
    /// persistent scratch layout engine and caches the last height per width so
    /// repeated SwiftUI layout proposals cost ~0.001 ms instead of reallocating
    /// `NSLayoutManager` + `NSTextStorage` on every pass.
    func sizeThatFits(_ proposal: ProposedViewSize, nsView scrollView: PassingScrollView, context: Context) -> CGSize? {
        guard let width = proposal.width, width.isFinite else { return nil }
        let coordinator = context.coordinator
        let roundedWidth = width.rounded(.toNearestOrAwayFromZero)
        if let cached = coordinator.cachedHeight(for: text, width: roundedWidth, maxHeight: maxHeight) {
            return CGSize(width: width, height: cached)
        }
        let measured = coordinator.measureHeight(
            text: text,
            width: max(width - 2 * Self.inset.width, 1),
            insetHeight: 2 * Self.inset.height,
            maxHeight: maxHeight,
            font: Self.font
        )
        coordinator.storeCachedHeight(measured, for: text, width: roundedWidth, maxHeight: maxHeight)
        return CGSize(width: width, height: measured)
    }

    @MainActor
    final class Coordinator: NSObject, NSTextViewDelegate {
        var box: EditableTextBox
        var lastFocusTrigger: AnyHashable?
        var lastStyledText: String?
        var lastMarks: [NSRange] = []
        var lastMark: TextBox.Mark = .added

        private lazy var measureStorage = NSTextStorage()
        private lazy var measureLayout: NSLayoutManager = {
            let layout = NSLayoutManager()
            layout.addTextContainer(measureContainer)
            measureStorage.addLayoutManager(layout)
            return layout
        }()
        private lazy var measureContainer = NSTextContainer(size: .zero)
        private var cachedKey: (text: String, width: CGFloat, maxHeight: CGFloat)?
        private var cachedValue: CGFloat?

        init(_ box: EditableTextBox) {
            self.box = box
        }

        func invalidateMeasureCache() {
            cachedKey = nil
            cachedValue = nil
        }

        func cachedHeight(for text: String, width: CGFloat, maxHeight: CGFloat) -> CGFloat? {
            guard let key = cachedKey, let value = cachedValue,
                  key.width == width, key.maxHeight == maxHeight, key.text == text else {
                return nil
            }
            return value
        }

        func storeCachedHeight(_ height: CGFloat, for text: String, width: CGFloat, maxHeight: CGFloat) {
            cachedKey = (text, width, maxHeight)
            cachedValue = height
        }

        func measureHeight(text: String, width: CGFloat, insetHeight: CGFloat, maxHeight: CGFloat, font: NSFont) -> CGFloat {
            let layout = measureLayout
            if text.isEmpty {
                let single = layout.defaultLineHeight(for: font)
                return min(ceil(single) + insetHeight, maxHeight)
            }
            measureContainer.containerSize = NSSize(width: width, height: .greatestFiniteMagnitude)
            measureStorage.setAttributedString(NSAttributedString(string: text, attributes: [.font: font]))
            layout.ensureLayout(for: measureContainer)
            let lines = max(layout.usedRect(for: measureContainer).height, layout.defaultLineHeight(for: font))
            return min(ceil(lines) + insetHeight, maxHeight)
        }

        func textDidChange(_ notification: Notification) {
            guard let textView = notification.object as? NSTextView else { return }
            invalidateMeasureCache()
            box.text = textView.string
        }

        func textView(_ textView: NSTextView, doCommandBy selector: Selector) -> Bool {
            switch selector {
            case #selector(NSResponder.insertNewline(_:)):
                guard let submit = box.submit else { return false }
                if NSApp.currentEvent?.modifierFlags.contains(.shift) == true {
                    textView.insertNewlineIgnoringFieldEditor(nil)
                } else {
                    // Defer out of AppKit's synchronous key-event handling so
                    // SwiftUI never tears down sibling NSViewRepresentables
                    // mid-doCommandBy.
                    DispatchQueue.main.async { submit() }
                }
                return true
            case #selector(NSResponder.insertTab(_:)):
                textView.window?.selectNextKeyView(nil)
                return true
            case #selector(NSResponder.insertBacktab(_:)):
                textView.window?.selectPreviousKeyView(nil)
                return true
            default:
                return false
            }
        }
    }
}

/// `NSTextView` subclass that intercepts Finder file drops when `onDropFiles`
/// is configured, forwarding the dropped file URLs to the caller instead of
/// letting AppKit paste raw file paths into the text buffer.
private final class DroppingTextView: NSTextView {
    var onDropFiles: (([URL]) -> Void)?

    override func draggingEntered(_ sender: any NSDraggingInfo) -> NSDragOperation {
        if onDropFiles != nil, !droppedFileURLs(from: sender).isEmpty {
            return .copy
        }
        return super.draggingEntered(sender)
    }

    override func prepareForDragOperation(_ sender: any NSDraggingInfo) -> Bool {
        if onDropFiles != nil, !droppedFileURLs(from: sender).isEmpty {
            return true
        }
        return super.prepareForDragOperation(sender)
    }

    override func performDragOperation(_ sender: any NSDraggingInfo) -> Bool {
        if let onDropFiles {
            let urls = droppedFileURLs(from: sender)
            if !urls.isEmpty {
                onDropFiles(urls)
                return true
            }
        }
        return super.performDragOperation(sender)
    }

    private func droppedFileURLs(from info: any NSDraggingInfo) -> [URL] {
        guard let objects = info.draggingPasteboard.readObjects(
            forClasses: [NSURL.self],
            options: [.urlReadingFileURLsOnly: true]
        ) as? [URL] else { return [] }
        return objects
    }
}

/// Scrolls only when its text is taller than it; otherwise the scroll goes
/// to what holds it, so a short box never stops the page scrolling.
final class PassingScrollView: NSScrollView {
    var textView: NSTextView {
        // TextBox makes this scroll view with an NSTextView as its document, and never replaces it.
        documentView as! NSTextView
    }

    override func scrollWheel(with event: NSEvent) {
        if textView.frame.height > contentView.bounds.height + 1 {
            super.scrollWheel(with: event)
        } else {
            nextResponder?.scrollWheel(with: event)
        }
    }
}
