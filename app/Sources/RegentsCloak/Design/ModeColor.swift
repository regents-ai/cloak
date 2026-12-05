import SwiftUI

extension Chat.Kind {
    /// The mode's own colour, the same in the chat list, the toolbar, the
    /// mode picker and the menu-bar panel. None of the four is a state
    /// colour (`Tone`), so a mode never reads as "ready" or "blocked".
    var tint: Color {
        switch self {
        case .llama: .teal
        case .near: .indigo
        case .token: .pink
        case .v: .purple
        }
    }
}
