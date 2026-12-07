import AppKit
import SwiftUI

/// Cloak's custom padded tooltip panel and `.tip(_:)` modifier.
private struct Tip: ViewModifier {
    let words: String
    @State private var id = UUID()

    func body(content: Content) -> some View {
        Group {
            if words.isEmpty { content } else { content.accessibilityHint(words) }
        }
        .onHover { inside in
            if inside, NSApp.isActive { TipPanel.shared.rest(id, words) }
            else { TipPanel.shared.leave(id) }
        }
        .onChange(of: words) { TipPanel.shared.reword(id, words) }
        .onDisappear { TipPanel.shared.leave(id) }
    }
}

extension View {
    func tip(_ words: String) -> some View { modifier(Tip(words: words)) }
}

@MainActor
final class TipArea: NSObject {
    var words = ""
    private let id = UUID()

    init(on view: NSView) {
        super.init()
        view.addTrackingArea(NSTrackingArea(rect: .zero, options: [.mouseEnteredAndExited, .activeAlways, .inVisibleRect], owner: self))
    }

    @objc func mouseEntered(with event: NSEvent) { TipPanel.shared.rest(id, words) }
    @objc func mouseExited(with event: NSEvent) { TipPanel.shared.leave(id) }
}

@MainActor
final class TipPanel {
    static let shared = TipPanel()

    private enum Stage {
        case away, resting(UUID, Task<Void, Never>), showing(UUID)
        var owner: UUID? {
            switch self { case .away: nil; case .resting(let id, _), .showing(let id): id }
        }
    }

    private var stage = Stage.away
    private var went: ContinuousClock.Instant?
    private let panel = NSPanel(contentRect: .zero, styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: true)
    private let box = TipBox(frame: .zero)

    private init() {
        panel.contentView = box
        panel.isOpaque = false
        panel.backgroundColor = .clear
        panel.hasShadow = true
        panel.ignoresMouseEvents = true
        panel.hidesOnDeactivate = false
        panel.level = NSWindow.Level(rawValue: Int(CGWindowLevelForKey(.helpWindow)))
        panel.collectionBehavior = [.transient, .ignoresCycle, .fullScreenAuxiliary]
        panel.animationBehavior = .none

        _ = NSEvent.addLocalMonitorForEvents(matching: [.leftMouseDown, .rightMouseDown, .otherMouseDown, .keyDown, .scrollWheel]) { [weak self] event in
            MainActor.assumeIsolated { self?.hide() }
            return event
        }
        for name in [NSApplication.didResignActiveNotification, NSMenu.didEndTrackingNotification] {
            _ = NotificationCenter.default.addObserver(forName: name, object: nil, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated { self?.hide() }
            }
        }
    }

    func rest(_ id: UUID, _ words: String) {
        hide()
        guard !words.isEmpty else { return }
        let quick = went.map { .now - $0 < .milliseconds(500) } == true
        stage = .resting(id, Task {
            if !quick { guard (try? await Task.sleep(for: .milliseconds(880))) != nil else { return } }
            var place: NSPoint
            repeat {
                place = NSEvent.mouseLocation
                guard (try? await Task.sleep(for: .milliseconds(120))) != nil else { return }
            } while NSEvent.mouseLocation != place
            show(id, words)
        })
    }

    func reword(_ id: UUID, _ words: String) {
        guard case .showing(id) = stage else { return }
        if words.isEmpty { hide() } else { show(id, words) }
    }

    func leave(_ id: UUID) { if stage.owner == id { hide() } }

    private func show(_ id: UUID, _ words: String) {
        stage = .showing(id)
        box.words = words
        panel.setFrame(Self.frame(for: TipBox.size(for: words), at: NSEvent.mouseLocation), display: true)
        panel.invalidateShadow()
        panel.orderFrontRegardless()
    }

    private func hide() {
        switch stage {
        case .away: return
        case .resting(_, let wait): wait.cancel()
        case .showing: panel.orderOut(nil); went = .now
        }
        stage = .away
    }

    static func frame(for size: NSSize, at pointer: NSPoint) -> NSRect {
        var origin = NSPoint(x: pointer.x, y: pointer.y - 22 - size.height)
        guard let screen = NSScreen.screens.first(where: { $0.frame.contains(pointer) })?.visibleFrame else {
            return NSRect(origin: origin, size: size)
        }
        if origin.y < screen.minY + 4 { origin.y = pointer.y + 10 }
        origin.x = max(screen.minX + 4, min(origin.x, screen.maxX - 4 - size.width))
        return NSRect(origin: origin, size: size)
    }
}

final class TipBox: NSView {
    private static let room = NSSize(width: 10, height: 7)
    private static let widest: CGFloat = 260
    private static let options: NSString.DrawingOptions = [.usesLineFragmentOrigin, .usesFontLeading]

    var words = "" { didSet { needsDisplay = true } }

    private static func text(_ words: String) -> NSAttributedString {
        NSAttributedString(string: words, attributes: [.font: NSFont.toolTipsFont(ofSize: 0), .foregroundColor: NSColor.labelColor])
    }

    static func size(for words: String) -> NSSize {
        let size = text(words).boundingRect(with: NSSize(width: widest, height: .greatestFiniteMagnitude), options: options).size
        return NSSize(width: ceil(size.width) + 2 * room.width, height: ceil(size.height) + 2 * room.height)
    }

    override var isFlipped: Bool { true }

    override func draw(_ dirtyRect: NSRect) {
        let edge = NSBezierPath(roundedRect: bounds.insetBy(dx: 0.5, dy: 0.5), xRadius: 7, yRadius: 7)
        NSColor.windowBackgroundColor.setFill(); edge.fill()
        NSColor.separatorColor.setStroke(); edge.stroke()
        Self.text(words).draw(with: bounds.insetBy(dx: Self.room.width, dy: Self.room.height), options: Self.options)
    }

    override func isAccessibilityElement() -> Bool { false }
}
