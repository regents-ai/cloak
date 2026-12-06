import AppKit
import SwiftUI

/// The menu-bar app: one supervisor, each model's download, its menu, its
/// Chat, Agents, Details and Settings windows, the quick prompt,
/// Chat's Modes page on the first launch, NEAR mode's helper, the one way to
/// V's payer, the door other apps and the agent in the guest send through
/// while Cloak is Running, its AppleScript
/// commands (`StartCommand` and the others), the control channel `cloak`
/// uses to drive the same supervisor, and its updater (`Updates`).
@main
struct RegentsCloakApp: App {
    @NSApplicationDelegateAdaptor(AppDelegate.self) private var app

    // The menu is AppKit's (`StatusMenu`), and the Settings window is the
    // app's own (`SettingsView`); this scene shows nothing. Command-comma
    // opens Settings while one of the app's windows is in front, and these
    // menu commands are indexed by macOS 26/27 Spotlight search.
    var body: some Scene {
        Settings { EmptyView() }
            .commands {
                CommandGroup(after: .appInfo) {
                    Button("Credits & Open Source…") { app.showCredits() }
                }
                CommandGroup(replacing: .appSettings) {
                    Button("Settings…") { app.showSettings() }
                        .keyboardShortcut(",")
                }
                CommandGroup(replacing: .newItem) {
                    Button("New Private Chat") { app.openNewChat(mode: nil) }
                        .keyboardShortcut("n")
                    Divider()
                    Button(Chat.Kind.llama.name) { app.openNewChat(mode: .llama) }
                        .keyboardShortcut("1")
                    Button(Chat.Kind.near.name) { app.openNewChat(mode: .near) }
                        .keyboardShortcut("2")
                        .disabled(!AppSettings.standard.securityProfile.allowsNear)
                    Button(Chat.Kind.token.name) { app.openNewChat(mode: .token) }
                        .keyboardShortcut("3")
                        .disabled(!AppSettings.standard.securityProfile.allowsTokenInference)
                    Button(Chat.Kind.v.name) { app.openNewChat(mode: .v) }
                        .keyboardShortcut("4")
                        .disabled(!AppSettings.standard.securityProfile.allowsZkAPI)
                }
                CommandMenu("Cloak") {
                    Button("Local AI & Data…") { app.showLocalWorkspace() }
                    if ShieldedWalletView.isAvailable {
                        Button("Shielded Wallet…") { app.showShieldedWallet() }
                    }
                    Button(app.supervisor.phase == .running ? "Pause Cloak" : "Start Cloak") {
                        app.handleWidgetCommand(app.supervisor.phase == .running ? .pause : .start)
                    }
                    .keyboardShortcut("s")
                    .disabled(!AppSettings.standard.securityProfile.allowsAnyCloud && app.supervisor.phase != .running)
                    Button("Toggle Cover Traffic") { app.handleWidgetCommand(.toggleCover) }
                        .disabled(!AppSettings.standard.securityProfile.allowsAnyCloud || AppSettings.standard.securityProfile.enforcesTorAndCover)
                    Divider()
                    Button("Floating Quick Bar") { app.toggleQuickBar() }
                    Button("Funds…") { app.showFunds() }
                        .disabled(!AppSettings.standard.securityProfile.allowsAnyCloud)
                    Button("Welcome…") { app.showTour() }
                        .keyboardShortcut("/")
                }
            }
    }
}
