import AppKit
import CloakChat
import CloakControl
import CloakSupervisor
import SwiftUI

struct ChatView: View {
    @Bindable var chat: Chat; @Bindable var selection: MainWindowSelection
    let showDetails, showAgents, showNearSettings, showLlamaSettings, showLocalAccessSettings: () -> Void
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    static func handleChatKeyEquivalent(_ event: NSEvent, chat: Chat, fixedConversationID: UUID? = nil) -> Bool {
        let flags = event.modifierFlags.intersection(.deviceIndependentFlagsMask), isPopout = fixedConversationID != nil
        if flags == [.command, .shift], event.keyCode == 51 || event.keyCode == 117 { chat.requestDeleteSelected(conversationID: fixedConversationID, inPopout: isPopout); return true }
        if flags == [.command, .shift], event.charactersIgnoringModifiers?.lowercased() == "d" {
            guard chat.isOpen, chat.selected != nil else { return false }
            chat.voice.toggleDictation(currentDraft: { chat.draft }) { chat.draft = $0 }; return true
        }
        guard flags == .command, let key = event.charactersIgnoringModifiers else { return false }
        switch key {
        case "n" where chat.isOpen: chat.newConversation(choosingModel: true); if isPopout, let id = chat.selection { AppDelegate.current?.mainSelection.poppedOutConversationID = id }; return true
        case "1": chat.selectMode(.llama, inPopout: isPopout); return true; case "2": chat.selectMode(.near, inPopout: isPopout); return true
        case "3": chat.selectMode(.token, inPopout: isPopout); return true; case "4": chat.selectMode(.v, inPopout: isPopout); return true
        case "/": chat.showingTour = true; return true; case "f": chat.searchFocus += 1; return true; default: return false
        }
    }

    static func popoutWindow(_ chat: Chat, selection: MainWindowSelection, prompt: QuickPrompt, showDetails: @escaping () -> Void, showAgents: @escaping () -> Void, showNearSettings: @escaping () -> Void, showLlamaSettings: @escaping () -> Void, showLocalAccessSettings: @escaping () -> Void = {}) -> NSWindow {
        let window = ClosingWindow(contentRect: .zero, styleMask: [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView], backing: .buffered, defer: false)
        window.title = "Chat"; window.titleVisibility = .hidden; window.titlebarAppearsTransparent = true; window.closesOnEscape = false
        window.onKeyEquivalent = { event in
            let flags = event.modifierFlags.intersection(.deviceIndependentFlagsMask)
            if flags == [.command, .shift], event.charactersIgnoringModifiers?.lowercased() == "p" { AppDelegate.current?.dockPoppedOutConversation(); return true }
            return handleChatKeyEquivalent(event, chat: chat, fixedConversationID: selection.poppedOutConversationID)
        }
        let root = PopoutConversationView(chat: chat, selection: selection, showDetails: showDetails, showAgents: showAgents, showNearSettings: showNearSettings, showLlamaSettings: showLlamaSettings, showLocalAccessSettings: showLocalAccessSettings).environment(prompt)
        let content = NSHostingController(rootView: root); content.sizingOptions = []; window.contentViewController = content
        window.enforceMinimumContentSize(NSSize(width: CloakWindowMinSize.popoutChatWidth, height: CloakWindowMinSize.popoutChatHeight))
        window.setContentSize(NSSize(width: CloakWindowMinSize.popoutChatDefaultWidth, height: CloakWindowMinSize.popoutChatDefaultHeight))
        window.setFrameAutosaveName("sh.regents.cloak.window.chat.popout.v1"); return window
    }

