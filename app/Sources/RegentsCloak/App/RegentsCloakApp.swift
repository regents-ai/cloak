import AppKit
import CloakControl
import SwiftUI

@main
struct RegentsCloakApp: App {
    @NSApplicationDelegateAdaptor(AppDelegate.self) private var app

    var body: some Scene {
        Settings { EmptyView() }
            .commands {
                TextEditingCommands()
                CommandGroup(after: .appInfo) { Button("Credits & Open Source…") { app.showCredits() } }
                CommandGroup(replacing: .appSettings) { Button("Settings…") { app.showSettings() }.keyboardShortcut(",") }
                CommandGroup(replacing: .saveItem) {
                    Button("Close") { AppWindow.closeKeySheetOrWindow() }.keyboardShortcut("w")
                }
                CommandGroup(after: .textEditing) {
                    Button("Find…") {
                        if app.mainSelection.sphere == .chat, let chat = app.madeChat { chat.searchFocus += 1 }
                        else {
                            let item = NSMenuItem(); item.tag = NSTextFinder.Action.showFindInterface.rawValue
                            NSApp.sendAction(#selector(NSTextView.performFindPanelAction(_:)), to: nil, from: item)
                        }
                    }.keyboardShortcut("f")
                }
                CommandGroup(after: .windowSize) {
                    Button("Minimize") { NSApp.keyWindow?.miniaturize(nil) }.keyboardShortcut("m")
                    Button("Zoom") { NSApp.keyWindow?.performZoom(nil) }
                }
                CommandGroup(replacing: .newItem) {
                    Button("New Private Chat") { app.openNewChat(mode: nil) }.keyboardShortcut("n")
                    Divider()
                    Button(Chat.Kind.llama.name) { app.openNewChat(mode: .llama) }.keyboardShortcut("1")
                    Button(Chat.Kind.near.name) { app.openNewChat(mode: .near) }.keyboardShortcut("2")
                        .disabled(!AppSettings.standard.securityProfile.allowsNear)
                    Button(Chat.Kind.token.name) { app.openNewChat(mode: .token) }.keyboardShortcut("3")
                        .disabled(!AppSettings.standard.securityProfile.allowsTokenInference)
                    Button(Chat.Kind.v.name) { app.openNewChat(mode: .v) }.keyboardShortcut("4")
                        .disabled(!AppSettings.standard.securityProfile.allowsZkAPI)
                }
                CommandMenu("Navigate") {
                    Button("Chat") { app.showChat() }.keyboardShortcut("1", modifiers: [.command, .option])
                    Button("Local") { app.showLocalWorkspace() }.keyboardShortcut("2", modifiers: [.command, .option])
                    Button("Cloud AI") { app.showCloudAndFunds() }.keyboardShortcut("3", modifiers: [.command, .option])
                        .disabled(!AppSettings.standard.securityProfile.allowsAnyCloud)
                    Button("Connected Apps") { app.showAgents() }.keyboardShortcut("4", modifiers: [.command, .option])
                    if ShieldedWalletView.isAvailable {
                        Button("Private Funds Wallet") { app.showShieldedWallet() }.keyboardShortcut("5", modifiers: [.command, .option])
                    }
                    Button("Local Work") { app.showLocalWork() }.keyboardShortcut("6", modifiers: [.command, .option])
                    Divider()
                    Button("Back") {
                        if app.mainSelection.followReturnLink() != nil { return }
                        if app.mainSelection.sphere == .cloudAndCredits, app.settingsSelection.cloudProvider != .wallets {
                            app.settingsSelection.cloudProvider = .wallets
                        }
                    }.keyboardShortcut("[")
                    Button("Toggle Chat Sidebar") {
                        if app.mainSelection.sphere != .chat { app.showMain(sphere: .chat) }
                        app.mainSelection.toggleChatDrawer()
                    }.keyboardShortcut("s", modifiers: [.command, .option])
                    Button(app.mainSelection.poppedOutConversationID != nil ? "Return Conversation to Main Window" : "Open Conversation in New Window") {
                        if app.mainSelection.poppedOutConversationID != nil {
                            app.dockPoppedOutConversation()
                        } else if let id = app.conversations.selection {
                            app.popOutConversation(id)
                        }
                    }.keyboardShortcut("p", modifiers: [.command, .shift])
                }
                CommandMenu("Actions") {
                    Button(app.supervisor.phase == .running ? "Pause Cloak" : "Start Cloak") {
                        app.handleWidgetCommand(app.supervisor.phase == .running ? .pause : .start)
                    }
                    .keyboardShortcut("s")
                    .disabled(!AppSettings.standard.securityProfile.allowsAnyCloud && app.supervisor.phase != .running)
                    Button("Toggle Cover Traffic") { app.handleWidgetCommand(.toggleCover) }
                        .disabled(!AppSettings.standard.securityProfile.allowsAnyCloud || AppSettings.standard.securityProfile.enforcesTorAndCover)
                    Divider()
                    Button("Floating Quick Bar") { app.toggleQuickBar() }
                    Button("Welcome…") { app.showTour() }.keyboardShortcut("/")
                }
            }
    }
}
