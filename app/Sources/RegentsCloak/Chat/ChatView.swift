import AppKit
import CloakControl
import CloakSupervisor
import SwiftUI

/// The Chat window: conversations on the left, newest first; the one shown
/// on the right, each message as written and as reworded, side by side (or
/// as written alone when it goes so), and its answer once sent, with the box
/// to write the next one at the bottom. In the agent's conversations, each
/// task in place of a message, with the steps the agent took. In NEAR AI's
/// conversations, each message as written and its answer; in Local's, each
/// message as written and the answer of the model on this Mac. An empty
/// chat shows its mode, model and whether it can answer at the top. The
/// Welcome sheet shows on it.
struct ChatView: View {
    @Bindable var chat: Chat
    let showDetails: () -> Void
    let showAgents: () -> Void
    let showNearSettings: () -> Void
    let showLlamaSettings: () -> Void
    let showLocalAccessSettings: () -> Void

    /// `prompt` is the Quick Bar, whose shortcut the Quick Bar card turns on.
    static func window(
        _ chat: Chat, prompt: QuickPrompt, showDetails: @escaping () -> Void, showAgents: @escaping () -> Void,
        showNearSettings: @escaping () -> Void, showLlamaSettings: @escaping () -> Void,
        showLocalAccessSettings: @escaping () -> Void = {}
    ) -> NSWindow {
        let window = ClosingWindow(
            contentRect: .zero, styleMask: [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView],
            backing: .buffered, defer: false)
        window.title = "Chat"
        window.titleVisibility = .hidden
        // Escape cancels a rewording here.
        window.closesOnEscape = false
        window.onKeyEquivalent = { event in
            let flags = event.modifierFlags.intersection(.deviceIndependentFlagsMask)
            // Command-Shift-Delete (Backspace 51 or Forward Delete 117):
            // deletes the selected thread immediately and selects the prior one.
            if flags == [.command, .shift], event.keyCode == 51 || event.keyCode == 117 {
                chat.deleteSelected()
                return true
            }
            // Command-Shift-D toggles offline Local Voice dictation when a chat is active.
            if flags == [.command, .shift], event.charactersIgnoringModifiers?.lowercased() == "d" {
                guard chat.isOpen, chat.selected != nil else { return false }
                chat.voice.toggleDictation(currentDraft: { chat.draft }) { updated in
                    chat.draft = updated
                }
                return true
            }
            guard flags == .command, let key = event.charactersIgnoringModifiers else { return false }
            switch key {
            case "n" where chat.isOpen:
                chat.newConversation(choosingModel: true)
                return true
            case "1":
                chat.selectMode(.llama)
                return true
            case "2":
                chat.selectMode(.near)
                return true
            case "3":
                chat.selectMode(.token)
                return true
            case "4":
                chat.selectMode(.v)
                return true
            case "/":
                chat.showingTour = true
                return true
            case "f":
                chat.searchFocus += 1
                return true
            default:
                return false
            }
        }
        let content = NSHostingController(
            rootView: ChatView(
                chat: chat, showDetails: showDetails, showAgents: showAgents, showNearSettings: showNearSettings,
                showLlamaSettings: showLlamaSettings, showLocalAccessSettings: showLocalAccessSettings)
            .environment(prompt))
        content.sceneBridgingOptions = [.toolbars]
        content.sizingOptions = []
        window.contentViewController = content
        window.contentMinSize = NSSize(width: 640, height: 460)
        window.setContentSize(NSSize(width: 980, height: 660))
        window.setFrameAutosaveName("sh.regents.cloak.window.chat")
        return window
    }