    var body: some View {
        HStack(spacing: 0) {
            if selection.chatDrawerOpen {
                Sidebar(chat: chat, poppedOutConversationID: selection.poppedOutConversationID) { AppDelegate.current?.popOutConversation($0) }
                    .frame(width: chat.settings.paneDensity == .compact ? 208 : 232).frame(maxHeight: .infinity)
                    .background { if chat.settings.interfaceStyle == .glass { Rectangle().fill(.ultraThinMaterial) } else { Color(nsColor: .windowBackgroundColor) } }
                    .transition(.move(edge: .leading).combined(with: .opacity)); Divider()
            }
            if let popped = selection.poppedOutConversationID, popped == chat.selection {
                ConversationPoppedOutCard(
                    title: chat.conversations.first(where: { $0.id == popped })?.title ?? "Conversation",
                    onFocus: { AppDelegate.current?.focusPoppedOutConversation() }, onReturn: { AppDelegate.current?.dockPoppedOutConversation() }, onToggleDrawer: { selection.toggleChatDrawer() }
                )
            } else {
                ChatDetailPane(chat: chat, selection: selection, fixedConversationID: nil, isPopout: false, showDetails: showDetails, showAgents: showAgents, showNearSettings: showNearSettings, showLlamaSettings: showLlamaSettings, showLocalAccessSettings: showLocalAccessSettings)
            }
        }
        .animation(reduceMotion ? nil : .snappy(duration: 0.2), value: selection.chatDrawerOpen).frame(maxWidth: .infinity, maxHeight: .infinity).task { await chat.open() }
        .sheet(item: $chat.exportingTraceConversation) { conv in LocalDataRecipeSheet(settings: chat.settings, initialConversations: [conv], onClose: { chat.exportingTraceConversation = nil }) }
        .alert("Switch provider", isPresented: Binding(get: { chat.pendingProviderSwitch != nil && selection.poppedOutConversationID != chat.selection }, set: { if !$0 { chat.cancelProviderSwitch() } }), presenting: chat.pendingProviderSwitch) { _ in
            Button("New Chat") { chat.confirmProviderSwitchNewThread() }; Button("Send All") { chat.confirmProviderSwitchSendContext() }; Button("Cancel", role: .cancel) { chat.cancelProviderSwitch() }
        } message: { p in Text("This chat has \(p.priorTurnCount == 1 ? "1 earlier message" : "\(p.priorTurnCount) earlier messages") from \(p.from.shortTitle). Send them to \(p.to.shortTitle) too, or start a new chat there with only this message.") }
        .confirmationDialog(chat.pendingDelete?.unreadable == true ? "Delete unreadable chat?" : "Delete chat", isPresented: Binding(get: { chat.pendingDelete?.inPopout == false }, set: { if !$0 { chat.pendingDelete = nil } }), presenting: chat.pendingDelete) { _ in Button("Delete", role: .destructive) { chat.confirmPendingDelete() } } message: { d in Text(d.unreadable ? "The unreadable file is removed from this Mac and can't be brought back." : "It's removed from this Mac and can't be brought back.") }
    }
}

/// Focused single-conversation pop-out window.
struct PopoutConversationView: View {
    @Bindable var chat: Chat; @Bindable var selection: MainWindowSelection
    let showDetails, showAgents, showNearSettings, showLlamaSettings, showLocalAccessSettings: () -> Void
    var body: some View {
        ChatDetailPane(chat: chat, selection: selection, fixedConversationID: selection.poppedOutConversationID, isPopout: true, showDetails: showDetails, showAgents: showAgents, showNearSettings: showNearSettings, showLlamaSettings: showLlamaSettings, showLocalAccessSettings: showLocalAccessSettings)
            .cloakThemeSurface(chat.settings).frame(minWidth: CloakWindowMinSize.popoutChatWidth, minHeight: CloakWindowMinSize.popoutChatHeight).frame(maxWidth: .infinity, maxHeight: .infinity).task { await chat.open() }
            .alert("Switch provider", isPresented: Binding(get: { chat.pendingProviderSwitch != nil && selection.poppedOutConversationID == chat.selection }, set: { if !$0 { chat.cancelProviderSwitch() } }), presenting: chat.pendingProviderSwitch) { _ in
                Button("New Chat") { chat.confirmProviderSwitchNewThread() }; Button("Send All") { chat.confirmProviderSwitchSendContext() }; Button("Cancel", role: .cancel) { chat.cancelProviderSwitch() }
            } message: { p in Text("This chat has \(p.priorTurnCount == 1 ? "1 earlier message" : "\(p.priorTurnCount) earlier messages") from \(p.from.shortTitle). Send them to \(p.to.shortTitle) too, or start a new chat there with only this message.") }
            .confirmationDialog(chat.pendingDelete?.unreadable == true ? "Delete unreadable chat?" : "Delete chat", isPresented: Binding(get: { chat.pendingDelete?.inPopout == true }, set: { if !$0 { chat.pendingDelete = nil } }), presenting: chat.pendingDelete) { _ in Button("Delete", role: .destructive) { chat.confirmPendingDelete() } } message: { d in Text(d.unreadable ? "The unreadable file is removed from this Mac and can't be brought back." : "It's removed from this Mac and can't be brought back.") }
    }
}

private struct ConversationPoppedOutCard: View {
    let title: String; let onFocus, onReturn, onToggleDrawer: () -> Void
    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 8) {
                Button(action: onToggleDrawer) { Image(systemName: "sidebar.left").font(.body).frame(width: 26, height: 26) }
                    .buttonStyle(.tactile(cornerRadius: 6, pressScale: 0.93)).tip("Toggle Conversation Sidebar (⌘⌥S)").accessibilityLabel("Toggle Conversation Sidebar")
                Text(title).font(.headline).lineLimit(1); Spacer()
            }.padding(.horizontal, 14).padding(.vertical, 10)
            Divider()
            ContentUnavailableView { Label("Open in Separate Window", systemImage: "rectangle.portrait.and.arrow.right") } description: {
                Text("“\(title)” is popped out so you can keep talking alongside other work. Your draft, attachments, and model stay in sync.")
            } actions: { HStack(spacing: 10) { Button("Focus Window", action: onFocus).buttonStyle(.cloakProminent); Button("Return to Main Window", action: onReturn) } }.frame(maxWidth: .infinity, maxHeight: .infinity)
        }.background(Color(nsColor: .windowBackgroundColor))
    }
}

