import AppKit
import CloakControl
import SwiftUI

extension Notification.Name { static let cloakDismissActiveSheet = Notification.Name("sh.regents.cloak.dismissActiveSheet") }

/// Scoped dismissal request posted on `.cloakDismissActiveSheet` so only the topmost target sheet handles it.
@MainActor
final class SheetDismissRequest {
    let window: NSWindow
    var handled = false
    init(window: NSWindow) { self.window = window }
}

@MainActor
final class AppWindow: NSObject, NSWindowDelegate {
    private let make: () -> NSWindow; private var window: NSWindow?; private var releaseTask: Task<Void, Never>?
    private let releaseAfter: Duration = .seconds(30)
    var onBecomeKey: (() -> Void)?; var onWillClose: (() -> Void)?
    init(_ make: @escaping () -> NSWindow) { self.make = make }
    var isVisible: Bool { window?.isVisible == true }
    var isVisibleAndKey: Bool { NSApp.isActive && window?.isVisible == true && window?.isKeyWindow == true }
    func close() { window?.close() }

    private static func enforcedMinSize(for window: NSWindow) -> NSSize {
        let hardFrame = (window as? ClosingWindow)?.enforcedFrameMinSize ?? .zero
        let minFrameForContent = window.frameRect(forContentRect: NSRect(origin: .zero, size: window.contentMinSize)).size
        return NSSize(width: max(hardFrame.width, max(window.minSize.width, minFrameForContent.width)), height: max(hardFrame.height, max(window.minSize.height, minFrameForContent.height)))
    }
    private static func enforceFrameBounds(on window: NSWindow, centerIfUnrestored: Bool = false) {
        let minSize = enforcedMinSize(for: window)
        if (minSize.width > 0 || minSize.height > 0) && window.minSize != minSize { window.minSize = minSize }
        var f = window.frame
        let clamped = CloakWindowMinSize.clamp(width: f.size.width, height: f.size.height, minWidth: minSize.width, minHeight: minSize.height)
        if f.size.width != clamped.width || f.size.height != clamped.height { f.size = NSSize(width: clamped.width, height: clamped.height); window.setFrame(f, display: false) }
        if centerIfUnrestored { window.center() }
    }
    func show() {
        releaseTask?.cancel(); releaseTask = nil
        let isFirst = self.window == nil, window = self.window ?? make()
        Speed.untilDrawn("\(isFirst ? "first open" : "reopen") of \(window.title)")
        if self.window == nil {
            window.isReleasedWhenClosed = false; window.delegate = self
            let autosave = window.frameAutosaveName, restored = !autosave.isEmpty && window.setFrameUsingName(autosave)
            Self.enforceFrameBounds(on: window, centerIfUnrestored: !restored); self.window = window
        } else { Self.enforceFrameBounds(on: window) }
        let wasAccessory = NSApp.activationPolicy() != .regular
        if wasAccessory { NSApp.setActivationPolicy(.regular) }
        if window.isMiniaturized { window.deminiaturize(nil) }
        NSApp.activate(ignoringOtherApps: true); window.makeKeyAndOrderFront(nil)
        if wasAccessory { DispatchQueue.main.async { if !window.isKeyWindow { NSApp.activate(ignoringOtherApps: true); window.makeKeyAndOrderFront(nil) } } }
    }
    func windowWillResize(_ sender: NSWindow, to frameSize: NSSize) -> NSSize {
        let minSize = Self.enforcedMinSize(for: sender)
        let c = CloakWindowMinSize.clamp(width: frameSize.width, height: frameSize.height, minWidth: minSize.width, minHeight: minSize.height)
        return NSSize(width: c.width, height: c.height)
    }
    func windowDidResize(_ notification: Notification) { if let window = notification.object as? NSWindow { Self.enforceFrameBounds(on: window) } }
    func windowDidBecomeKey(_ notification: Notification) { onBecomeKey?() }
    func windowWillClose(_ notification: Notification) {
        onWillClose?(); Self.leaveDock(closing: notification.object as? NSWindow)
        releaseTask?.cancel()
        releaseTask = Task { @MainActor [weak self] in
            guard let self else { return }
            try? await Task.sleep(for: self.releaseAfter)
            guard !Task.isCancelled, self.window?.isVisible != true, self.window?.isMiniaturized != true else { return }
            self.window?.delegate = nil; self.window?.contentViewController = nil; self.window = nil
        }
    }
    @MainActor static func closeKeySheetOrWindow() {
        let key = NSApp.keyWindow, sheet: NSWindow? = (key?.sheetParent != nil ? key : nil) ?? key?.attachedSheet
        if let sheet {
            _ = dismissSheetIfAllowed(sheet, nudgeIfBlocked: true)
            return
        }
        key?.performClose(nil)
    }

