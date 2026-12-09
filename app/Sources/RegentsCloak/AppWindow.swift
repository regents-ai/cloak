import AppKit
import CloakControl
import SwiftUI

extension Notification.Name {
    static let cloakDismissActiveSheet = Notification.Name("sh.regents.cloak.dismissActiveSheet")
}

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
        let hardFrame = (window as? ClosingWindow)?.enforcedFrameMinSize ?? .zero
        let minFrameForContent = window.frameRect(forContentRect: NSRect(origin: .zero, size: window.contentMinSize)).size
        return NSSize(
            width: max(hardFrame.width, max(window.minSize.width, minFrameForContent.width)),
            height: max(hardFrame.height, max(window.minSize.height, minFrameForContent.height))
        )
    }

    private static func enforceFrameBounds(on window: NSWindow, centerIfUnrestored: Bool = false) {
        let minSize = enforcedMinSize(for: window)
        if (minSize.width > 0 || minSize.height > 0) && window.minSize != minSize { window.minSize = minSize }
        var f = window.frame
        let clamped = CloakWindowMinSize.clamp(width: f.size.width, height: f.size.height, minWidth: minSize.width, minHeight: minSize.height)
        if f.size.width != clamped.width || f.size.height != clamped.height {
            f.size = NSSize(width: clamped.width, height: clamped.height)
            window.setFrame(f, display: false)
        }
        if centerIfUnrestored { window.center() }
    }

    func show() {
        releaseTask?.cancel(); releaseTask = nil
        let isFirst = self.window == nil
        let window = self.window ?? make()
        Speed.untilDrawn("\(isFirst ? "first open" : "reopen") of \(window.title)")
        if self.window == nil {
            window.isReleasedWhenClosed = false
            window.delegate = self
            let autosave = window.frameAutosaveName
            let restored = !autosave.isEmpty && window.setFrameUsingName(autosave)
            Self.enforceFrameBounds(on: window, centerIfUnrestored: !restored)
            self.window = window
        } else {
            Self.enforceFrameBounds(on: window)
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

    func windowDidResize(_ notification: Notification) {
        guard let window = notification.object as? NSWindow else { return }
        Self.enforceFrameBounds(on: window)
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

    @MainActor
    static func closeKeySheetOrWindow() {
        let key = NSApp.keyWindow
        let sheet: NSWindow? = (key?.sheetParent != nil ? key : nil) ?? key?.attachedSheet
        if let sheet {
            NotificationCenter.default.post(name: .cloakDismissActiveSheet, object: nil)
            if let vc = sheet.contentViewController {
                if let presenter = vc.presentingViewController { presenter.dismiss(vc) }
                else { vc.dismiss(nil) }
            }
            if sheet.isVisible {
                NSApp.sendAction(#selector(NSResponder.cancelOperation(_:)), to: sheet.firstResponder ?? sheet, from: nil)
            }
            return
        }
        key?.performClose(nil)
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

    private var minWidthConstraint: NSLayoutConstraint?
    private var minHeightConstraint: NSLayoutConstraint?
    private(set) var enforcedContentMinSize: NSSize = .zero

    /// Hard minimum window frame size immune to `NSHostingController` resetting `minSize` to `(0, 0)` on the runloop.
    var enforcedFrameMinSize: NSSize {
        guard enforcedContentMinSize.width > 0 || enforcedContentMinSize.height > 0 else { return .zero }
        return frameRect(forContentRect: NSRect(origin: .zero, size: enforcedContentMinSize)).size
    }

    func enforceMinimumContentSize(_ size: NSSize) {
        enforcedContentMinSize = NSSize(width: max(0, size.width), height: max(0, size.height))
        applyEnforcedMinimums()
        installContentViewMinConstraints()
    }

    override var contentViewController: NSViewController? {
        didSet {
            applyEnforcedMinimums()
            installContentViewMinConstraints()
        }
    }

    override var contentMinSize: NSSize {
        get {
            let s = super.contentMinSize
            return NSSize(width: max(s.width, enforcedContentMinSize.width), height: max(s.height, enforcedContentMinSize.height))
        }
        set {
            super.contentMinSize = NSSize(width: max(newValue.width, enforcedContentMinSize.width), height: max(newValue.height, enforcedContentMinSize.height))
        }
    }

    override var minSize: NSSize {
        get {
            let s = super.minSize
            let floor = enforcedFrameMinSize
            return NSSize(width: max(s.width, floor.width), height: max(s.height, floor.height))
        }
        set {
            let floor = enforcedFrameMinSize
            super.minSize = NSSize(width: max(newValue.width, floor.width), height: max(newValue.height, floor.height))
        }
    }

    override func setContentSize(_ size: NSSize) {
        let clamped = CloakWindowMinSize.clamp(width: size.width, height: size.height, minWidth: enforcedContentMinSize.width, minHeight: enforcedContentMinSize.height)
        super.setContentSize(NSSize(width: clamped.width, height: clamped.height))
    }

    override func setFrame(_ frameRect: NSRect, display flag: Bool) {
        super.setFrame(clampedFrame(frameRect), display: flag)
    }

    override func setFrame(_ frameRect: NSRect, display displayFlag: Bool, animate animateFlag: Bool) {
        super.setFrame(clampedFrame(frameRect), display: displayFlag, animate: animateFlag)
    }

    private func clampedFrame(_ rect: NSRect) -> NSRect {
        let floor = enforcedFrameMinSize
        guard floor.width > 0 || floor.height > 0 else { return rect }
        let clamped = CloakWindowMinSize.clamp(width: rect.size.width, height: rect.size.height, minWidth: floor.width, minHeight: floor.height)
        var out = rect
        out.size = NSSize(width: clamped.width, height: clamped.height)
        return out
    }

    private func applyEnforcedMinimums() {
        guard enforcedContentMinSize.width > 0 || enforcedContentMinSize.height > 0 else { return }
        super.contentMinSize = NSSize(width: max(super.contentMinSize.width, enforcedContentMinSize.width), height: max(super.contentMinSize.height, enforcedContentMinSize.height))
        let floor = enforcedFrameMinSize
        super.minSize = NSSize(width: max(super.minSize.width, floor.width), height: max(super.minSize.height, floor.height))
    }

    private func installContentViewMinConstraints() {
        minWidthConstraint?.isActive = false
        minHeightConstraint?.isActive = false
        minWidthConstraint = nil
        minHeightConstraint = nil
        guard let cv = contentView, enforcedContentMinSize.width > 0 || enforcedContentMinSize.height > 0 else { return }
        if enforcedContentMinSize.width > 0 {
            let c = cv.widthAnchor.constraint(greaterThanOrEqualToConstant: enforcedContentMinSize.width)
            c.priority = .required
            c.isActive = true
            minWidthConstraint = c
        }
        if enforcedContentMinSize.height > 0 {
            let c = cv.heightAnchor.constraint(greaterThanOrEqualToConstant: enforcedContentMinSize.height)
            c.priority = .required
            c.isActive = true
            minHeightConstraint = c
        }
    }

    override func cancelOperation(_ sender: Any?) {
        if let sheet = attachedSheet { endSheet(sheet); return }
        if closesOnEscape { close() }
    }

    override func performKeyEquivalent(with event: NSEvent) -> Bool {
        if let onKeyEquivalent, onKeyEquivalent(event) { return true }
        let flags = event.modifierFlags.intersection(.deviceIndependentFlagsMask)
        let key = event.charactersIgnoringModifiers?.lowercased()
        if flags == .command {
            switch key {
            case "w":
                AppWindow.closeKeySheetOrWindow()
                return true
            case "m":
                miniaturize(nil); return true
            case "h":
                NSApp.hide(nil); return true
            case ",":
                AppDelegate.current?.showSettings(); return true
            default: break
            }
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
