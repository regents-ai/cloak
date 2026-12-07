import AppKit
import CloakChat

/// Showing the app's windows, panes and chats.
extension AppDelegate {
    /// Opens a fresh private chat, optionally switching to `mode` if permitted by Security Profile.
    func openNewChat(mode: Chat.Kind?) {
        if let mode {
            let resolved: Chat.Kind = conversations.isModeAllowed(mode) ? mode : .llama
            if conversations.isOpen {
                conversations.selectMode(resolved)
            } else {
                conversations.kind = resolved
            }
        } else {
            conversations.newConversation(choosingModel: true)
        }
        showChat()
        publishWidgetSnapshot()
    }

    func showChat() {
        menuBarIndicator.hasUnreadAnswer = false
        chat.show()
    }

    /// The saved chat an answer last arrived in, and when, while its file
    /// is still there; for the menu bar's way back to it.
    var lastChat: (id: UUID, at: Date)? {
        guard let last = AppSettings.standard.lastChat,
            (try? ConversationStore.ids(in: Launch.layout.conversations))?.contains(last.id) == true
        else { return nil }
        return last
    }

    /// Chat, on the saved chat an answer last arrived in.
    func continueLastChat() {
        guard let last = lastChat else { return }
        conversations.show(last.id)
        showChat()
    }

    func toggleQuickBar() {
        prompt.toggle()
    }

    /// Chat, with its Welcome sheet on it.
    func showTour() {
        conversations.showingWallet = false
        conversations.showingTour = true
        chat.show()
    }

    /// Opens the unified Cloud & Funds view (Settings → Cloud & Funds → Overview).
    func showCloudAndFunds() {
        settingsSelection.cloudProvider = .wallets
        settingsSelection.pane = .privateCloud
        settings.show()
    }

    /// Opens the unified Cloud & Funds view (eliminating the duplicated Funds vs Cloud hierarchy).
    func showFunds() {
        showCloudAndFunds()
    }

    func showAgents() {
        showSettings(on: .connectedApps)
    }

    func showDetails() {
        showGeneralSettings(.status)
    }

    func showLocalWorkspace() {
        localWorkspace.show()
    }

    func showActivityDashboard() {
        localWorkspaceSelection.page = .activity
        localWorkspace.show()
    }

    func showSettings() {
        settings.show()
    }

    func showCredits() {
        credits.show()
    }

    func showShieldedWallet() {
        #if CLOAK_SHIELDED_WALLET_DEV
        ShieldedWallet.shared.open()
        #endif
        shieldedWallet.show()
    }

    /// Settings, on `pane`.
    func showSettings(on pane: SettingsView.Pane) {
        if pane == .general {
            settingsSelection.generalTab = .preferences
        } else if pane == .llama {
            settingsSelection.localTab = .models
        }
        settingsSelection.pane = pane
        settings.show()
    }

    /// Opens Settings → Connected Apps and immediately highlights/opens the given request.
    func inspectDoorRequest(_ id: UUID) {
        settingsSelection.pendingInspectRequestID = id
        showSettings(on: .connectedApps)
    }

    /// Opens a fresh Local chat pre-filled with `draft` (e.g. from Offline Voice Notes).
    func openLocalChatWithDraft(_ draft: String) {
        openNewChat(mode: .llama)
        conversations.compose(draft)
        showChat()
    }

    /// Opens Library → Voice & Media directly.
    func showVoiceNotes() {
        localWorkspaceSelection.page = .voiceNotes
        localWorkspace.show()
    }

    /// Settings, on General with a specific sub-tab selected.
    func showGeneralSettings(_ tab: SettingsView.GeneralSubTab) {
        settingsSelection.generalTab = tab
        settingsSelection.pane = .general
        settings.show()
    }

    /// Opens Local Models engine room (`.models`) or routes local data sub-tabs cleanly
    /// into the unified Library window.
    func showLocalModelsSettings(_ tab: SettingsView.LocalSubTab) {
        switch tab {
        case .models:
            settingsSelection.localTab = .models
            settingsSelection.pane = .llama
            settings.show()
        case .voiceNotes:
            localWorkspaceSelection.page = .voiceNotes
            localWorkspace.show()
        case .localAccess:
            localWorkspaceSelection.page = .localAccess
            localWorkspace.show()
        case .projects:
            localWorkspaceSelection.page = .memoryProjects
            localWorkspace.show()
        case .offlineData:
            localWorkspaceSelection.page = .datasets
            localWorkspace.show()
        }
    }

    /// Settings, on Private Cloud with `provider` selected.
    func showPrivateCloudSettings(_ provider: SettingsView.CloudProviderTab) {
        settingsSelection.cloudProvider = provider
        settingsSelection.pane = .privateCloud
        settings.show()
    }
}