    /// Dismisses `sheet` cleanly through SwiftUI / AppKit unless an `isEditing` or in-progress guard is active.
    @MainActor @discardableResult static func dismissSheetIfAllowed(_ sheet: NSWindow, nudgeIfBlocked: Bool = true) -> Bool {
        if ModalOutsideClickMonitor.shared.isDismissBlocked(sheet) {
            if nudgeIfBlocked { ModalOutsideClickMonitor.shared.nudgeBlockedSheet(sheet) }
            return false
        }
        let req = SheetDismissRequest(window: sheet)
        NotificationCenter.default.post(name: .cloakDismissActiveSheet, object: req)
        if req.handled { return true }
        if let vc = sheet.contentViewController {
            if let p = vc.presentingViewController { p.dismiss(vc); return true }
            vc.dismiss(nil)
        }
        if sheet.isVisible {
            NSApp.sendAction(#selector(NSResponder.cancelOperation(_:)), to: sheet.firstResponder ?? sheet, from: nil)
        }
        return true
    }
    static func applyPresentationPreferences(settings: AppSettings = .standard) {
        NSApp.appearance = settings.colorSchemePreference.nsAppearance
        CloakAppIconRenderer.apply(style: settings.appIconStyle)
        switch settings.appIconVisibility {
        case .dockAndMenuBar, .dockOnly: if NSApp.activationPolicy() != .regular { NSApp.setActivationPolicy(.regular) }
        case .menuBarOnly: leaveDock()
        }
    }
    static func leaveDock(closing: NSWindow? = nil) {
        guard NSApp.modalWindow == nil, AppSettings.standard.appIconVisibility == .menuBarOnly else { return }
        let keepsDock = NSApp.windows.contains { w in
            guard w !== closing, !(w is NSPanel) else { return false }
            if w is ClosingWindow { return w.isVisible || w.isMiniaturized }
            return w.isVisible && w.canBecomeMain && !w.title.isEmpty
        }
        if !keepsDock { NSApp.setActivationPolicy(.accessory) }
    }
}

final class ClosingWindow: NSWindow {
    var closesOnEscape = true; var onKeyEquivalent: ((NSEvent) -> Bool)?
    private var minWidthConstraint: NSLayoutConstraint?; private var minHeightConstraint: NSLayoutConstraint?
    private(set) var enforcedContentMinSize: NSSize = .zero
    var enforcedFrameMinSize: NSSize {
        guard enforcedContentMinSize.width > 0 || enforcedContentMinSize.height > 0 else { return .zero }
        return frameRect(forContentRect: NSRect(origin: .zero, size: enforcedContentMinSize)).size
    }
    func enforceMinimumContentSize(_ size: NSSize) {
        enforcedContentMinSize = NSSize(width: max(0, size.width), height: max(0, size.height))
        applyEnforcedMinimums(); installContentViewMinConstraints()
    }
    override var contentViewController: NSViewController? { didSet { applyEnforcedMinimums(); installContentViewMinConstraints() } }
    override var contentMinSize: NSSize {
        get { let s = super.contentMinSize; return NSSize(width: max(s.width, enforcedContentMinSize.width), height: max(s.height, enforcedContentMinSize.height)) }
        set { super.contentMinSize = NSSize(width: max(newValue.width, enforcedContentMinSize.width), height: max(newValue.height, enforcedContentMinSize.height)) }
    }
    override var minSize: NSSize {
        get { let s = super.minSize, floor = enforcedFrameMinSize; return NSSize(width: max(s.width, floor.width), height: max(s.height, floor.height)) }
        set { let floor = enforcedFrameMinSize; super.minSize = NSSize(width: max(newValue.width, floor.width), height: max(newValue.height, floor.height)) }
    }
    override func setContentSize(_ size: NSSize) {
        let c = CloakWindowMinSize.clamp(width: size.width, height: size.height, minWidth: enforcedContentMinSize.width, minHeight: enforcedContentMinSize.height)
        super.setContentSize(NSSize(width: c.width, height: c.height))
    }
    override func setFrame(_ frameRect: NSRect, display flag: Bool) { super.setFrame(clampedFrame(frameRect), display: flag) }
    override func setFrame(_ frameRect: NSRect, display displayFlag: Bool, animate animateFlag: Bool) { super.setFrame(clampedFrame(frameRect), display: displayFlag, animate: animateFlag) }
    private func clampedFrame(_ rect: NSRect) -> NSRect {
        let floor = enforcedFrameMinSize; guard floor.width > 0 || floor.height > 0 else { return rect }
        let c = CloakWindowMinSize.clamp(width: rect.size.width, height: rect.size.height, minWidth: floor.width, minHeight: floor.height)
        var out = rect; out.size = NSSize(width: c.width, height: c.height); return out
    }
    private func applyEnforcedMinimums() {
        guard enforcedContentMinSize.width > 0 || enforcedContentMinSize.height > 0 else { return }
        super.contentMinSize = NSSize(width: max(super.contentMinSize.width, enforcedContentMinSize.width), height: max(super.contentMinSize.height, enforcedContentMinSize.height))
        let floor = enforcedFrameMinSize; super.minSize = NSSize(width: max(super.minSize.width, floor.width), height: max(super.minSize.height, floor.height))
    }
    private func installContentViewMinConstraints() {
        minWidthConstraint?.isActive = false; minHeightConstraint?.isActive = false; minWidthConstraint = nil; minHeightConstraint = nil
        guard let cv = contentView, enforcedContentMinSize.width > 0 || enforcedContentMinSize.height > 0 else { return }
        if enforcedContentMinSize.width > 0 { let c = cv.widthAnchor.constraint(greaterThanOrEqualToConstant: enforcedContentMinSize.width); c.priority = .required; c.isActive = true; minWidthConstraint = c }
        if enforcedContentMinSize.height > 0 { let c = cv.heightAnchor.constraint(greaterThanOrEqualToConstant: enforcedContentMinSize.height); c.priority = .required; c.isActive = true; minHeightConstraint = c }
    }
    override func cancelOperation(_ sender: Any?) {
        if let sheet = attachedSheet { _ = AppWindow.dismissSheetIfAllowed(sheet, nudgeIfBlocked: true); return }
        if closesOnEscape { close() }
    }
    override func performKeyEquivalent(with event: NSEvent) -> Bool {
        if let onKeyEquivalent, onKeyEquivalent(event) { return true }
        let flags = event.modifierFlags.intersection(.deviceIndependentFlagsMask), key = event.charactersIgnoringModifiers?.lowercased()
        if flags == .command {
            switch key {
            case "w": AppWindow.closeKeySheetOrWindow(); return true
            case "m": miniaturize(nil); return true
            case "h": NSApp.hide(nil); return true
            case ",": AppDelegate.current?.showSettings(); return true
            default: break
            }
        }
        return super.performKeyEquivalent(with: event)
    }
}

private struct OnReturn: ViewModifier {
    let action: () -> Void; @Environment(\.appearsActive) private var inFront
    func body(content: Content) -> some View { content.onChange(of: inFront) { if inFront { action() } } }
}
extension View { func onReturn(perform action: @escaping () -> Void) -> some View { modifier(OnReturn(action: action)) } }

/// App-wide macOS monitor that dismisses any SwiftUI `.sheet` when clicking outside it on its parent window,
/// unless the sheet has an active `isEditing` / in-progress guard, unsaved text edits, or active IME composition.
@MainActor
final class ModalOutsideClickMonitor: NSObject {
    static let shared = ModalOutsideClickMonitor()
    private var state = CloakModalDismissGuardState()
    private var installed = false
    private var mouseMonitor: Any?