    var body: some View {
        NavigationSplitView {
            Sidebar(chat: chat)
                .navigationSplitViewColumnWidth(min: 200, ideal: 240, max: 320)
        } detail: {
            Detail(
                chat: chat, showDetails: showDetails, showAgents: showAgents, showNearSettings: showNearSettings,
                showLlamaSettings: showLlamaSettings, showLocalAccessSettings: showLocalAccessSettings)
        }
        .frame(minWidth: 640, minHeight: 460)
        .task { await chat.open() }
        .alert(
            "Switch provider",
            isPresented: Binding(
                get: { chat.pendingProviderSwitch != nil },
                set: { if !$0 { chat.cancelProviderSwitch() } }),
            presenting: chat.pendingProviderSwitch
        ) { _ in
            Button("New Chat") {
                chat.confirmProviderSwitchNewThread()
            }
            Button("Send All") {
                chat.confirmProviderSwitchSendContext()
            }
            Button("Cancel", role: .cancel) {
                chat.cancelProviderSwitch()
            }
        } message: { pending in
            let turns = pending.priorTurnCount == 1 ? "1 earlier message" : "\(pending.priorTurnCount) earlier messages"
            Text("This chat has \(turns) from \(pending.from.shortTitle). Send them to \(pending.to.shortTitle) too, or start a new chat there with only this message.")
        }
    }
}

private struct Detail: View {
    @Bindable var chat: Chat
    let showDetails: () -> Void
    let showAgents: () -> Void
    let showNearSettings: () -> Void
    let showLlamaSettings: () -> Void
    let showLocalAccessSettings: () -> Void
    @State private var showingPhone = false
    @State private var showingCodingAgentQuickstart = false
    @State private var deletingUnreadable: UUID?
    @State private var nearTab: NearGatewayTab = .chat

    /// The conversation in front's mode; Local while none is.
    private var kind: Chat.Kind {
        chat.selected.map(chat.kind(of:)) ?? .llama
    }

    /// The Settings pane matching the active chat mode.
    private var modeSettingsPane: SettingsView.Pane {
        switch kind {
        case .llama: .llama
        case .near, .token, .v: .privateCloud
        }
    }

    /// Opens Settings directly on the active local or Private Cloud provider tab.
    private func openModeSettings() {
        switch kind {
        case .llama:
            AppDelegate.current.showSettings(on: .llama)
        case .near:
            AppDelegate.current.showPrivateCloudSettings(.near)
        case .token:
            AppDelegate.current.showPrivateCloudSettings(
                chat.usesVenice(for: chat.selected) ? .venice : .boundless)
        case .v:
            AppDelegate.current.showPrivateCloudSettings(.zkapi)
        }
    }