private struct ChatDetailPane: View {
    @Bindable var chat: Chat; @Bindable var selection: MainWindowSelection; let fixedConversationID: UUID?; let isPopout: Bool
    let showDetails, showAgents, showNearSettings, showLlamaSettings, showLocalAccessSettings: () -> Void
    private enum LocalSheet: String { case phone, codingAgentQuickstart }
    private enum ActiveSheet: Identifiable {
        case wallet, tour, phone, codingAgentQuickstart, cloudReview(Chat.CloudReviewSession), sentReceipt(SentCloudReceipt), cloudContinuation(Chat.PendingCloudContinuation), paranoidConsultation(Chat.PendingParanoidConsultation)
        var id: String {
            switch self {
            case .wallet: "wallet"; case .tour: "tour"; case .phone: "phone"; case .codingAgentQuickstart: "coding-agent-quickstart"
            case .cloudReview(let s): "cloud-review-\(s.id.uuidString)"; case .sentReceipt(let r): "sent-receipt-\(r.id.uuidString)"; case .cloudContinuation(let p): "cloud-continuation-\(p.id.uuidString)"
            case .paranoidConsultation(let c): "paranoid-consultation-\(c.id.uuidString)"
            }
        }
    }

    private enum ChatWorkspaceTab: String, CaseIterable { case chat, agent }
    @State private var localSheet: LocalSheet?
    @State private var deferredLocalSheet: LocalSheet?
    @State private var deletingUnreadable: UUID?
    @State private var nearTab: NearGatewayTab = .chat
    @State private var retryingKeychain = false
    @State private var workspaceTab: ChatWorkspaceTab = .chat
    @State private var localProject = false

    private var activeConversation: Conversation? { fixedConversationID.flatMap { id in chat.conversations.first { $0.id == id } } ?? chat.selected }
    private var kind: Chat.Kind { activeConversation.map(chat.kind(of:)) ?? .llama }
    private var ownsGlobalSheets: Bool { isPopout ? (selection.poppedOutConversationID == chat.selection) : (selection.poppedOutConversationID != chat.selection) }
    private func ownsConversation(_ id: UUID) -> Bool { isPopout ? (fixedConversationID == id) : (selection.poppedOutConversationID != id) }
    private func ownsReceipt(_ receipt: SentCloudReceipt) -> Bool {
        if let ownerID = chat.conversations.first(where: { $0.turns.contains(where: { $0.id == receipt.turnID }) })?.id { return ownsConversation(ownerID) }
        return ownsGlobalSheets
    }

    private var currentActiveSheet: ActiveSheet? {
        if let consultation = chat.pendingParanoidConsultation, ownsConversation(consultation.sourceConversationID) { return .paranoidConsultation(consultation) }
        if let pending = chat.pendingCloudContinuation, ownsConversation(pending.sourceConversationID) { return .cloudContinuation(pending) }
        if let review = chat.reviewingCloudRequest, ownsConversation(review.prepared.conversationID) { return .cloudReview(review) }
        if let receipt = chat.inspectingSentReceipt, ownsReceipt(receipt) { return .sentReceipt(receipt) }
        if ownsGlobalSheets && chat.showingWallet { return .wallet }; if ownsGlobalSheets && chat.showingTour { return .tour }
        if let local = localSheet { return local == .phone ? .phone : .codingAgentQuickstart }
        return nil
    }

    private var activeSheetBinding: Binding<ActiveSheet?> {
        let presentedID = currentActiveSheet?.id
        return Binding(get: { currentActiveSheet }, set: { next in
            if next == nil { dismissSheet(presentedID) }
        })
    }

    private func dismissSheet(_ id: String?) {
        guard let dismissed = currentActiveSheet, dismissed.id == id else { return }
        switch dismissed {
        case .wallet:
            chat.showingWallet = false
            chat.requestedWalletTab = nil
        case .tour: chat.showingTour = false
        case .phone, .codingAgentQuickstart: localSheet = nil
        case .cloudReview:
            chat.reviewingCloudRequest = nil
            chat.cloudReviewStaleNotice = nil
        case .sentReceipt: chat.inspectingSentReceipt = nil
        case .cloudContinuation: chat.pendingCloudContinuation = nil
        case .paranoidConsultation: chat.pendingParanoidConsultation = nil
        }
    }

