import AppKit
import CloakChat
import CloakControl

/// Routing all app destinations cleanly into the Main Window, Settings (⌘,), and Pop-Out Chat.
extension AppDelegate {
    func showMainWindow() {
        if !mainWindow.isVisible && mainSelection.sphere == .chat { mainSelection.chatDrawerOpen = true }
        mainWindow.show()
    }
    func showMain(sphere: CloakSphere, returnTo: CloakReturnLink? = nil) {
        if sphere == .chat && (!mainWindow.isVisible || mainSelection.sphere != .chat) { mainSelection.openChat(returnTo: returnTo) }
        else { mainSelection.navigate(to: sphere, returnTo: returnTo) }
        mainWindow.show()
    }
    func openNewChat(mode: Chat.Kind?) {
        if let mode {
            let resolved: Chat.Kind = conversations.isModeAllowed(mode) ? mode : .llama
            if conversations.isOpen { conversations.selectMode(resolved) } else { conversations.kind = resolved }
        } else { conversations.newConversation(choosingModel: true) }
        mainSelection.openChat(); mainWindow.show(); menuBarIndicator.hasUnreadAnswer = false; publishWidgetSnapshot()
    }

    func openProviderChat(_ provider: PayProvider, model: String? = nil) {
        let chat = conversations
        Task { @MainActor in
            if !chat.isOpen { await chat.open() }
            guard chat.isOpen, chat.isModeAllowed(.token) else { return }
            if let model, !model.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty, provider.isCompat {
                chat.settings.setCompatModel(model, for: provider)
            }
            chat.showingWallet = false
            chat.newConversation()
            chat.selectPayProvider(provider)
            chat.kind = .token
            chat.agentOn = false
            showChat()
        }
    }
    func showChat() {
        menuBarIndicator.hasUnreadAnswer = false
        if let popped = mainSelection.poppedOutConversationID, conversations.selection == popped, popoutChat.isVisible { popoutChat.show() }
        else { mainSelection.openChat(); mainWindow.show() }
    }
    func popOutConversation(_ id: UUID) { conversations.show(id); mainSelection.nav.popOutConversation(id); popoutChat.show() }
    func focusPoppedOutConversation() { guard let id = mainSelection.poppedOutConversationID else { showChat(); return }; conversations.show(id); popoutChat.show() }
    func dockPoppedOutConversation() { let r = mainSelection.nav.dockConversation(); popoutChat.close(); if let r { conversations.show(r) }; showMain(sphere: .chat) }
    func handleConversationDeleted(_ id: UUID) { if mainSelection.nav.handleDeletedConversation(id) { popoutChat.close() } }
    var lastChat: (id: UUID, at: Date)? {
        guard let last = AppSettings.standard.lastChat, (try? ConversationStore.ids(in: Launch.layout.conversations))?.contains(last.id) == true else { return nil }
        return last
    }
    func continueLastChat() { guard let last = lastChat else { return }; conversations.show(last.id); showChat() }
    func toggleQuickBar() { prompt.toggle() }
    func showTour() {
        conversations.showingWallet = false
        conversations.tourStartsInBeginnerMode = false
        conversations.showingTour = true
        showMain(sphere: .chat)
    }
    func showBeginnerMode() {
        conversations.showingWallet = false
        conversations.tourStartsInBeginnerMode = true
        conversations.showingTour = true
        showMain(sphere: .chat)
    }
    func showCloudAndFunds() { settingsSelection.cloudProvider = .wallets; showMain(sphere: .cloudAndCredits) }
    func showCloudAndFunds(returnTo: CloakReturnLink?) { settingsSelection.cloudProvider = .wallets; showMain(sphere: .cloudAndCredits, returnTo: returnTo) }
    func showFunds() { showCloudAndFunds() }
    func showAgents() { mainSelection.connectedAppsTab = .apps; showMain(sphere: .connectedApps) }
    func showFirewallRules() { ArrivalCueStore.shared.pulse(.firewallRules); mainSelection.connectedAppsTab = .apps; showMain(sphere: .connectedApps) }
    func showPermissions() { mainSelection.connectedAppsTab = .permissions; showMain(sphere: .connectedApps) }
    func showActivityDashboard() { mainSelection.connectedAppsTab = .activity; showMain(sphere: .connectedApps) }
    func showAdvancedPortSettings() { ArrivalCueStore.shared.pulse(.advancedPort); showGeneralSettings(.developer) }
    func showDetails() { showGeneralSettings(.status) }
    func openLocalModels(returnTo: CloakReturnLink? = nil) { localWorkspaceSelection.page = .models; showMain(sphere: .local, returnTo: returnTo) }
    func showLocalWorkspace() { showMain(sphere: .local) }
    func showLocalWorkspace(page: LocalWorkspaceView.Page, returnTo: CloakReturnLink? = nil) { localWorkspaceSelection.page = page; showMain(sphere: .local, returnTo: returnTo) }
    func showLocalWork(tab: LocalWorkTab? = nil) { if let tab { mainSelection.localWorkTab = tab }; showMain(sphere: .localWork) }
    func showRegents(slug: String? = nil) {
        if let slug, !slug.isEmpty {
            mainSelection.regentsSlug = slug == "today" ? "gallery" : slug
        }
        showMain(sphere: .regents)
    }
    func showSettings() { settings.show() }
    func showCredits() { mainWindow.show(); mainSelection.activeSheet = .credits }
    func showTrustProofs() { mainWindow.show(); mainSelection.activeSheet = .trustProofs }
    func showShieldedWallet() { showShieldedWallet(rail: nil) }
    func showShieldedWallet(rail: PrivateFundsRail?, tab: ShieldedWalletTab? = nil) {
        mainSelection.navigate(to: .privateFunds, privateRail: rail ?? .defaultRail)
        mainSelection.requestedEVMTab = tab
        mainWindow.show()
        PrivateFundsLifecycle.shared.handleSphereChange(
            sphere: .privateFunds,
            activeRail: mainSelection.privateRail,
            termsAccepted: AppSettings.standard.anonFundsTermsAccepted
        )
    }
    func showSettings(on pane: SettingsView.Pane) {
        switch pane {
        case .general: settingsSelection.generalTab = .preferences; settings.show()
        case .llama: openLocalModels()
        case .privateCloud: showCloudAndFunds()
        case .anonFunds: showShieldedWallet()
        case .connectedApps: showAgents()
        }
    }
    func inspectDoorRequest(_ id: UUID) { settingsSelection.pendingInspectRequestID = id; showAgents() }
    func openLocalChatWithDraft(_ draft: String, attachments: [URL] = [], onFailure: (() -> Void)? = nil) {
        let chat = conversations
        if chat.isOpen {
            pendingDraftTask = nil
            chat.pendingIsolatedDraft = nil
            chat.composeIsolated(draft)
            if !attachments.isEmpty { chat.attachLocalFiles(attachments) }
            showMain(sphere: .chat)
        } else {
            chat.pendingIsolatedDraft = (draft, onFailure)
            showMain(sphere: .chat)
            if pendingDraftTask == nil {
                pendingDraftTask = Task { @MainActor [weak self] in
                    defer { self?.pendingDraftTask = nil }
                    await chat.open()
                    if !attachments.isEmpty && chat.isOpen { chat.attachLocalFiles(attachments) }
                }
            }
        }
    }
    func openTaskmarketDraft(_ conversation: Conversation) {
        let chat = conversations
        if chat.selection == nil && (!Chat.isBlank(chat.draft) || !chat.localAttachments.isEmpty) { chat.newConversation() }
        chat.conversations.insert(conversation, at: 0)
        // A late preparation must not interrupt another editor or cancel a file read.
        if mainSelection.sphere == .localWork && mainSelection.localWorkTab == .taskmarket &&
            !chat.attachingLocalFiles && !chat.voice.isListening && !popoutChat.isVisibleAndKey {
            chat.selection = conversation.id
            showMain(sphere: .chat)
        }
    }
    func showVoiceNotes() { showLocalWorkspace(page: .voiceNotes) }
    func showGeneralSettings(_ tab: SettingsView.GeneralSubTab) { settingsSelection.generalTab = tab; settings.show() }
    func showUpdatesInSettings() {
        settingsSelection.pendingUpdatesScroll = UUID()
        showGeneralSettings(.preferences)
        updates.checkInline()
    }
    func showLocalModelsSettings(_ tab: SettingsView.LocalSubTab) {
        switch tab {
        case .models: openLocalModels(); case .voiceNotes: showLocalWorkspace(page: .voiceNotes)
        case .localAccess: showLocalWorkspace(page: .localAccess); case .projects: showLocalWorkspace(page: .memoryProjects)
        case .offlineData: showLocalWorkspace(page: .datasets)
        }
    }
    func showPrivateCloudSettings(_ provider: SettingsView.CloudProviderTab, returnTo: CloakReturnLink? = nil) {
        settingsSelection.cloudProvider = provider; showMain(sphere: .cloudAndCredits, returnTo: returnTo)
    }
}
