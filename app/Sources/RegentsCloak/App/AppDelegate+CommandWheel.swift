import AppKit
import CloakChat
import CloakDoor
import SwiftUI

/// Live state snapshot + 16 action handlers for Cloak's native 2-ring Radial Command Wheel.
extension AppDelegate {
    func makeCommandWheel() -> CommandWheelController {
        CommandWheelController(
            snapshot: { [unowned self] in self.currentCommandWheelSnapshot() },
            onAction: { [unowned self] in self.performCommandWheelAction($0) }
        )
    }

    func presentCommandWheel() { commandWheel.presentAtCursor(holdMode: false) }
    func showTrustProofs() { trustProofsWindow.show() }

    private func currentCommandWheelSnapshot() -> CommandWheelSnapshot {
        let settings = AppSettings.standard
        let localReady = downloads.contains { !$0.rewords && $0.state == .installed } || AppSettings.externalLocalSelection(in: .standard) != nil
        let badge = madeChat.flatMap { chat in
            UnifiedBalanceBuilder.snapshot(
                settings: settings, wallet: chat.wallet, veniceMode: chat.veniceMode, surplusMode: chat.surplusMode,
                arcMode: chat.arcMode, payer: chat.payer, nearMode: nearMode
            ).menuBadge
        }
        return CommandWheelSnapshot.build(
            profile: settings.securityProfile, localReady: localReady,
            connectedAppsCount: door.apps.count, appsPaused: settings.doorPaused, balanceSummary: badge
        )
    }

    private func performCommandWheelAction(_ action: CommandWheelActionID) {
        let settings = AppSettings.standard
        switch action {
        case .quickBar:
            ArrivalCueStore.shared.pulse(.quickBarInput)
            toggleQuickBar()
        case .newLocalChat:
            ArrivalCueStore.shared.pulse(.localChatComposer)
            openNewChat(mode: .llama)
        case .newCloudChat:
            guard settings.securityProfile.allowsAnyCloud else {
                CommandActionHUD.shared.show(symbol: "lock.laptopcomputer", tint: .orange, title: "Cloud Chat Off in Local Only", detail: "Switch Connections to Anon only or All modes below.")
                ArrivalCueStore.shared.pulse(.settingsConnections)
                showSettings(on: .general)
                return
            }
            ArrivalCueStore.shared.pulse(.cloudChatComposer)
            openNewChat(mode: settings.securityProfile == .anonCloud ? .v : .near)
        case .voiceNote:
            ArrivalCueStore.shared.pulse(.voiceNoteRecord)
            showVoiceNotes()
        case .profileLocalOnly:
            settings.securityProfile = .localOnly; publishWidgetSnapshot()
            CommandActionHUD.shared.show(symbol: "lock.laptopcomputer", tint: .green, title: "Local Only", detail: "Zero network traffic — offline Mac models only.")
        case .profileAnonOnly:
            settings.securityProfile = .anonCloud; publishWidgetSnapshot()
            CommandActionHUD.shared.show(symbol: "theatermasks", tint: .purple, title: "Anon Only", detail: "Tor locked on — Anon Inference & Cloak Private Funds only.")
        case .profileAllModes:
            settings.securityProfile = .privateCloud; publishWidgetSnapshot()
            CommandActionHUD.shared.show(symbol: "globe", tint: .accentColor, title: "All Modes", detail: "Local, NEAR AI, Boundless, Venice, Surplus & Anon Inference enabled.")
        case .togglePauseApps:
            settings.doorPaused.toggle(); door.setPaused(settings.doorPaused); publishWidgetSnapshot()
            CommandActionHUD.shared.show(
                symbol: settings.doorPaused ? "pause.circle.fill" : "play.circle.fill",
                tint: settings.doorPaused ? .orange : .green,
                title: settings.doorPaused ? "Connected Apps Paused" : "Connected Apps Resumed",
                detail: settings.doorPaused ? "New app requests blocked; Local chat stays ready." : "Connected apps can route through Cloak again.")
        case .scrubClipboard: scrubClipboardNow()
        case .testSecretBlock:
            ArrivalCueStore.shared.requestFirewallTest()
            showActivityDashboard()
        case .liveActivity:
            ArrivalCueStore.shared.pulse(.activityTimeline)
            showActivityDashboard()
        case .trustProofs:
            ArrivalCueStore.shared.pulse(.trustProofsVerify)
            showTrustProofs()
        case .connectedApps:
            ArrivalCueStore.shared.pulse(.connectedAppsPrimary)
            showAgents()
        case .cloudAndFunds:
            ArrivalCueStore.shared.pulse(.cloudAndFundsOverview)
            showCloudAndFunds()
        case .library:
            ArrivalCueStore.shared.pulse(.libraryAddOrSearch)
            showLocalWorkspace(page: .library)
        case .settings:
            ArrivalCueStore.shared.pulse(.settingsConnections)
            showSettings(on: .general)
        }
    }

    private func scrubClipboardNow() {
        let (cleaned, count) = ClipboardSecretGuard.scrubText(NSPasteboard.general.string(forType: .string) ?? "")
        if count > 0 {
            Clipboard.copy(cleaned)
            let msg = "Scrubbed \(count) secret\(count == 1 ? "" : "s") from clipboard."
            CommandActionHUD.shared.show(symbol: "checkmark.shield.fill", tint: .green, title: "Clipboard Scrubbed", detail: msg)
            Notifier.shared.post(id: "sh.regents.cloak.clipboard.scrubbed", title: msg, chat: nil)
        } else {
            CommandActionHUD.shared.show(symbol: "checkmark.circle.fill", tint: .green, title: "Clipboard Clean", detail: "No API keys, tokens, or recovery phrases detected.")
            Notifier.shared.post(id: "sh.regents.cloak.clipboard.clean", title: "Clipboard clean — no secrets detected.", chat: nil)
        }
    }
}
