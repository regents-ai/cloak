import AppKit
import CloakControl
import CloakSupervisor
import SwiftUI

struct ChatView: View {
    @Bindable var chat: Chat
    let showDetails, showAgents, showNearSettings, showLlamaSettings, showLocalAccessSettings: () -> Void

    static func window(
        _ chat: Chat, prompt: QuickPrompt, showDetails: @escaping () -> Void, showAgents: @escaping () -> Void,
        showNearSettings: @escaping () -> Void, showLlamaSettings: @escaping () -> Void, showLocalAccessSettings: @escaping () -> Void = {}
    ) -> NSWindow {
        let window = ClosingWindow(contentRect: .zero, styleMask: [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView], backing: .buffered, defer: false)
        window.title = "Chat"; window.titleVisibility = .hidden; window.closesOnEscape = false
        window.onKeyEquivalent = { event in
            let flags = event.modifierFlags.intersection(.deviceIndependentFlagsMask)
            if flags == [.command, .shift], event.keyCode == 51 || event.keyCode == 117 { chat.deleteSelected(); return true }
            if flags == [.command, .shift], event.charactersIgnoringModifiers?.lowercased() == "d" {
                guard chat.isOpen, chat.selected != nil else { return false }
                chat.voice.toggleDictation(currentDraft: { chat.draft }) { chat.draft = $0 }; return true
            }
            guard flags == .command, let key = event.charactersIgnoringModifiers else { return false }
            switch key {
            case "n" where chat.isOpen: chat.newConversation(choosingModel: true); return true
            case "1": chat.selectMode(.llama); return true
            case "2": chat.selectMode(.near); return true
            case "3": chat.selectMode(.token); return true
            case "4": chat.selectMode(.v); return true
            case "/": chat.showingTour = true; return true
            case "f": chat.searchFocus += 1; return true
            default: return false
            }
        }
        let content = NSHostingController(rootView: ChatView(chat: chat, showDetails: showDetails, showAgents: showAgents, showNearSettings: showNearSettings, showLlamaSettings: showLlamaSettings, showLocalAccessSettings: showLocalAccessSettings).environment(prompt))
        content.sceneBridgingOptions = [.toolbars]; content.sizingOptions = []
        window.contentViewController = content; window.contentMinSize = NSSize(width: 640, height: 460)
        window.setContentSize(NSSize(width: 980, height: 660)); window.setFrameAutosaveName("sh.regents.cloak.window.chat")
        return window
    }

    var body: some View {
        NavigationSplitView {
            Sidebar(chat: chat).navigationSplitViewColumnWidth(min: 200, ideal: 240, max: 320)
        } detail: {
            Detail(chat: chat, showDetails: showDetails, showAgents: showAgents, showNearSettings: showNearSettings, showLlamaSettings: showLlamaSettings, showLocalAccessSettings: showLocalAccessSettings)
        }
        .frame(minWidth: 640, minHeight: 460)
        .task { await chat.open() }
        .alert("Switch provider", isPresented: Binding(get: { chat.pendingProviderSwitch != nil }, set: { if !$0 { chat.cancelProviderSwitch() } }), presenting: chat.pendingProviderSwitch) { _ in
            Button("New Chat") { chat.confirmProviderSwitchNewThread() }
            Button("Send All") { chat.confirmProviderSwitchSendContext() }
            Button("Cancel", role: .cancel) { chat.cancelProviderSwitch() }
        } message: { p in
            let turns = p.priorTurnCount == 1 ? "1 earlier message" : "\(p.priorTurnCount) earlier messages"
            Text("This chat has \(turns) from \(p.from.shortTitle). Send them to \(p.to.shortTitle) too, or start a new chat there with only this message.")
        }
    }
}

private struct Detail: View {
    @Bindable var chat: Chat
    let showDetails, showAgents, showNearSettings, showLlamaSettings, showLocalAccessSettings: () -> Void
    @State private var showingPhone = false; @State private var showingCodingAgentQuickstart = false
    @State private var deletingUnreadable: UUID?; @State private var nearTab: NearGatewayTab = .chat
    @State private var retryingKeychain = false

    private var kind: Chat.Kind { chat.selected.map(chat.kind(of:)) ?? .llama }
    private var modeSettingsPane: SettingsView.Pane { kind == .llama ? .llama : .privateCloud }

    private func openModeSettings() {
        switch kind {
        case .llama: AppDelegate.current.showSettings(on: .llama)
        case .near: AppDelegate.current.showPrivateCloudSettings(.near)
        case .token:
            if chat.usesVenice(for: chat.selected) { AppDelegate.current.showPrivateCloudSettings(.venice) }
            else if chat.usesSurplus(for: chat.selected) { AppDelegate.current.showPrivateCloudSettings(.surplus) }
            else { AppDelegate.current.showPrivateCloudSettings(.boundless) }
        case .v: AppDelegate.current.showPrivateCloudSettings(.zkapi)
        }
    }

