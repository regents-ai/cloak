import AppKit
import CloakDoor
import Foundation

/// System-wide macOS Services provider (`NSApplication.servicesProvider`) exposing
/// privacy actions on highlighted text in any macOS app via right-click → Services:
/// - **Ask Cloak Privately**: Opens the Floating Quick Bar with the selection attached.
/// - **Scrub Secrets with Cloak**: Replaces credentials/keys in-place at 0ms strictly locally.
/// - **Rewrite Privately with Cloak**: Opens the Floating Quick Bar and rewrites the selection privately.
@MainActor
final class CloakServicesProvider: NSObject {
    private let presentQuickBar: (_ attachedText: String, _ autoPrompt: String?) -> Void

    init(presentQuickBar: @escaping (_ attachedText: String, _ autoPrompt: String?) -> Void) {
        self.presentQuickBar = presentQuickBar
        super.init()
    }

    @objc func askCloakPrivately(
        _ pboard: NSPasteboard,
        userData: String?,
        error: AutoreleasingUnsafeMutablePointer<NSString?>
    ) {
        guard let selected = Self.readText(from: pboard) else {
            error.pointee = "No text selected for Cloak."
            return
        }
        presentQuickBar(selected, nil)
    }

    @objc func scrubSecretsWithCloak(
        _ pboard: NSPasteboard,
        userData: String?,
        error: AutoreleasingUnsafeMutablePointer<NSString?>
    ) {
        guard let selected = Self.readText(from: pboard) else {
            error.pointee = "No text selected for Cloak."
            return
        }
        let (scrubbed, count) = ClipboardSecretGuard.scrubText(selected)
        pboard.clearContents()
        pboard.setString(scrubbed, forType: .string)
        // Also place the scrubbed copy on the general clipboard when secrets were found
        // so read-only apps (Safari, Preview, Mail) still receive the sanitized text.
        if count > 0 {
            NSPasteboard.general.clearContents()
            NSPasteboard.general.setString(scrubbed, forType: .string)
        }
    }

    @objc func rewritePrivatelyWithCloak(
        _ pboard: NSPasteboard,
        userData: String?,
        error: AutoreleasingUnsafeMutablePointer<NSString?>
    ) {
        guard let selected = Self.readText(from: pboard) else {
            error.pointee = "No text selected for Cloak."
            return
        }
        presentQuickBar(selected, "Fix any issues and rewrite clearly:")
    }

    private static func readText(from pboard: NSPasteboard) -> String? {
        if let text = pboard.string(forType: .string)?.trimmingCharacters(in: .whitespacesAndNewlines),
           !text.isEmpty {
            return String(text.prefix(12_000))
        }
        return nil
    }
}
