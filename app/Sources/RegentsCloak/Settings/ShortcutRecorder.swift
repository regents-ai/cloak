import AppKit
import Carbon.HIToolbox
import CloakControl
import SwiftUI

/// The shortcut, or Record Shortcut. Pressed, it records: it takes the
/// keyboard, and the next keys typed into it are the shortcut. Escape, a
/// second press or the keyboard going elsewhere stops it with nothing
/// changed. Keys without Command, Option or Control are refused, with the
/// words why, and so is a shortcut macOS won't take, with words that say
/// what is still the shortcut (`QuickPrompt.refusal`).
struct ShortcutRecorder: View {
    let shortcut: Shortcut?
    let refusal: String?
    let choose: (Shortcut?) -> Void
    @State private var stage = Stage.idle

    enum Stage: Equatable {
        case idle
        /// Taking the keys typed into the recorder; `refused` once one came
        /// without Command, Option or Control.
        case recording(refused: Bool)
    }

    var body: some View {
        let recording = stage != .idle
        VStack(alignment: .trailing, spacing: 4) {
            HStack(spacing: 6) {
                RecorderButton.Field(
                    title: recording ? "Press Keys…" : shortcut?.title ?? "Record Shortcut",
                    hint: recording ? "Stops recording" : "Records a new shortcut",
                    recording: recording,
                    press: { stage = recording ? .idle : .recording(refused: false) },
                    end: { stage = .idle },
                    take: take
                )
                .fixedSize()
                if shortcut != nil, !recording {
                    Button("Clear Shortcut", systemImage: "xmark.circle.fill") { choose(nil) }
                        .labelStyle(.iconOnly)
                        .buttonStyle(.borderless)
                        .foregroundStyle(.secondary)
                        .hover(Circle(), outset: 4)
                        .tip("Clear Shortcut")
                }
            }
            if let words = stage == .recording(refused: true) ? "Hold ⌘, ⌥ or ⌃ with the key." : refusal {
                Text(words)
                    .font(.caption)
                    .foregroundStyle(.red)
            }
        }
        .onDisappear { stage = .idle }
    }

    private func take(_ event: NSEvent) {
        if let shortcut = Shortcut(event) {
            stage = .idle
            choose(shortcut)
        } else if Int(event.keyCode) == kVK_Escape {
            stage = .idle
        } else {
            stage = .recording(refused: true)
        }
    }
}

/// The recorder's button: an AppKit one, so that while it records it holds
/// the keyboard and takes the keys typed into it, those with Command among
/// them, before the menus do. Keys typed anywhere else go where they always
/// go. It takes the keyboard at the press that starts recording; losing it
/// ends recording.
private final class RecorderButton: NSButton {
    var recording = false
    var press: () -> Void = {}
    var end: () -> Void = {}
    var take: (NSEvent) -> Void = { _ in }

    override var acceptsFirstResponder: Bool { true }

    @objc private func pressed() {
        // Recording starts only once this has the keyboard.
        guard recording || window?.makeFirstResponder(self) == true else { return }
        press()
    }

    override func keyDown(with event: NSEvent) {
        if recording { take(event) } else { super.keyDown(with: event) }
    }

    // A key with Command or Control comes here before it reaches this as a
    // key press, and before the menus see it. Let Command-W close the window
    // instead of recording it as a global shortcut.
    override func performKeyEquivalent(with event: NSEvent) -> Bool {
        guard recording, window?.firstResponder === self else { return super.performKeyEquivalent(with: event) }
        if event.modifierFlags.intersection(.deviceIndependentFlagsMask) == .command,
            event.charactersIgnoringModifiers == "w"
        {
            end()
            return false
        }
        take(event)
        return true
    }

    override func resignFirstResponder() -> Bool {
        let resigned = super.resignFirstResponder()
        if resigned, recording { end() }
        return resigned
    }

    // Taken off screen, as when the pane changes, it records no more; the
    // recorder's own stage ends as it disappears.
    override func viewWillMove(toWindow window: NSWindow?) {
        if let old = self.window {
            NotificationCenter.default.removeObserver(self, name: NSWindow.didResignKeyNotification, object: old)
        }
        if window == nil, recording {
            recording = false
            end()
        }
        super.viewWillMove(toWindow: window)
        if let window {
            NotificationCenter.default.addObserver(
                self, selector: #selector(windowResignedKey), name: NSWindow.didResignKeyNotification, object: window)
        }
    }

    @objc private func windowResignedKey() {
        if recording { end() }
    }

    struct Field: NSViewRepresentable {
        let title: String
        let hint: String
        let recording: Bool
        let press: () -> Void
        let end: () -> Void
        let take: (NSEvent) -> Void

        func makeNSView(context: Context) -> RecorderButton {
            let button = RecorderButton(title: title, target: nil, action: #selector(RecorderButton.pressed))
            button.target = button
            return button
        }

        func updateNSView(_ button: RecorderButton, context: Context) {
            button.title = title
            button.setAccessibilityHelp(hint)
            button.recording = recording
            button.press = press
            button.end = end
            button.take = take
        }
    }
}