    var body: some View {
        content
            .toolbar {
                ToolbarItem(placement: .navigation) {
                    TitlebarModePill(chat: chat, kind: kind, showLlamaSettings: showLlamaSettings, showNearSettings: showNearSettings)
                }.preferredVisibilityPriority(high: true)
                if chat.isModeAllowed(kind) {
                    ToolbarItem(placement: .navigation) { ChatProviderModelPicker(chat: chat, kind: kind, showLlamaSettings: showLlamaSettings) }.preferredVisibilityPriority(high: true)
                }
                if kind != .llama && chat.settings.securityProfile.allowsAnyCloud {
                    if let usage = chat.selected?.cloudUsageSummary {
                        ToolbarItem {
                            Button { chat.requestedWalletTab = .activity; chat.showingWallet = true } label: {
                                HStack(spacing: 4) {
                                    Image(systemName: usage.unresolvedCount > 0 ? "exclamationmark.circle" : "chart.bar.xaxis").imageScale(.small).foregroundStyle(usage.unresolvedCount > 0 ? .orange : .secondary).accessibilityHidden(true)
                                    Text(usage.compactLabel).font(.caption.weight(.medium)).monospacedDigit()
                                }.padding(.horizontal, 5)
                            }.tip(usage.detailTooltip).accessibilityLabel("Thread usage: \(usage.compactLabel)")
                        }.preferredVisibilityPriority(high: false)
                    }
                    ToolbarItem { WalletButton(chat: chat, v: kind == .v) }.preferredVisibilityPriority(high: true)
                    ToolbarSpacer(.fixed)
                }
                ToolbarItem {
                    Button { showingPhone = true } label: { Label("iPhone handoff", systemImage: "iphone") }.help("Connect an iPhone or review a chat handoff")
                }
                ToolbarItem {
                    CodingAgentQuickstartButton(completed: chat.settings.completedCodingAgentQuickstart) { showingCodingAgentQuickstart = true }
                }.preferredVisibilityPriority(high: true)
                ToolbarItem {
                    Button(action: openModeSettings) { Label("Settings", systemImage: "gearshape") }.tip("\(modeSettingsPane.title) Settings (⌘,)")
                }.preferredVisibilityPriority(high: false)
            }
            .sheet(isPresented: $chat.showingWallet, onDismiss: { chat.requestedWalletTab = nil }) {
                WalletView(
                    wallet: chat.wallet, veniceMode: chat.veniceMode, surplusMode: chat.surplusMode, arcMode: chat.arcMode, payer: chat.payer, settings: chat.settings,
                    nearMode: chat.nearMode, download: chat.rewordingDownload, kind: kind, tokens: chat.selected?.tokens, conversations: chat.conversations,
                    spendReceipts: AppDelegate.current?.door.spendSnapshot.recentReceipts ?? [],
                    loadAllSpendReceipts: { await AppDelegate.current?.door.allSpendReceipts() ?? [] },
                    initialTab: chat.requestedWalletTab, showDetails: showDetails, showNearSettings: showNearSettings)
            }
            .sheet(isPresented: $chat.showingTour) { TourView(chat: chat, showConnectedApps: showAgents) }
            .sheet(isPresented: $showingPhone) { PhoneHandoffView(chat: chat) }
            .sheet(isPresented: $showingCodingAgentQuickstart) {
                CodingAgentQuickstartSheet(settings: chat.settings, showConnectedApps: showAgents, showLiveTraffic: { AppDelegate.current?.showActivityDashboard() })
            }
            .sheet(item: $chat.reviewingCloudRequest) { s in
                CloudRequestReviewSheet(prepared: s.prepared, staleNotice: chat.cloudReviewStaleNotice, onRefresh: { chat.refreshCloudReview() }, onSend: { chat.sendReviewedCloudRequest() }, onCancel: { chat.reviewingCloudRequest = nil; chat.cloudReviewStaleNotice = nil })
            }
            .sheet(item: $chat.inspectingSentReceipt) { r in
                SentCloudReceiptSheet(receipt: chat.sentCloudReceipts[r.turnID] ?? r, onClose: { chat.inspectingSentReceipt = nil })
            }
            .sheet(item: $chat.pendingCloudContinuation) { pending in
                CloudContinuationSheet(chat: chat, pending: pending, showNearSettings: showNearSettings, onCancel: { chat.pendingCloudContinuation = nil })
            }
            .task(id: chat.supervisor.phase == .running) {
                if chat.settings.payProvider == .boundless, chat.settings.securityProfile.allowsTokenInference, chat.settings.walletTermsAccepted { await chat.wallet.refresh() }
            }
            .bugReportCornerButton()
    }