    private func openModeSettings() {
        let returnTo = CloakReturnLink(sphere: .chat, label: "Chat")
        switch kind {
        case .llama: AppDelegate.current?.openLocalModels(returnTo: returnTo); case .near: AppDelegate.current?.showPrivateCloudSettings(.near, returnTo: returnTo)
        case .token:
            AppDelegate.current?.showPrivateCloudSettings(chat.activePayProvider(for: activeConversation).cloudTab, returnTo: returnTo)
        case .v: AppDelegate.current?.showPrivateCloudSettings(.zkapi, returnTo: returnTo)
        }
    }

    var body: some View {
        VStack(spacing: 0) {
            GeometryReader { size in
                headerBar(compact: size.size.width < 700, wide: size.size.width >= 940)
            }
            .frame(height: 42)
            Divider()
            if !isPopout && workspaceTab == .agent {
                Picker("Agent workspace", selection: $localProject) {
                    Text("Connect apps").tag(false)
                    Text("Local project").tag(true)
                }
                .pickerStyle(.segmented)
                .labelsHidden()
                .frame(maxWidth: 340)
                .padding(.top, 12)
                if localProject {
                    AgentView(
                        chat: chat,
                        store: chat.projectAgent,
                        isVisible: selection.sphere == .chat,
                        showLlamaSettings: showLlamaSettings
                    )
                } else if let app = AppDelegate.current {
                    AgentsView(
                        door: app.door, supervisor: chat.supervisor, settings: chat.settings, download: chat.rewordingDownload,
                        openDoor: app.turnDoor, showDetails: showDetails, showDoorSettings: app.showAdvancedPortSettings,
                        showFunds: app.showCloudAndFunds, pendingInspectRequestID: .constant(nil), inChat: true
                    )
                    .formStyle(.grouped)
                    .scrollContentBackground(.hidden)
                    .frame(maxWidth: 820)
                }
            } else {
                if chat.isOpen, let conversation = activeConversation, !conversation.turns.isEmpty, kind != .llama {
                    ChatCosts(chat: chat, conversation: conversation)
                    Divider()
                }
                content.frame(minWidth: 0, maxWidth: .infinity, minHeight: 0, maxHeight: .infinity, alignment: .top)
            }
        }.frame(maxWidth: .infinity, maxHeight: .infinity)
            .onChange(of: chat.selection) { _, _ in workspaceTab = .chat }
            .sheet(item: activeSheetBinding, onDismiss: {
                if !chat.showingWallet { chat.requestedWalletTab = nil }
                if let deferred = deferredLocalSheet { deferredLocalSheet = nil; localSheet = deferred }
                if chat.pendingDraftReviewAfterContinuation { chat.pendingDraftReviewAfterContinuation = false; chat.openDraftCloudReview() }
            }) { sheet in
                switch sheet {
                case .wallet:
                    WalletView(wallet: chat.wallet, veniceMode: chat.veniceMode, surplusMode: chat.surplusMode, arcMode: chat.arcMode, payer: chat.payer, settings: chat.settings, nearMode: chat.nearMode, download: chat.rewordingDownload, kind: kind, tokens: activeConversation?.tokens, conversations: chat.conversations, spendReceipts: AppDelegate.current?.door.spendSnapshot.recentReceipts ?? [], loadAllSpendReceipts: { await AppDelegate.current?.door.allSpendReceipts() ?? [] }, initialTab: chat.requestedWalletTab, showDetails: showDetails, showNearSettings: showNearSettings)
                case .tour:
                    TourView(
                        chat: chat,
                        showConnectedApps: showAgents,
                        showPhonePairing: {
                            deferredLocalSheet = .phone
                            chat.showingTour = false
                        },
                        openNanocodeWorkspace: {
                            chat.showingTour = false
                            workspaceTab = .agent
                            localProject = true
                        },
                        showAgentQuickstart: {
                            deferredLocalSheet = .codingAgentQuickstart
                            chat.showingTour = false
                        }
                    )
                case .phone: PhoneHandoffView(chat: chat)
                case .codingAgentQuickstart: CodingAgentQuickstartSheet(settings: chat.settings, showConnectedApps: showAgents, showLiveTraffic: { AppDelegate.current?.showActivityDashboard() })
                case .cloudReview(let s):
                    // A pop-out can still deliver an action after another window replaces the review.
                    let owner = { currentActiveSheet?.id == sheet.id ? chat : nil }
                    CloudRequestReviewSheet(
                        prepared: s.prepared,
                        staleNotice: chat.cloudReviewStaleNotice,
                        requiresLocalRewrite: chat.requiresLocalRewrite(for: kind),
                        privateTerms: chat.settings.doorPrivacyPolicy.privateTerms,
                        spendPolicy: AppSettings.spendPolicy(in: .standard),
                        spendSnapshot: AppDelegate.current?.door.spendSnapshot ?? .empty,
                        onRefresh: { owner()?.refreshCloudReview() },
                        onEdit: { model in
                            if let chat = owner() {
                                dismissSheet(sheet.id)
                                chat.editBaseRequest(s.fromComposerDraft ? nil : s.prepared.turnID,
                                                     in: s.prepared.conversationID, model: model)
                            }
                        },
                        onApplyEditedQuestion: { edited in
                            if s.fromComposerDraft, let chat = owner(), chat.selection == s.prepared.conversationID,
                               chat.draft == s.draftSnapshot {
                                chat.draft = edited
                                chat.refreshCloudReview()
                            }
                        },
                        onSend: { owner()?.sendReviewedCloudRequest() },
                        onCancel: { dismissSheet(sheet.id) }
                    )
                case .sentReceipt(let r):
                    SentCloudReceiptSheet(receipt: chat.sentCloudReceipts[r.turnID] ?? r, onClose: { dismissSheet(sheet.id) })
                case .cloudContinuation(let pending):
                    CloudContinuationSheet(
                        chat: chat,
                        pending: pending,
                        showNearSettings: showNearSettings,
                        onCancel: { dismissSheet(sheet.id) }
                    )
                case .paranoidConsultation(let consultation):
                    ParanoidAbstractConsultationSheet(
                        consultation: consultation,
                        onEditDraft: { chat.updateParanoidConsultationDraft($0) },
                        onRemoveFact: { chat.removeFactFromParanoidConsultation(factID: $0) },
                        onSend: { chat.dispatchParanoidAbstractConsultation() },
                        onCancel: { dismissSheet(sheet.id) }
                    )
                }
            }
            .task(id: [
                "\(chat.supervisor.phase == .running)",
                "\(chat.settings.tokenTor)",
                chat.settings.payProvider.rawValue,
                chat.settings.boundlessRail.rawValue,
                "\(chat.settings.walletTermsAccepted)",
                chat.settings.effectiveSecurityProfile.rawValue,
                "\(chat.settings.offlineSessionEnforced)",
            ].joined(separator: "-")) {
                if chat.settings.payProvider == .boundless, chat.settings.effectiveSecurityProfile.allowsTokenInference,
                   !chat.settings.offlineSessionEnforced, chat.settings.walletTermsAccepted {
                    if chat.settings.boundlessRail == .tempo { await chat.wallet.refresh() }
                    else if let payments = chat.basePayments, payments.refusal == nil, payments.needsRefresh {
                        await payments.refresh()
                    }
                }
            }
    }

