import AppKit
import SwiftUI

@main
struct RegentsCloakApp: App {
    @NSApplicationDelegateAdaptor(AppDelegate.self) private var app

    var body: some Scene {
        Settings { EmptyView() }
            .commands {
                CommandGroup(after: .appInfo) { Button("Credits & Open Source…") { app.showCredits() } }
                CommandGroup(replacing: .appSettings) { Button("Settings…") { app.showSettings() }.keyboardShortcut(",") }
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
                CommandMenu("Actions") {
                    Button("Local AI & Data…") { app.showLocalWorkspace() }
                    if ShieldedWalletView.isAvailable { Button("Cloak Private Funds…") { app.showShieldedWallet() } }
                    Button(app.supervisor.phase == .running ? "Pause Cloak" : "Start Cloak") {
                        app.handleWidgetCommand(app.supervisor.phase == .running ? .pause : .start)
                    }
                    .keyboardShortcut("s")
                    .disabled(!AppSettings.standard.securityProfile.allowsAnyCloud && app.supervisor.phase != .running)
                    Button("Toggle Cover Traffic") { app.handleWidgetCommand(.toggleCover) }
                        .disabled(!AppSettings.standard.securityProfile.allowsAnyCloud || AppSettings.standard.securityProfile.enforcesTorAndCover)
                    Divider()
                    Button("Floating Quick Bar") { app.toggleQuickBar() }
                    Button("Cloud AI & Balances…") { app.showFunds() }.disabled(!AppSettings.standard.securityProfile.allowsAnyCloud)
                    Button("Welcome…") { app.showTour() }.keyboardShortcut("/")
                }
            }
    }
}
