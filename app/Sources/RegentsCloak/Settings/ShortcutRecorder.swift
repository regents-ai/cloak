import AppKit
import Carbon.HIToolbox
import CloakControl
import SwiftUI

struct ShortcutRecorder: View {
    let shortcut: Shortcut?; let refusal: String?; let choose: (Shortcut?) -> Void
    @State private var stage = Stage.idle
    enum Stage: Equatable { case idle, recording(refused: Bool) }

    var body: some View {
        let recording = stage != .idle
        VStack(alignment: .trailing, spacing: 4) {
            HStack(spacing: 6) {
                RecorderButton.Field(title: recording ? "Press Keys…" : shortcut?.title ?? "Record Shortcut", hint: recording ? "Stops recording" : "Records a new shortcut", recording: recording,
                                     press: { stage = recording ? .idle : .recording(refused: false) }, end: { stage = .idle }, take: take).fixedSize()
                if shortcut != nil, !recording {
                    Button("Clear Shortcut", systemImage: "xmark.circle.fill") { choose(nil) }
                        .labelStyle(.iconOnly).buttonStyle(.borderless).foregroundStyle(.secondary).hover(Circle(), outset: 4).tip("Clear Shortcut")
                }
            }
            if let words = stage == .recording(refused: true) ? "Hold ⌘, ⌥ or ⌃ with the key." : refusal {
                Text(words).font(.caption).foregroundStyle(.red)
            }
        }.onDisappear { stage = .idle }
    }

    private func take(_ event: NSEvent) {
        if let shortcut = Shortcut(event) { stage = .idle; choose(shortcut) }
        else if Int(event.keyCode) == kVK_Escape { stage = .idle }
        else { stage = .recording(refused: true) }
    }
}

private final class RecorderButton: NSButton {
    var recording = false; var press: () -> Void = {}; var end: () -> Void = {}; var take: (NSEvent) -> Void = { _ in }
    override var acceptsFirstResponder: Bool { true }
    @objc private func pressed() { guard recording || window?.makeFirstResponder(self) == true else { return }; press() }
    override func keyDown(with event: NSEvent) { if recording { take(event) } else { super.keyDown(with: event) } }
    override func performKeyEquivalent(with event: NSEvent) -> Bool {
        guard recording, window?.firstResponder === self else { return super.performKeyEquivalent(with: event) }
        if event.modifierFlags.intersection(.deviceIndependentFlagsMask) == .command, event.charactersIgnoringModifiers == "w" { end(); return false }
        take(event); return true
    }
    override func resignFirstResponder() -> Bool { let r = super.resignFirstResponder(); if r, recording { end() }; return r }
    override func viewWillMove(toWindow window: NSWindow?) {
        if let old = self.window { NotificationCenter.default.removeObserver(self, name: NSWindow.didResignKeyNotification, object: old) }
        if window == nil, recording { recording = false; end() }
        super.viewWillMove(toWindow: window)
        if let window { NotificationCenter.default.addObserver(self, selector: #selector(windowResignedKey), name: NSWindow.didResignKeyNotification, object: window) }
    }
    @objc private func windowResignedKey() { if recording { end() } }

    struct Field: NSViewRepresentable {
        let title, hint: String; let recording: Bool; let press, end: () -> Void; let take: (NSEvent) -> Void
        func makeNSView(context: Context) -> RecorderButton { let b = RecorderButton(title: title, target: nil, action: #selector(RecorderButton.pressed)); b.target = b; return b }
        func updateNSView(_ b: RecorderButton, context: Context) {
            b.title = title; b.setAccessibilityHelp(hint); b.recording = recording; b.press = press; b.end = end; b.take = take
        }
    }
}