    private func headerBar(compact: Bool, wide: Bool) -> some View {
        HStack(spacing: compact ? 4 : 8) {
            if isPopout {
                Spacer().frame(width: 66)
                if !compact, let conv = activeConversation {
                    let title = conv.turns.isEmpty ? "New Chat" : conv.title
                    ViewThatFits(in: .horizontal) {
                        Text(title).font(.callout.weight(.semibold)).lineLimit(1).truncationMode(.tail).fixedSize().frame(maxWidth: 160, alignment: .leading).tip(title)
                        Text(title).font(.callout.weight(.semibold)).lineLimit(1).truncationMode(.tail).frame(width: 88, alignment: .leading).tip(title)
                        EmptyView()
                    }
                }
                if !compact, let project = chat.settings.activeProjectProfile {
                    ViewThatFits(in: .horizontal) {
                        HStack(spacing: 4) { Image(systemName: "folder").font(.caption2).accessibilityHidden(true); Text(project.name).font(.caption2.weight(.medium)).lineLimit(1).truncationMode(.tail) }
                            .fixedSize(horizontal: true, vertical: false).frame(maxWidth: 110).foregroundStyle(.secondary).padding(.horizontal, 7).padding(.vertical, 2).background(Color.primary.opacity(0.06), in: Capsule()).fixedSize().tip("Active project scope: \(project.name)")
                        Image(systemName: "folder").font(.caption2).foregroundStyle(.secondary).frame(width: 24, height: 22).background(Color.primary.opacity(0.06), in: Capsule()).fixedSize().tip("Active project scope: \(project.name)").accessibilityLabel("Active project: \(project.name)")
                    }
                }
            } else {
                CloakBackButton()
                Button { selection.toggleChatDrawer() } label: { Image(systemName: "sidebar.left").font(.body).foregroundStyle(selection.chatDrawerOpen ? Color.accentColor : .secondary).frame(width: 26, height: 26) }
                    .buttonStyle(.tactile(cornerRadius: 6, pressScale: 0.93)).fixedSize().tip(selection.chatDrawerOpen ? "Hide Conversation Sidebar (⌘⌥S)" : "Show Conversation Sidebar (⌘⌥S)").accessibilityLabel(selection.chatDrawerOpen ? "Hide Conversation Sidebar" : "Show Conversation Sidebar")
                workspaceModeSelector
            }
            if isPopout || workspaceTab == .chat {
                TitlebarModePill(
                    chat: chat,
                    kind: kind,
                    conversation: activeConversation,
                    isPopout: isPopout,
                    showLlamaSettings: showLlamaSettings,
                    showNearSettings: showNearSettings
                ).layoutPriority(1)
                if chat.isModeAllowed(kind) {
                    ChatProviderModelPicker(
                        chat: chat,
                        kind: kind,
                        isPopout: isPopout,
                        showLlamaSettings: showLlamaSettings
                    )
                    .fixedSize()
                    .boundlessTourAnchor(.chatBoundlessControls)
                }
            }
            Spacer(minLength: 4)
            if workspaceTab == .agent {
                AppRequestsSwitch(settings: chat.settings)
            } else if !isPopout {
                appsMenu(compact: compact)
            }
            NetworkTrafficSigil(compact: isPopout || compact)
            if workspaceTab == .chat && kind != .llama && chat.settings.effectiveSecurityProfile.allowsAnyCloud {
                let activePay = chat.activePayProvider(for: activeConversation)
                if !isPopout && !compact && kind == .token && (activePay == .boundless || activePay == .boundlessKey) {
                    BoundlessTourButton(compact: true)
                }
                WalletButton(chat: chat, v: kind == .v, compactPreferred: isPopout || compact)
            }
            if !isPopout && wide && workspaceTab == .chat {
                phonePairingHeaderButton
                CodingAgentQuickstartButton(completed: chat.settings.completedCodingAgentQuickstart) {
                    localSheet = .codingAgentQuickstart
                }.fixedSize()
            }
            if isPopout {
                ViewThatFits(in: .horizontal) {
                    Button { AppDelegate.current?.dockPoppedOutConversation() } label: { Label("Return", systemImage: "arrow.down.right.and.arrow.up.left").font(.caption.weight(.medium)).lineLimit(1).fixedSize(horizontal: true, vertical: false) }
                        .buttonStyle(.cloakPush).controlSize(.small).fixedSize().tip("Return this conversation to the Main Window (⌘⇧P)").accessibilityLabel("Return to Main Window")
                    Button { AppDelegate.current?.dockPoppedOutConversation() } label: { Image(systemName: "arrow.down.right.and.arrow.up.left").font(.body).frame(width: 26, height: 26) }
                        .buttonStyle(.tactile(cornerRadius: 6, pressScale: 0.93)).fixedSize().tip("Return this conversation to the Main Window (⌘⇧P)").accessibilityLabel("Return to Main Window")
                }
            } else if !compact && workspaceTab == .chat {
                if wide {
                    Button {
                        if let id = activeConversation?.id { AppDelegate.current?.popOutConversation(id) }
                    } label: {
                        Image(systemName: "rectangle.portrait.and.arrow.right")
                            .font(.body).frame(width: 26, height: 26)
                    }
                    .buttonStyle(.tactile(cornerRadius: 6, pressScale: 0.93))
                    .fixedSize()
                    .disabled(!chat.isOpen || activeConversation == nil)
                    .tip("Open Conversation in New Window (⌘⇧P)")
                    .accessibilityLabel("Open Conversation in New Window")
                }
                Button(action: openModeSettings) { Image(systemName: "slider.horizontal.3").font(.body).frame(width: 26, height: 26) }
                    .buttonStyle(.tactile(cornerRadius: 6, pressScale: 0.93)).fixedSize().tip(kind == .llama ? "Manage Local Models" : "Manage Cloud Models & Credits").accessibilityLabel("Model Settings")
            }
        }.padding(.horizontal, 12).frame(height: 42).background(.bar)
    }