    func install() {
        guard !installed else { return }
        installed = true
        let nc = NotificationCenter.default
        nc.addObserver(self, selector: #selector(onWindowDidBecomeKey(_:)), name: NSWindow.didBecomeKeyNotification, object: nil)
        nc.addObserver(self, selector: #selector(onWindowWillClose(_:)), name: NSWindow.willCloseNotification, object: nil)
        nc.addObserver(self, selector: #selector(onWindowDidEndSheet(_:)), name: NSWindow.didEndSheetNotification, object: nil)
        nc.addObserver(self, selector: #selector(onControlBeginEditing(_:)), name: NSControl.textDidBeginEditingNotification, object: nil)
        nc.addObserver(self, selector: #selector(onControlTextDidChange(_:)), name: NSControl.textDidChangeNotification, object: nil)
        nc.addObserver(self, selector: #selector(onControlEndEditing(_:)), name: NSControl.textDidEndEditingNotification, object: nil)
        nc.addObserver(self, selector: #selector(onTextBeginEditing(_:)), name: NSText.didBeginEditingNotification, object: nil)
        nc.addObserver(self, selector: #selector(onTextDidChange(_:)), name: NSText.didChangeNotification, object: nil)
        nc.addObserver(self, selector: #selector(onTextEndEditing(_:)), name: NSText.didEndEditingNotification, object: nil)
        mouseMonitor = NSEvent.addLocalMonitorForEvents(matching: .leftMouseDown) { [weak self] event in
            self?.handleMouseDown(event) ?? event
        }
    }

    @objc private func onWindowDidBecomeKey(_ note: Notification) {
        if let win = note.object as? NSWindow { snapshotBaselinesIfSheet(win) }
    }
    @objc private func onWindowWillClose(_ note: Notification) {
        if let win = note.object as? NSWindow { state.clearSheet(win.windowNumber) }
    }
    @objc private func onWindowDidEndSheet(_ note: Notification) {
        if let ended = note.userInfo?["NSWindow"] as? NSWindow { state.clearSheet(ended.windowNumber) }
    }
    @objc private func onControlBeginEditing(_ note: Notification) {
        if let control = note.object as? NSControl, let win = control.window { recordControlBaseline(control, in: win) }
    }
    @objc private func onControlTextDidChange(_ note: Notification) {
        if let control = note.object as? NSControl, let win = control.window {
            recordControlChange(control, fieldEditor: note.userInfo?["NSFieldEditor"] as? NSTextView, in: win)
        }
    }
    @objc private func onControlEndEditing(_ note: Notification) {
        if let control = note.object as? NSControl, let win = control.window, win.sheetParent != nil {
            state.setIMEActive(sheetID: win.windowNumber, active: false)
        }
    }
    @objc private func onTextBeginEditing(_ note: Notification) {
        if let tv = note.object as? NSTextView, !tv.isFieldEditor, tv.isEditable, let win = tv.window {
            recordTextViewBaseline(tv, in: win)
        }
    }
    @objc private func onTextDidChange(_ note: Notification) {
        if let tv = note.object as? NSTextView, !tv.isFieldEditor, tv.isEditable, let win = tv.window {
            recordTextViewChange(tv, in: win)
        }
    }
    @objc private func onTextEndEditing(_ note: Notification) {
        if let tv = note.object as? NSTextView, !tv.isFieldEditor, let win = tv.window, win.sheetParent != nil {
            state.setIMEActive(sheetID: win.windowNumber, active: false)
        }
    }

    func setExplicitGuard(sheetWindow: NSWindow, token: UUID, isEditing: Bool) {
        state.setExplicitGuard(sheetID: sheetWindow.windowNumber, token: token, isEditing: isEditing)
    }

    func removeExplicitGuard(sheetID: Int, token: UUID) {
        state.removeExplicitGuard(sheetID: sheetID, token: token)
    }

    func isDismissBlocked(_ sheet: NSWindow) -> Bool {
        if let tv = sheet.firstResponder as? NSTextView, tv.isEditable, tv.hasMarkedText() { return true }
        return state.isEditingOrBusy(sheetID: sheet.windowNumber)
    }

    func nudgeBlockedSheet(_ sheet: NSWindow) {
        guard !NSWorkspace.shared.accessibilityDisplayShouldReduceMotion else { NSSound.beep(); return }
        let origin = sheet.frame.origin
        let offsets: [CGFloat] = [-6, 6, -4, 4, -2, 0]
        for (idx, dx) in offsets.enumerated() {
            DispatchQueue.main.asyncAfter(deadline: .now() + .milliseconds(idx * 32)) {
                guard sheet.isVisible else { return }
                sheet.setFrameOrigin(NSPoint(x: origin.x + dx, y: origin.y))
            }
        }
    }

    private func handleMouseDown(_ event: NSEvent) -> NSEvent? {
        guard let clicked = event.window else { return event }
        let rootCandidate: NSWindow = clicked.attachedSheet != nil ? clicked
            : (clicked.parent?.attachedSheet != nil ? clicked.parent! : clicked)
        var top: NSWindow? = rootCandidate.attachedSheet
        while let deeper = top?.attachedSheet { top = deeper }
        guard let topSheet = top else { return event }

        let pt = NSEvent.mouseLocation
        let isEligible = topSheet.isVisible && topSheet.sheetParent != nil && !(topSheet is NSSavePanel) && topSheet.contentViewController != nil
        let hasPopover = (topSheet.childWindows?.contains(where: { $0.isVisible && !$0.isSheet && !$0.ignoresMouseEvents }) ?? false)
            || (NSApp.modalWindow != nil && NSApp.modalWindow !== topSheet)
        let backdropWindow = topSheet.sheetParent ?? clicked
        let localPt = event.locationInWindow
        let isTrafficLight = clicked === backdropWindow && clicked.styleMask.contains(.closable) && localPt.x < 78 && localPt.y > clicked.frame.height - 34
        let isAncestor = Self.isAncestor(clicked, of: topSheet) || (clicked.parent.map { Self.isAncestor($0, of: topSheet) } ?? false)

        let decision = CloakModalDismissGuardState.evaluateOutsideClick(
            clickX: pt.x, clickY: pt.y,
            topSheetFrame: Self.rect(topSheet.frame),
            clickedWindowFrame: Self.rect(backdropWindow.frame),
            isAncestorOfTopSheet: isAncestor,
            isEligibleSwiftUISheet: isEligible,
            hasInteractiveChildPopover: hasPopover,
            isTopLeftTrafficLight: isTrafficLight,
            isEditingOrBusy: isDismissBlocked(topSheet)
        )
        switch decision {
        case .ignore: return event
        case .blockedByEditing: nudgeBlockedSheet(topSheet); return nil
        case .dismissTopSheet: _ = AppWindow.dismissSheetIfAllowed(topSheet, nudgeIfBlocked: true); return nil
        }
    }

    private static func isAncestor(_ candidate: NSWindow, of sheet: NSWindow) -> Bool {
        var cur = sheet.sheetParent
        while let p = cur {
            if p === candidate { return true }
            cur = p.sheetParent
        }
        return false
    }

    private static func rect(_ r: NSRect) -> CloakModalDismissGuardState.Rect {
        .init(x: r.origin.x, y: r.origin.y, width: r.size.width, height: r.size.height)
    }

    private func snapshotBaselinesIfSheet(_ window: NSWindow) {
        guard window.sheetParent != nil, let root = window.contentView else { return }
        walkEditableControls(in: root, sheetID: window.windowNumber)
    }

    private func walkEditableControls(in view: NSView, sheetID: Int) {
        if let tf = view as? NSTextField, tf.isEditable {
            state.recordBaselineIfNeeded(sheetID: sheetID, controlID: Self.controlID(tf), value: tf.stringValue)
        } else if let tv = view as? NSTextView, tv.isEditable, !tv.isFieldEditor {
            state.recordBaselineIfNeeded(sheetID: sheetID, controlID: Self.controlID(tv), value: tv.string)
        }
        for sub in view.subviews { walkEditableControls(in: sub, sheetID: sheetID) }
    }

    private func recordControlBaseline(_ control: NSControl, in window: NSWindow) {
        guard window.sheetParent != nil, let tf = control as? NSTextField, tf.isEditable else { return }
        state.recordBaselineIfNeeded(sheetID: window.windowNumber, controlID: Self.controlID(tf), value: tf.stringValue)
    }

    private func recordControlChange(_ control: NSControl, fieldEditor: NSTextView?, in window: NSWindow) {
        guard window.sheetParent != nil, let tf = control as? NSTextField, tf.isEditable else { return }
        let current = fieldEditor?.string ?? tf.stringValue
        state.updateTextValue(sheetID: window.windowNumber, controlID: Self.controlID(tf), value: current)
        state.setIMEActive(sheetID: window.windowNumber, active: fieldEditor?.hasMarkedText() ?? false)
    }

    private func recordTextViewBaseline(_ tv: NSTextView, in window: NSWindow) {
        guard window.sheetParent != nil else { return }
        state.recordBaselineIfNeeded(sheetID: window.windowNumber, controlID: Self.controlID(tv), value: tv.string)
    }

    private func recordTextViewChange(_ tv: NSTextView, in window: NSWindow) {
        guard window.sheetParent != nil else { return }
        state.updateTextValue(sheetID: window.windowNumber, controlID: Self.controlID(tv), value: tv.string)
        state.setIMEActive(sheetID: window.windowNumber, active: tv.hasMarkedText())
    }

    private static func controlID(_ obj: AnyObject) -> UInt { UInt(bitPattern: ObjectIdentifier(obj)) }
}

private struct ModalEditingGuardAnchor: NSViewRepresentable {
    let isEditing: Bool
    final class GuardView: NSView {
        let token = UUID(); var isEditing = false; private var boundSheetID: Int?
        override func viewDidMoveToWindow() { super.viewDidMoveToWindow(); sync() }
        override func viewWillMove(toWindow newWindow: NSWindow?) {
            if newWindow == nil, let id = boundSheetID { ModalOutsideClickMonitor.shared.removeExplicitGuard(sheetID: id, token: token); boundSheetID = nil }
            super.viewWillMove(toWindow: newWindow)
        }
        func sync() {
            if let win = window, win.sheetParent != nil {
                if let old = boundSheetID, old != win.windowNumber { ModalOutsideClickMonitor.shared.removeExplicitGuard(sheetID: old, token: token) }
                boundSheetID = win.windowNumber
                ModalOutsideClickMonitor.shared.setExplicitGuard(sheetWindow: win, token: token, isEditing: isEditing)
            } else if let old = boundSheetID {
                ModalOutsideClickMonitor.shared.removeExplicitGuard(sheetID: old, token: token); boundSheetID = nil
            }
        }
    }
    func makeNSView(context: Context) -> GuardView { let v = GuardView(); v.isEditing = isEditing; return v }
    func updateNSView(_ v: GuardView, context: Context) { v.isEditing = isEditing; v.sync() }
    static func dismantleNSView(_ v: GuardView, coordinator: ()) { v.isEditing = false; v.sync() }
}

@MainActor
private final class WeakSheetWindowBox { weak var window: NSWindow? }

private struct SheetWindowResolver: NSViewRepresentable {
    let box: WeakSheetWindowBox
    final class Probe: NSView {
        var box: WeakSheetWindowBox?
        override func viewDidMoveToWindow() { super.viewDidMoveToWindow(); box?.window = window }
    }
    func makeNSView(context: Context) -> Probe { let p = Probe(); p.box = box; return p }
    func updateNSView(_ p: Probe, context: Context) { p.box = box; if let w = p.window { box.window = w } }
}

private struct SheetDismissRequestModifier: ViewModifier {
    let onDismissOverride: (() -> Void)?
    @Environment(\.dismiss) private var dismiss
    @State private var box = WeakSheetWindowBox()
    func body(content: Content) -> some View {
        content
            .background(SheetWindowResolver(box: box).frame(width: 0, height: 0))
            .onReceive(NotificationCenter.default.publisher(for: .cloakDismissActiveSheet)) { note in
                if let req = note.object as? SheetDismissRequest {
                    guard let win = box.window, req.window === win else { return }
                    req.handled = true
                }
                if let onDismissOverride { onDismissOverride() } else { dismiss() }
            }
    }
}

extension View {
    /// Marks this modal sheet as currently editing or busy, blocking outside-click / Escape / ⌘W dismissal.
    func modalEditingGuard(_ isEditing: Bool) -> some View {
        interactiveDismissDisabled(isEditing)
            .background(ModalEditingGuardAnchor(isEditing: isEditing).frame(width: 0, height: 0))
    }

    /// Ensures clicking outside this sheet (or pressing ⌘W/Escape when unguarded) cleanly dismisses only this sheet.
    func dismissOnSheetRequest(_ onDismiss: (() -> Void)? = nil) -> some View {
        modifier(SheetDismissRequestModifier(onDismissOverride: onDismiss))
    }
}