    @ViewBuilder private var content: some View {
        switch chat.access {
        case .unopened, .opening(again: false): ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity)
        case .missingKey:
            ContentUnavailableView { Label("Locked", systemImage: "lock") } description: {
                Text("The key to your saved chats is missing from this Mac's keychain. The chats are kept. Restore the key, then try again.")
            } actions: { Button("Try Again") { Task { await chat.open() } } }
        case .opening(again: true):
            ContentUnavailableView { Label("Can't open", systemImage: "lock") } description: { Text("Trying again…") } actions: {
                ProgressView().controlSize(.small).accessibilityLabel("Trying again")
            }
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
                    Button("Try Again") { Task { await chat.open() } }.buttonStyle(.borderedProminent)
                    Button("Continue Without Saving") { chat.openWithoutKeychain() }
                    Button("Keychain Access…") {
                        NSWorkspace.shared.open(URL(fileURLWithPath: "/System/Applications/Utilities/Keychain Access.app"))
                    }
                }
            }
        case .open:
            if let conversation = chat.selected {
                VStack(spacing: 0) {
                    if chat.ephemeralSession {
                        HStack(spacing: 8) {
                            Image(systemName: "lock.slash").font(.caption).foregroundStyle(.orange).accessibilityHidden(true)
                            Text("Keychain unavailable — chatting in memory only. Existing saved chats remain untouched.")
                                .font(.caption).foregroundStyle(.secondary).lineLimit(2)
                            Spacer(minLength: 6)
                            if retryingKeychain { ProgressView().controlSize(.mini) }
                            Button(retryingKeychain ? "Checking…" : "Retry Keychain") {
                                retryingKeychain = true
                                Task { await chat.open(); retryingKeychain = false }
                            }.controlSize(.mini).disabled(retryingKeychain).tip("Re-check macOS Keychain access to unlock saved chat history.")
                        }
                        .padding(.horizontal, 14).padding(.vertical, 6)
                        .background(Color.orange.opacity(0.08))
                        Divider()
                    }
                    if kind == .near { NearGatewayTabBar(selection: $nearTab, chat: chat, showNearSettings: showNearSettings); Divider() }
                    if kind == .near && nearTab == .traces {
                        NearGatewayTracesView(chat: chat, showNearSettings: showNearSettings) { if let id = $0 { chat.selection = id }; nearTab = .chat }
                    } else if kind == .near && nearTab == .insights {
                        NearGatewayInsightsView(chat: chat, showNearSettings: showNearSettings, openChat: { if let id = $0 { chat.selection = id }; nearTab = .chat }, openTraces: { nearTab = .traces })
                    } else {
                        Turns(chat: chat, conversation: conversation, showAgents: showAgents, showNearSettings: showNearSettings, showLlamaSettings: showLlamaSettings)
                        Divider()
                        Compose(chat: chat, showDetails: showDetails, showNearSettings: showNearSettings, showLlamaSettings: showLlamaSettings, showLocalAccessSettings: showLocalAccessSettings)
                    }
                }
                .background(Color(nsColor: .windowBackgroundColor))
                .onChange(of: kind) { _, next in if next != .near { nearTab = .chat } }
                .onChange(of: chat.selection) { _, _ in if nearTab != .chat { nearTab = .chat } }
            } else {
                ContentUnavailableView { Label("Can't open", systemImage: "lock") } description: {
                    Text("This chat's file didn't open. It's kept as it is.")
                } actions: {
                    if let id = chat.selection, chat.unreadable.contains(id) { Button("Delete…", role: .destructive) { deletingUnreadable = id } }
                }
                .confirmationDialog("Delete chat", isPresented: Binding(get: { deletingUnreadable != nil }, set: { if !$0 { deletingUnreadable = nil } }), presenting: deletingUnreadable) { id in
                    Button("Delete", role: .destructive) { chat.deleteUnreadable(id) }
                } message: { _ in Text("The unreadable file is removed from this Mac and can't be brought back.") }
            }
        }
    }
}

private struct WalletButton: View {
    let chat: Chat; let v: Bool
    @ScaledMetric(relativeTo: .body) private var badgeSize: CGFloat = 8

    var body: some View {
        if v { TimelineView(.everyMinute) { button(at: $0.date) } } else { button(at: .now) }
    }

    private func button(at date: Date) -> some View {
        let warning: (Color, String)? = switch v ? chat.payer.band(at: date) : nil {
        case .near?: (.orange, "Expires \(chat.payer.expiry?.formatted(.dateTime.day().month()) ?? ""). Withdraw before then.")
        case .due?: (.red, "Expired. Withdraw now.")
        case .far?, nil: nil
        }
        return Button { chat.showingWallet = true } label: {
            HStack(spacing: 6) {
                Image(systemName: "creditcard").overlay(alignment: .bottomTrailing) {
                    if let (tint, _) = warning {
                        Image(systemName: "exclamationmark.circle.fill").font(.system(size: badgeSize, weight: .bold)).foregroundStyle(tint).background(.background, in: .circle).offset(x: 3, y: 3)
                    }
                }
                Text("Funds")
            }.padding(.horizontal, 6)
        }.accessibilityLabel("Funds").tip(warning.map { "Funds. \($0.1)" } ?? "Manage Funds").accessibilityValue(warning?.1 ?? "").disabled(!chat.isOpen)
    }
}

private extension ToolbarContent {
    @ToolbarContentBuilder
    func preferredVisibilityPriority(high: Bool) -> some ToolbarContent {
        if #available(macOS 26.1, *) { self.visibilityPriority(high ? .high : .low) } else { self }
    }
}
