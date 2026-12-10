import AppKit
import CloakChat
import CloakControl

/// Routing all app destinations cleanly into the single Main Window, the small
/// native Settings window (⌘,), and the optional single-conversation Pop-Out Chat.
extension AppDelegate {
    func showMainWindow() { mainWindow.show() }

    func showMain(sphere: CloakSphere, returnTo: CloakReturnLink? = nil) {
        mainSelection.navigate(to: sphere, returnTo: returnTo)
        mainWindow.show()
    }

    func openNewChat(mode: Chat.Kind?) {
        if let mode {
            let resolved: Chat.Kind = conversations.isModeAllowed(mode) ? mode : .llama
            if conversations.isOpen { conversations.selectMode(resolved) } else { conversations.kind = resolved }
        } else {
            conversations.newConversation(choosingModel: true)
        }
        showMain(sphere: .chat)
        menuBarIndicator.hasUnreadAnswer = false
        publishWidgetSnapshot()
    }

    func showChat() {
        menuBarIndicator.hasUnreadAnswer = false
        if let popped = mainSelection.poppedOutConversationID, conversations.selection == popped, popoutChat.isVisible {
            popoutChat.show()
        } else {
            showMain(sphere: .chat)
        }
    }

    func popOutConversation(_ id: UUID) {
        conversations.show(id)
        mainSelection.nav.popOutConversation(id)
        popoutChat.show()
    }

    func focusPoppedOutConversation() {
        guard let id = mainSelection.poppedOutConversationID else { showChat(); return }
        conversations.show(id)
        popoutChat.show()
    }

    func dockPoppedOutConversation() {
        let returning = mainSelection.nav.dockConversation()
        popoutChat.close()
        if let returning { conversations.show(returning) }
        showMain(sphere: .chat)
    }

    func handleConversationDeleted(_ id: UUID) {
        if mainSelection.nav.handleDeletedConversation(id) {
            popoutChat.close()
        }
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
        showMain(sphere: .chat)
    }

    func showCloudAndFunds() {
        settingsSelection.cloudProvider = .wallets
        showMain(sphere: .cloudAndCredits)
    }

    func showCloudAndFunds(returnTo: CloakReturnLink?) {
        settingsSelection.cloudProvider = .wallets
        showMain(sphere: .cloudAndCredits, returnTo: returnTo)
    }

    func showFunds() { showCloudAndFunds() }

    func showAgents() {
        mainSelection.connectedAppsTab = .apps
        showMain(sphere: .connectedApps)
    }

    func showFirewallRules() {
        ArrivalCueStore.shared.pulse(.firewallRules)
        mainSelection.connectedAppsTab = .apps
        showMain(sphere: .connectedApps)
    }

    func showPermissions() {
        mainSelection.connectedAppsTab = .permissions
        showMain(sphere: .connectedApps)
    }

    func showActivityDashboard() {
        mainSelection.connectedAppsTab = .activity
        showMain(sphere: .connectedApps)
    }

    func showAdvancedPortSettings() {
        ArrivalCueStore.shared.pulse(.advancedPort)
        showGeneralSettings(.advanced)
    }

    func showDetails() { showGeneralSettings(.status) }

    func openLocalModels(returnTo: CloakReturnLink? = nil) {
        localWorkspaceSelection.page = .models
        showMain(sphere: .local, returnTo: returnTo)
    }

    func showLocalWorkspace() {
        showMain(sphere: .local)
    }

    func showLocalWorkspace(page: LocalWorkspaceView.Page, returnTo: CloakReturnLink? = nil) {
        localWorkspaceSelection.page = page
        showMain(sphere: .local, returnTo: returnTo)
    }

    func showLocalWork(tab: LocalWorkTab? = nil) {
        if let tab, tab != .antseed { mainSelection.localWorkTab = tab }
        showMain(sphere: .localWork)
    }

    func showSettings() { settings.show() }

    func showCredits() {
        mainWindow.show()
        mainSelection.activeSheet = .credits
    }

    func showTrustProofs() {
        mainWindow.show()
        mainSelection.activeSheet = .trustProofs
    }

    func showShieldedWallet() {
        if AppSettings.standard.anonFundsTermsAccepted {
            ShieldedWallet.shared.setPaneVisible(true)
        }
        showMain(sphere: .privateFunds)
    }

    func showSettings(on pane: SettingsView.Pane) {
        switch pane {
        case .general:
            settingsSelection.generalTab = .preferences
            settings.show()
        case .llama:
            openLocalModels()
        case .privateCloud:
            showCloudAndFunds()
        case .anonFunds:
            showShieldedWallet()
        case .connectedApps:
            showAgents()
        }
    }

    func inspectDoorRequest(_ id: UUID) {
        settingsSelection.pendingInspectRequestID = id
        showAgents()
    }

    func openLocalChatWithDraft(_ draft: String) {
        openNewChat(mode: .llama)
        conversations.compose(draft)
        showMain(sphere: .chat)
    }

    func showVoiceNotes() {
        showLocalWorkspace(page: .voiceNotes)
    }

    func showGeneralSettings(_ tab: SettingsView.GeneralSubTab) {
        settingsSelection.generalTab = tab
        settings.show()
    }

    func showUpdatesInSettings() {
        showGeneralSettings(.preferences)
        updates.checkInline()
    }

    func showLocalModelsSettings(_ tab: SettingsView.LocalSubTab) {
        switch tab {
        case .models: openLocalModels()
        case .voiceNotes: showLocalWorkspace(page: .voiceNotes)
        case .localAccess: showLocalWorkspace(page: .localAccess)
        case .projects: showLocalWorkspace(page: .memoryProjects)
        case .offlineData: showLocalWorkspace(page: .datasets)
        }
    }

    func showPrivateCloudSettings(_ provider: SettingsView.CloudProviderTab, returnTo: CloakReturnLink? = nil) {
        settingsSelection.cloudProvider = provider
        showMain(sphere: .cloudAndCredits, returnTo: returnTo)
    }
}
