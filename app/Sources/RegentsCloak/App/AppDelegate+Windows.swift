import AppKit
import CloakChat

/// Showing the app's windows, panes and chats.
extension AppDelegate {
    func openNewChat(mode: Chat.Kind?) {
        if let mode {
            let resolved: Chat.Kind = conversations.isModeAllowed(mode) ? mode : .llama
            if conversations.isOpen { conversations.selectMode(resolved) } else { conversations.kind = resolved }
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

    var lastChat: (id: UUID, at: Date)? {
        guard let last = AppSettings.standard.lastChat,
              (try? ConversationStore.ids(in: Launch.layout.conversations))?.contains(last.id) == true else { return nil }
        return last
    }

    func continueLastChat() {
        guard let last = lastChat else { return }
        conversations.show(last.id)
        showChat()
    }

    func toggleQuickBar() { prompt.toggle() }

    func showTour() {
        conversations.showingWallet = false
        conversations.showingTour = true
        chat.show()
    }

    func showCloudAndFunds() {
        settingsSelection.cloudProvider = .wallets
        settingsSelection.pane = .privateCloud
        settings.show()
    }

    func showFunds() { showCloudAndFunds() }
    func showAgents() { showSettings(on: .connectedApps) }
    func showFirewallRules() { ArrivalCueStore.shared.pulse(.firewallRules); showSettings(on: .connectedApps) }
    func showAdvancedPortSettings() { ArrivalCueStore.shared.pulse(.advancedPort); showGeneralSettings(.advanced) }
    func showDetails() { showGeneralSettings(.status) }
    func showLocalWorkspace() { localWorkspace.show() }
    func showLocalWorkspace(page: LocalWorkspaceView.Page) { localWorkspaceSelection.page = page; localWorkspace.show() }
    func showPermissions() { localWorkspaceSelection.page = .permissions; localWorkspace.show() }
    func showActivityDashboard() { localWorkspaceSelection.page = .activity; localWorkspace.show() }
    func showSettings() { settings.show() }
    func showCredits() { credits.show() }

    func showShieldedWallet() {
        if AppSettings.standard.anonFundsTermsAccepted {
            ShieldedWallet.shared.setStandaloneOpen(true)
        }
        shieldedWallet.show()
    }

    func showSettings(on pane: SettingsView.Pane) {
        if pane == .general { settingsSelection.generalTab = .preferences }
        else if pane == .llama { settingsSelection.localTab = .models }
        settingsSelection.pane = pane
        settings.show()
    }

    func inspectDoorRequest(_ id: UUID) {
        settingsSelection.pendingInspectRequestID = id
        showSettings(on: .connectedApps)
    }

    func openLocalChatWithDraft(_ draft: String) {
        openNewChat(mode: .llama)
        conversations.compose(draft)
        showChat()
    }

    func showVoiceNotes() {
        localWorkspaceSelection.page = .voiceNotes
        localWorkspace.show()
    }

    func showGeneralSettings(_ tab: SettingsView.GeneralSubTab) {
        settingsSelection.generalTab = tab
        settingsSelection.pane = .general
        settings.show()
    }

    func showLocalModelsSettings(_ tab: SettingsView.LocalSubTab) {
        switch tab {
        case .models: settingsSelection.localTab = .models; settingsSelection.pane = .llama; settings.show()
        case .voiceNotes: localWorkspaceSelection.page = .voiceNotes; localWorkspace.show()
        case .localAccess: localWorkspaceSelection.page = .localAccess; localWorkspace.show()
        case .projects: localWorkspaceSelection.page = .memoryProjects; localWorkspace.show()
        case .offlineData: localWorkspaceSelection.page = .datasets; localWorkspace.show()
        }
    }

    func showPrivateCloudSettings(_ provider: SettingsView.CloudProviderTab) {
        settingsSelection.cloudProvider = provider
        settingsSelection.pane = .privateCloud
        settings.show()
    }
}