    var body: some View {
        content
            .toolbar {
                ToolbarItem(placement: .navigation) {
                    TitlebarModePill(
                        chat: chat, kind: kind, showLlamaSettings: showLlamaSettings,
                        showNearSettings: showNearSettings)
                }
                .preferredVisibilityPriority(high: true)
                if chat.isModeAllowed(kind) {
                    ToolbarItem(placement: .navigation) {
                        ChatProviderModelPicker(chat: chat, kind: kind, showLlamaSettings: showLlamaSettings)
                    }
                    .preferredVisibilityPriority(high: true)
                }
                if kind != .llama && chat.settings.securityProfile.allowsAnyCloud {
                    if let usageSummary = chat.selected?.cloudUsageSummary {
                        ToolbarItem {
                            Button {
                                chat.requestedWalletTab = .activity
                                chat.showingWallet = true
                            } label: {
                                HStack(spacing: 4) {
                                    Image(systemName: usageSummary.unresolvedCount > 0 ? "exclamationmark.circle" : "chart.bar.xaxis")
                                        .imageScale(.small)
                                        .foregroundStyle(usageSummary.unresolvedCount > 0 ? .orange : .secondary)
                                        .accessibilityHidden(true)
                                    Text(usageSummary.compactLabel)
                                        .font(.caption.weight(.medium))
                                        .monospacedDigit()
                                }
                                .padding(.horizontal, 5)
                            }
                            .tip(usageSummary.detailTooltip)
                            .accessibilityLabel("Thread usage: \(usageSummary.compactLabel)")
                        }
                        .preferredVisibilityPriority(high: false)
                    }
                    ToolbarItem {
                        WalletButton(chat: chat, v: kind == .v)
                    }
                    .preferredVisibilityPriority(high: true)
                    ToolbarSpacer(.fixed)
                }
                ToolbarItem {
                    Button { showingPhone = true } label: { Label("iPhone handoff", systemImage: "iphone") }
                        .help("Connect an iPhone or review a chat handoff")
                }
                ToolbarItem {
                    CodingAgentQuickstartButton(
                        completed: chat.settings.completedCodingAgentQuickstart
                    ) {
                        showingCodingAgentQuickstart = true
                    }
                }
                .preferredVisibilityPriority(high: true)
                ToolbarItem {
                    Button {
                        openModeSettings()
                    } label: {
                        Label("Settings", systemImage: "gearshape")
                    }
                    .tip("\(modeSettingsPane.title) Settings (⌘,)")
                }
                .preferredVisibilityPriority(high: false)
            }
            .sheet(
                isPresented: $chat.showingWallet,
                onDismiss: { chat.requestedWalletTab = nil }
            ) {
                WalletView(
                    wallet: chat.wallet, veniceMode: chat.veniceMode, surplusMode: chat.surplusMode, arcMode: chat.arcMode, payer: chat.payer, settings: chat.settings,
                    nearMode: chat.nearMode, download: chat.rewordingDownload, kind: kind, tokens: chat.selected?.tokens,
                    conversations: chat.conversations,
                    spendReceipts: AppDelegate.current?.door.spendSnapshot.recentReceipts ?? [],
                    loadAllSpendReceipts: { await AppDelegate.current?.door.allSpendReceipts() ?? [] },
                    initialTab: chat.requestedWalletTab,
                    showDetails: showDetails, showNearSettings: showNearSettings)
            }
            .sheet(isPresented: $chat.showingTour) {
                TourView(chat: chat, showConnectedApps: showAgents)
            }
            .sheet(isPresented: $showingPhone) { PhoneHandoffView(chat: chat) }
            .sheet(isPresented: $showingCodingAgentQuickstart) {
                CodingAgentQuickstartSheet(
                    settings: chat.settings,
                    showConnectedApps: showAgents,
                    showLiveTraffic: { AppDelegate.current?.showActivityDashboard() })
            }
            .sheet(item: $chat.reviewingCloudRequest) { session in
                CloudRequestReviewSheet(
                    prepared: session.prepared,
                    staleNotice: chat.cloudReviewStaleNotice,
                    onRefresh: { chat.refreshCloudReview() },
                    onSend: { chat.sendReviewedCloudRequest() },
                    onCancel: {
                        chat.reviewingCloudRequest = nil
                        chat.cloudReviewStaleNotice = nil
                    })
            }
            .sheet(item: $chat.inspectingSentReceipt) { receipt in
                SentCloudReceiptSheet(
                    receipt: chat.sentCloudReceipts[receipt.turnID] ?? receipt,
                    onClose: { chat.inspectingSentReceipt = nil })
            }
            .sheet(item: $chat.pendingCloudContinuation) { pending in
                CloudContinuationSheet(
                    chat: chat,
                    pending: pending,
                    showNearSettings: showNearSettings,
                    onCancel: { chat.pendingCloudContinuation = nil })
            }
            .task(id: chat.supervisor.phase == .running) {
                if chat.settings.payProvider == .boundless,
                    chat.settings.securityProfile.allowsTokenInference,
                    chat.settings.walletTermsAccepted
                {
                    await chat.wallet.refresh()
                }
            }
    }

