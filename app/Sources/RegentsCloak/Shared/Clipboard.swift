import AppKit

/// The general pasteboard, for every plain-text copy in the app.
enum Clipboard {
    /// Replaces whatever the pasteboard holds with `text`, so no older item
    /// of another type is pasted in its place.
    static func copy(_ text: String) {
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(text, forType: .string)
    }
}
