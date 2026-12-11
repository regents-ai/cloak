import Foundation

/// Top-level operational spheres inside Cloak's single Main Window.
public enum CloakSphere: String, CaseIterable, Identifiable, Sendable {
    case chat
    case local
    case cloudAndCredits
    case connectedApps
    case privateFunds
    case localWork

    public var id: Self { self }

    /// Short label designed for the compact 64pt left rail.
    public var railLabel: String {
        switch self {
        case .chat: "Chat"
        case .local: "Local"
        case .cloudAndCredits: "Cloud"
        case .connectedApps: "Apps"
        case .privateFunds: "Private"
        case .localWork: "Work"
        }
    }

    /// Full descriptive title for window titles, menus, tooltips, and VoiceOver.
    public var fullTitle: String {
        switch self {
        case .chat: "Chat"
        case .local: "Local"
        case .cloudAndCredits: "Cloud AI"
        case .connectedApps: "Connected Apps"
        case .privateFunds: "Private Funds Wallet"
        case .localWork: "Local Work"
        }
    }

    public var symbol: String {
        switch self {
        case .chat: "bubble.left.and.bubble.right"
        case .local: "laptopcomputer"
        case .cloudAndCredits: "cloud"
        case .connectedApps: "cable.connector"
        case .privateFunds: "lock.shield"
        case .localWork: "briefcase"
        }
    }

    /// 1-based index for ⌘⌥1…⌘⌥6 navigation shortcuts.
    public var shortcutDigit: Int {
        switch self {
        case .chat: 1
        case .local: 2
        case .cloudAndCredits: 3
        case .connectedApps: 4
        case .privateFunds: 5
        case .localWork: 6
        }
    }
}

/// Canonical minimum sizes preventing sidebars and content from ever squishing off-screen.
public enum CloakWindowMinSize {
    public static let mainWindowWidth: Double = 860
    public static let mainWindowHeight: Double = 540
    public static let mainDefaultWidth: Double = 1080
    public static let mainDefaultHeight: Double = 680

    public static let settingsWidth: Double = 700
    public static let settingsHeight: Double = 480
    public static let settingsDefaultWidth: Double = 740
    public static let settingsDefaultHeight: Double = 540

    public static let popoutChatWidth: Double = 480
    public static let popoutChatHeight: Double = 460
    public static let popoutChatDefaultWidth: Double = 640
    public static let popoutChatDefaultHeight: Double = 620

    public static let creditsWidth: Double = 600
    public static let creditsHeight: Double = 520
    public static let creditsDefaultWidth: Double = 680
    public static let creditsDefaultHeight: Double = 640

    public static let darkbloomWidth: Double = 520
    public static let darkbloomHeight: Double = 560
    public static let darkbloomDefaultWidth: Double = 520
    public static let darkbloomDefaultHeight: Double = 620

    public static func clamp(width: Double, height: Double, minWidth: Double, minHeight: Double) -> (width: Double, height: Double) {
        (max(width, max(0, minWidth)), max(height, max(0, minHeight)))
    }
}

/// Breadcrumb allowing one-click return after a cross-section jump (e.g. Local -> Files -> Models).
public struct CloakReturnLink: Equatable, Sendable {
    public let sphere: CloakSphere
    public let localPageRaw: String?
    public let label: String

    public init(sphere: CloakSphere, localPageRaw: String? = nil, label: String) {
        self.sphere = sphere
        self.localPageRaw = localPageRaw
        self.label = label
    }
}

/// Pure, testable state machine for single-window navigation, Chat drawer visibility,
/// and single-conversation pop-out lifecycle.
public struct CloakNavigationState: Equatable, Sendable {
    public var sphere: CloakSphere = .chat
    public var returnLink: CloakReturnLink?
    public var poppedOutConversationID: UUID?
    public var chatDrawerOpen: Bool = true

    public init(
        sphere: CloakSphere = .chat,
        returnLink: CloakReturnLink? = nil,
        poppedOutConversationID: UUID? = nil,
        chatDrawerOpen: Bool = true
    ) {
        self.sphere = sphere
        self.returnLink = returnLink
        self.poppedOutConversationID = poppedOutConversationID
        self.chatDrawerOpen = chatDrawerOpen
    }

    public mutating func navigate(to destination: CloakSphere, returnTo: CloakReturnLink? = nil) {
        let enteringChat = destination == .chat && sphere != .chat
        sphere = destination
        returnLink = returnTo
        if enteringChat { chatDrawerOpen = true }
    }

    public mutating func openChat(returnTo: CloakReturnLink? = nil) {
        sphere = .chat
        returnLink = returnTo
        chatDrawerOpen = true
    }

    /// Handles clicking the Chat rail item.
    /// - Navigating into Chat from another sphere always opens the thread drawer.
    /// - Double-clicking Chat while already in Chat toggles the thread drawer (same as the sidebar icon).
    /// - Double-clicking Chat from another sphere switches into Chat and keeps the thread drawer open.
    public mutating func handleChatRailClick(isDoubleClick: Bool, enteredChatOnFirstClick: inout Bool) {
        if isDoubleClick {
            if enteredChatOnFirstClick {
                enteredChatOnFirstClick = false
                sphere = .chat
                chatDrawerOpen = true
            } else {
                sphere = .chat
                chatDrawerOpen.toggle()
            }
            return
        }
        if sphere != .chat {
            enteredChatOnFirstClick = true
            navigate(to: .chat)
        } else {
            enteredChatOnFirstClick = false
        }
    }

    @discardableResult
    public mutating func followReturnLink() -> CloakReturnLink? {
        guard let link = returnLink else { return nil }
        let enteringChat = link.sphere == .chat && sphere != .chat
        returnLink = nil
        sphere = link.sphere
        if enteringChat { chatDrawerOpen = true }
        return link
    }

    public mutating func popOutConversation(_ id: UUID) {
        poppedOutConversationID = id
    }

    @discardableResult
    public mutating func dockConversation() -> UUID? {
        let existing = poppedOutConversationID
        poppedOutConversationID = nil
        sphere = .chat
        returnLink = nil
        chatDrawerOpen = true
        return existing
    }

    /// Returns `true` when the deleted conversation was popped out and its window should close.
    @discardableResult
    public mutating func handleDeletedConversation(_ id: UUID) -> Bool {
        guard poppedOutConversationID == id else { return false }
        poppedOutConversationID = nil
        return true
    }

    public mutating func toggleChatDrawer() {
        chatDrawerOpen.toggle()
    }
}

/// Readiness & balance snapshot for a cloud provider entry in Chat's provider picker.
public struct CloudProviderPickerState: Equatable, Sendable {
    public let isReady: Bool
    public let actionLabel: String
    public let creditsText: String
    public let detail: String

    public init(isReady: Bool, actionLabel: String, creditsText: String, detail: String) {
        self.isReady = isReady
        self.actionLabel = actionLabel
        self.creditsText = creditsText
        self.detail = detail
    }
}