    @ViewBuilder private var content: some View {
        switch chat.access {
        case .unopened, .opening(again: false):
            ProgressView()
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        case .missingKey:
            ContentUnavailableView {
                Label("Locked", systemImage: "lock")
            } description: {
                Text("The key to your saved chats is missing from this Mac's keychain. The chats are kept. Restore the key, then try again.")
            } actions: {
                Button("Try Again") { Task { await chat.open() } }
            }
        case .opening(again: true):
            ContentUnavailableView {
                Label("Can't open", systemImage: "lock")
            } description: {
                Text("Trying again…")
            } actions: {
                ProgressView()
                    .controlSize(.small)
                    .accessibilityLabel("Trying again")
            }
        case .failed(let again):
            ContentUnavailableView {
                Label("Can't open", systemImage: "lock")
            } description: {
                Text(
                    again
                        ? "Tried again, and your saved chats still couldn't be opened. The keychain may have said no."
                        : "Your saved chats couldn't be opened. The keychain may have said no.")
            } actions: {
                Button("Try Again") { Task { await chat.open() } }
            }
        case .open:
            if let conversation = chat.selected {
                VStack(spacing: 0) {
                    if kind == .near {
                        NearGatewayTabBar(selection: $nearTab, chat: chat, showNearSettings: showNearSettings)
                        Divider()
                    }
                    if kind == .near && nearTab == .traces {
                        NearGatewayTracesView(chat: chat, showNearSettings: showNearSettings) { targetID in
                            if let targetID {
                                chat.selection = targetID
                            }
                            nearTab = .chat
                        }
                    } else if kind == .near && nearTab == .insights {
                        NearGatewayInsightsView(
                            chat: chat,
                            showNearSettings: showNearSettings,
                            openChat: { targetID in
                                if let targetID {
                                    chat.selection = targetID
                                }
                                nearTab = .chat
                            },
                            openTraces: { nearTab = .traces }
                        )
                    } else {
                        Turns(
                            chat: chat, conversation: conversation, showAgents: showAgents,
                            showNearSettings: showNearSettings, showLlamaSettings: showLlamaSettings)
                        Divider()
                        Compose(
                            chat: chat, showDetails: showDetails, showNearSettings: showNearSettings,
                            showLlamaSettings: showLlamaSettings, showLocalAccessSettings: showLocalAccessSettings)
                    }
                }
                .background(Color(nsColor: .windowBackgroundColor))
                .onChange(of: kind) { _, newKind in
                    if newKind != .near {
                        nearTab = .chat
                    }
                }
                .onChange(of: chat.selection) { _, _ in
                    if nearTab != .chat {
                        nearTab = .chat
                    }
                }
            } else {
                ContentUnavailableView {
                    Label("Can't open", systemImage: "lock")
                } description: {
                    Text("This chat's file didn't open. It's kept as it is.")
                } actions: {
                    if let id = chat.selection, chat.unreadable.contains(id) {
                        Button("Delete…", role: .destructive) { deletingUnreadable = id }
                    }
                }
                .confirmationDialog(
                    "Delete chat",
                    isPresented: Binding(get: { deletingUnreadable != nil }, set: { if !$0 { deletingUnreadable = nil } }),
                    presenting: deletingUnreadable
                ) { id in
                    Button("Delete", role: .destructive) { chat.deleteUnreadable(id) }
                } message: { _ in
                    Text("The unreadable file is removed from this Mac and can't be brought back.")
                }
            }
        }
    }
}

/// Funds button in Chat's toolbar (hidden in Local mode, Decision N2b).
/// In Anon Inference, uses a live `TimelineView` so the expiry warning badge
/// updates even if Cloak stays open overnight (Decision R6b).
private struct WalletButton: View {
    let chat: Chat
    let v: Bool
    /// The warning badge, which grows with the Funds icon it sits on.
    @ScaledMetric(relativeTo: .body) private var badgeSize: CGFloat = 8

    var body: some View {
        if v {
            TimelineView(.everyMinute) { context in
                button(at: context.date)
            }
        } else {
            button(at: .now)
        }
    }

    private func button(at date: Date) -> some View {
        let band = v ? chat.payer.band(at: date) : nil
        let warning: (Color, String)? =
            switch band {
            case .near?: (.orange, "Expires \(chat.payer.expiry?.formatted(.dateTime.day().month()) ?? ""). Withdraw before then.")
            case .due?: (.red, "Expired. Withdraw now.")
            case .far?, nil: nil
            }
        return Button {
            chat.showingWallet = true
        } label: {
            HStack(spacing: 6) {
                Image(systemName: "creditcard")
                    .overlay(alignment: .bottomTrailing) {
                        if let (tint, _) = warning {
                            Image(systemName: "exclamationmark.circle.fill")
                                .font(.system(size: badgeSize, weight: .bold))
                                .foregroundStyle(tint)
                                .background(.background, in: .circle)
                                .offset(x: 3, y: 3)
                        }
                    }
                Text("Funds")
            }
            .padding(.horizontal, 6)
        }
        .accessibilityLabel("Funds")
        .tip(warning.map { "Funds. \($0.1)" } ?? "Manage Funds")
        .accessibilityValue(warning?.1 ?? "")
        .disabled(!chat.isOpen)
    }
}

private extension ToolbarContent {
    @ToolbarContentBuilder
    func preferredVisibilityPriority(high: Bool) -> some ToolbarContent {
        if #available(macOS 26.1, *) {
            self.visibilityPriority(high ? .high : .low)
        } else {
            self
        }
    }
}