    private func appsMenu(compact: Bool) -> some View {
        Menu {
            Toggle("Allow app requests", isOn: AppRequestsSwitch.enabled(in: chat.settings))
            Toggle("Incognito · Mask personal details", isOn: Bindable(chat.settings).doorMaskEntities)
            Button("Connect apps…") {
                localProject = false
                workspaceTab = .agent
            }
            Button("Pair a Regents agent…") { selection.activeSheet = .agents(nil) }
            if compact {
                Divider()
                Button(chat.phone.state.pending == nil ? "iPhone pairing…" : "Approve iPhone…") { localSheet = .phone }
                Button("Agent protection…") { localSheet = .codingAgentQuickstart }
                Button("Open conversation in new window") {
                    if let id = activeConversation?.id { AppDelegate.current?.popOutConversation(id) }
                }
                .disabled(!chat.isOpen || activeConversation == nil)
                Button("Model settings…", action: openModeSettings)
            }
        } label: {
            if compact {
                Image(systemName: "ellipsis.circle").accessibilityLabel("Apps and chat options")
            } else {
                Label("Apps", systemImage: "app.connected.to.app.below.fill")
            }
        }
        .menuStyle(.borderlessButton)
        .fixedSize()
        .help("Connect apps or pause their requests")
    }

    private var workspaceModeSelector: some View {
        HStack(spacing: 2) {
            ForEach(ChatWorkspaceTab.allCases, id: \.self) { tab in
                let active = workspaceTab == tab
                Button {
                    workspaceTab = tab
                } label: {
                    Text(tab == .chat ? "Chat" : "Agent")
                        .font(.caption.weight(active ? .semibold : .medium))
                        .foregroundStyle(active ? .primary : .secondary)
                        .padding(.horizontal, 9)
                        .padding(.vertical, 4)
                        .background(
                            RoundedRectangle(cornerRadius: 6, style: .continuous)
                                .fill(active ? Color(nsColor: .controlBackgroundColor) : .clear)
                        )
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier(tab == .chat ? "chat.tab.chat" : "chat.tab.agent")
                .accessibilityAddTraits(active ? .isSelected : [])
            }
        }
        .padding(2)
        .background(
            RoundedRectangle(cornerRadius: 8, style: .continuous)
                .fill(Color.primary.opacity(0.06))
        )
        .fixedSize()
    }

    @ViewBuilder private var phonePairingHeaderButton: some View {
        if let pairedName = chat.phone.state.name {
            Button { localSheet = .phone } label: { Image(systemName: "iphone").font(.body).foregroundStyle(.green).frame(width: 26, height: 26) }
                .buttonStyle(.tactile(cornerRadius: 6, pressScale: 0.93)).tip("Paired with \(pairedName) · Review chat handoff or sync .cloakvault").accessibilityLabel("iPhone paired: \(pairedName)")
        } else if chat.phone.state.pending != nil {
            Button { localSheet = .phone } label: { Label("Approve iPhone", systemImage: "iphone.badge.exclamationmark").font(.caption.weight(.medium)).lineLimit(1).fixedSize(horizontal: true, vertical: false) }
                .buttonStyle(.cloakProminent).tint(.orange).controlSize(.small).fixedSize().tip("An iPhone is waiting for your approval to pair with this Mac").accessibilityLabel("Approve pending iPhone pairing")
        } else {
            ViewThatFits(in: .horizontal) {
                Button { localSheet = .phone } label: { Label("Pair iPhone", systemImage: "iphone").font(.caption.weight(.medium)).lineLimit(1).fixedSize(horizontal: true, vertical: false) }
                    .buttonStyle(.cloakPush).controlSize(.small).fixedSize().tip("Pair Regents Mobile on iPhone over Wi-Fi or Tailscale (optional)").accessibilityLabel("Pair iPhone")
                Button { localSheet = .phone } label: { Image(systemName: "iphone").font(.body).frame(width: 26, height: 26) }
                    .buttonStyle(.tactile(cornerRadius: 6, pressScale: 0.93)).fixedSize().tip("Pair Regents Mobile on iPhone over Wi-Fi or Tailscale (optional)").accessibilityLabel("Pair iPhone")
            }
        }
    }

    @ViewBuilder private var content: some View {
        switch chat.access {
        case .unopened, .opening(again: false): ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity)
        case .missingKey:
            ContentUnavailableView { Label("Locked", systemImage: "lock") } description: { Text("The key to your saved chats is missing from this Mac's keychain. The chats are kept. Restore the key, then try again.") } actions: { Button("Try Again") { Task { await chat.open() } } }
        case .opening(again: true):
            ContentUnavailableView { Label("Can't open", systemImage: "lock") } description: { Text("Trying again…") } actions: { ProgressView().controlSize(.small).accessibilityLabel("Trying again") }
        case .failed(let again):
            ContentUnavailableView { Label("Can't open", systemImage: "lock") } description: {
                let reason: String = {
                    if let code = chat.keychainErrorStatus {
                        if code == errSecNoSuchKeychain { return "No login keychain is available (status \(code))." }
                        if code == errSecAuthFailed || code == errSecUserCanceled { return "macOS Keychain denied access (status \(code)). Unlock your login keychain, then press Try Again." }
                        return "macOS Keychain returned status \(code)."
                    }
                    return "The keychain may have said no."
                }()
                Text(again ? "Tried again, and your saved chats still couldn't be opened. \(reason)" : "Your saved chats couldn't be opened. \(reason)")
            } actions: {
                HStack(spacing: 8) {
                    Button("Try Again") { Task { await chat.open() } }.buttonStyle(.cloakProminent)
                    Button("Continue Without Saving") { chat.openWithoutKeychain() }
                    Button("Keychain Access…") { NSWorkspace.shared.open(URL(fileURLWithPath: "/System/Applications/Utilities/Keychain Access.app")) }
                }
            }
        case .open:
            if let conversation = activeConversation {
                VStack(spacing: 0) {
                    if chat.ephemeralSession {
                        HStack(spacing: 8) {
                            Image(systemName: "lock.slash").font(.caption).foregroundStyle(.orange).accessibilityHidden(true)
                            Text("Keychain unavailable — chatting in memory only. Existing saved chats remain untouched.").font(.caption).foregroundStyle(.secondary).lineLimit(2); Spacer(minLength: 6)
                            if retryingKeychain { ProgressView().controlSize(.mini) }
                            Button(retryingKeychain ? "Checking…" : "Retry Keychain") { retryingKeychain = true; Task { await chat.open(); retryingKeychain = false } }.controlSize(.mini).disabled(retryingKeychain).tip("Re-check macOS Keychain access to unlock saved chat history.")
                        }.padding(.horizontal, 14).padding(.vertical, 6).background(Color.orange.opacity(0.08)); Divider()
                    }
                    if kind == .near && !isPopout { NearGatewayTabBar(selection: $nearTab, chat: chat, showNearSettings: showNearSettings); Divider() }
                    if kind == .near && !isPopout && nearTab == .traces { NearGatewayTracesView(chat: chat, showNearSettings: showNearSettings) { if let id = $0 { chat.selection = id }; nearTab = .chat } }
                    else if kind == .near && !isPopout && nearTab == .insights { NearGatewayInsightsView(chat: chat, showNearSettings: showNearSettings, openChat: { if let id = $0 { chat.selection = id }; nearTab = .chat }, openTraces: { nearTab = .traces }) }
                    else {
                        Turns(chat: chat, conversation: conversation, showAgents: showAgents, showNearSettings: showNearSettings, showLlamaSettings: showLlamaSettings, showPhonePairing: { localSheet = .phone })
                        Divider()
                        Compose(chat: chat, fixedConversationID: fixedConversationID, showDetails: showDetails, showNearSettings: showNearSettings, showLlamaSettings: showLlamaSettings, showLocalAccessSettings: showLocalAccessSettings)
                    }
                }.background(Color(nsColor: .windowBackgroundColor)).onChange(of: kind) { _, next in if next != .near { nearTab = .chat } }.onChange(of: chat.selection) { _, _ in if nearTab != .chat { nearTab = .chat } }
            } else {
                ContentUnavailableView { Label("Can't open", systemImage: "lock") } description: { Text("This chat's file didn't open. It's kept as it is.") } actions: {
                    if let id = chat.selection, chat.unreadable.contains(id) { Button("Delete…", role: .destructive) { deletingUnreadable = id } }
                }.confirmationDialog("Delete chat", isPresented: Binding(get: { deletingUnreadable != nil }, set: { if !$0 { deletingUnreadable = nil } }), presenting: deletingUnreadable) { id in
                    Button("Delete", role: .destructive) { chat.deleteUnreadable(id) }
                } message: { _ in Text("The unreadable file is removed from this Mac and can't be brought back.") }
            }
        }
    }
}

