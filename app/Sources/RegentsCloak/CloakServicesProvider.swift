import AppKit
import CloakDoor
import Foundation

/// System-wide macOS Services provider (`NSApplication.servicesProvider`) for highlighted text.
@MainActor
final class CloakServicesProvider: NSObject {
    private let presentQuickBar: (_ attachedText: String, _ autoPrompt: String?) -> Void

    init(presentQuickBar: @escaping (_ attachedText: String, _ autoPrompt: String?) -> Void) {
        self.presentQuickBar = presentQuickBar; super.init()
    }

    @objc func askCloakPrivately(_ pboard: NSPasteboard, userData: String?, error: AutoreleasingUnsafeMutablePointer<NSString?>) {
        guard let selected = Self.readText(from: pboard) else { error.pointee = "No text selected for Cloak."; return }
        presentQuickBar(selected, nil)
    }

    @objc func scrubSecretsWithCloak(_ pboard: NSPasteboard, userData: String?, error: AutoreleasingUnsafeMutablePointer<NSString?>) {
        guard let selected = Self.readText(from: pboard) else { error.pointee = "No text selected for Cloak."; return }
        let (scrubbed, count) = ClipboardSecretGuard.scrubText(selected)
        pboard.clearContents(); pboard.setString(scrubbed, forType: .string)
        if count > 0 { Clipboard.copy(scrubbed) }
    }

    @objc func rewritePrivatelyWithCloak(_ pboard: NSPasteboard, userData: String?, error: AutoreleasingUnsafeMutablePointer<NSString?>) {
        guard let selected = Self.readText(from: pboard) else { error.pointee = "No text selected for Cloak."; return }
        presentQuickBar(selected, "Fix any issues and rewrite clearly:")
    }

    private static func readText(from pboard: NSPasteboard) -> String? {
        guard let text = pboard.string(forType: .string)?.trimmingCharacters(in: .whitespacesAndNewlines), !text.isEmpty else { return nil }
        return String(text.prefix(12_000))
    }
}
