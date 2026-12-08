import AppKit
import CloakControl
import SwiftUI

/// Lazy window wrapper that manages Dock visibility for a menu-bar app,
/// enforces hard minimum window sizes so sidebars never squish off-screen,
/// and releases closed SwiftUI hosting trees after 30s idle.
@MainActor
final class AppWindow: NSObject, NSWindowDelegate {
    private let make: () -> NSWindow
    private var window: NSWindow?
    private var releaseTask: Task<Void, Never>?
    private let releaseAfter: Duration = .seconds(30)
    var onBecomeKey: (() -> Void)?
    var onWillClose: (() -> Void)?

    init(_ make: @escaping () -> NSWindow) { self.make = make }

    var isVisible: Bool { window?.isVisible == true }
    var isVisibleAndKey: Bool { NSApp.isActive && window?.isVisible == true && window?.isKeyWindow == true }

    func close() { window?.close() }

    private static func enforcedMinSize(for window: NSWindow) -> NSSize {
        let minFrameForContent = window.frameRect(forContentRect: NSRect(origin: .zero, size: window.contentMinSize)).size
        return NSSize(
            width: max(window.minSize.width, minFrameForContent.width),
            height: max(window.minSize.height, minFrameForContent.height)
        )
    }

    func show() {
        releaseTask?.cancel(); releaseTask = nil
        let isFirst = self.window == nil
        let window = self.window ?? make()
        Speed.untilDrawn("\(isFirst ? "first open" : "reopen") of \(window.title)")
        if self.window == nil {
            window.isReleasedWhenClosed = false
            window.delegate = self
            let minSize = Self.enforcedMinSize(for: window)
            if minSize.width > 0 || minSize.height > 0 { window.minSize = minSize }
            let autosave = window.frameAutosaveName
            if autosave.isEmpty || !window.setFrameUsingName(autosave) {
                var f = window.frame
                let clamped = CloakWindowMinSize.clamp(width: f.size.width, height: f.size.height, minWidth: minSize.width, minHeight: minSize.height)
                if f.size.width != clamped.width || f.size.height != clamped.height {
                    f.size = NSSize(width: clamped.width, height: clamped.height)
                    window.setFrame(f, display: false)
                }
                window.center()
            } else {
                var f = window.frame
                let clamped = CloakWindowMinSize.clamp(width: f.size.width, height: f.size.height, minWidth: minSize.width, minHeight: minSize.height)
                if f.size.width != clamped.width || f.size.height != clamped.height {
                    f.size = NSSize(width: clamped.width, height: clamped.height)
                    window.setFrame(f, display: false)
                }
            }
            self.window = window
        }
        let wasAccessory = NSApp.activationPolicy() != .regular
        if wasAccessory { NSApp.setActivationPolicy(.regular) }
        if window.isMiniaturized { window.deminiaturize(nil) }
        NSApp.activate(ignoringOtherApps: true)
        window.makeKeyAndOrderFront(nil)
        if wasAccessory {
            DispatchQueue.main.async {
                if !window.isKeyWindow {
                    NSApp.activate(ignoringOtherApps: true)
                    window.makeKeyAndOrderFront(nil)
                }
            }
        }
    }

    func windowWillResize(_ sender: NSWindow, to frameSize: NSSize) -> NSSize {
        let minSize = Self.enforcedMinSize(for: sender)
        let clamped = CloakWindowMinSize.clamp(width: frameSize.width, height: frameSize.height, minWidth: minSize.width, minHeight: minSize.height)
        return NSSize(width: clamped.width, height: clamped.height)
    }

    func windowDidBecomeKey(_ notification: Notification) { onBecomeKey?() }

    func windowWillClose(_ notification: Notification) {
        onWillClose?()
        Self.leaveDock(closing: notification.object as? NSWindow)
        releaseTask?.cancel()
        releaseTask = Task { @MainActor [weak self] in
            guard let self else { return }
            try? await Task.sleep(for: self.releaseAfter)
            guard !Task.isCancelled, self.window?.isVisible != true, self.window?.isMiniaturized != true else { return }
            self.window?.delegate = nil; self.window?.contentViewController = nil; self.window = nil
        }
    }

    static func leaveDock(closing: NSWindow? = nil) {
        guard NSApp.modalWindow == nil else { return }
        let keepsDock = NSApp.windows.contains { window in
            guard window !== closing, !(window is NSPanel) else { return false }
            if window is ClosingWindow { return window.isVisible || window.isMiniaturized }
            return window.isVisible && window.canBecomeMain && !window.title.isEmpty
        }
        if !keepsDock { NSApp.setActivationPolicy(.accessory) }
    }
}

final class ClosingWindow: NSWindow {
    var closesOnEscape = true
    var onKeyEquivalent: ((NSEvent) -> Bool)?

    override func cancelOperation(_ sender: Any?) { if closesOnEscape { close() } }

    override func performKeyEquivalent(with event: NSEvent) -> Bool {
        if let onKeyEquivalent, onKeyEquivalent(event) { return true }
        if event.modifierFlags.intersection(.deviceIndependentFlagsMask) == .command, event.charactersIgnoringModifiers == "w" {
            close(); return true
        }
        return super.performKeyEquivalent(with: event)
    }
}

private struct OnReturn: ViewModifier {
    let action: () -> Void
    @Environment(\.appearsActive) private var inFront
    func body(content: Content) -> some View { content.onChange(of: inFront) { if inFront { action() } } }
}

extension View {
    func onReturn(perform action: @escaping () -> Void) -> some View { modifier(OnReturn(action: action)) }
}