private struct WalletButton: View {
    let chat: Chat; let v: Bool; var compactPreferred: Bool = false
    @ScaledMetric(relativeTo: .body) private var badgeSize: CGFloat = 8
    var body: some View { if v { TimelineView(.everyMinute) { button(at: $0.date) } } else { button(at: .now) } }
    @ViewBuilder private func icon(warning: (Color, String)?) -> some View {
        Image(systemName: "creditcard").overlay(alignment: .bottomTrailing) {
            if let (tint, _) = warning { Image(systemName: "exclamationmark.circle.fill").font(.system(size: badgeSize, weight: .bold)).foregroundStyle(tint).background(.background, in: .circle).offset(x: 3, y: 3) }
        }
    }
    private func button(at date: Date) -> some View {
        let warning: (Color, String)? = switch v ? chat.payer.band(at: date) : nil {
        case .near?: (.orange, "Expires \(chat.payer.expiry?.formatted(.dateTime.day().month()) ?? ""). Withdraw before then."); case .due?: (.red, "Expired. Withdraw now."); case .far?, nil: nil
        }
        let tipText = warning.map { "Cloud AI. \($0.1)" } ?? "Manage Cloud AI & balances"
        return ViewThatFits(in: .horizontal) {
            if !compactPreferred {
                Button { chat.showingWallet = true } label: { HStack(spacing: 5) { icon(warning: warning); Text("Credits").font(.caption.weight(.medium)).lineLimit(1) }.fixedSize(horizontal: true, vertical: false).padding(.horizontal, 6).padding(.vertical, 3) }
                    .buttonStyle(.tactile(cornerRadius: 6, pressScale: 0.96)).fixedSize().accessibilityLabel("Cloud AI").tip(tipText).accessibilityValue(warning?.1 ?? "").disabled(!chat.isOpen)
            }
            Button { chat.showingWallet = true } label: { icon(warning: warning).font(.body).frame(width: 26, height: 26) }
                .buttonStyle(.tactile(cornerRadius: 6, pressScale: 0.93)).fixedSize().accessibilityLabel("Cloud AI").tip(tipText).accessibilityValue(warning?.1 ?? "").disabled(!chat.isOpen)
        }
    }
}
