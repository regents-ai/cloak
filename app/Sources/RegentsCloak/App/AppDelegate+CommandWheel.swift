import AppKit
import CloakChat
import CloakDoor
import SwiftUI

/// Live state snapshot + 16 action handlers for Cloak's native 2-ring Radial Command Wheel.
extension AppDelegate {
    func makeCommandWheel() -> CommandWheelController {
        CommandWheelController(
            snapshot: { [unowned self] in
                self.currentCommandWheelSnapshot()
            },
            onAction: { [unowned self] action in
                self.performCommandWheelAction(action)
            }
        )
    }

    func presentCommandWheel() {
        commandWheel.presentAtCursor(holdMode: false)
    }

    func showTrustProofs() {
        trustProofsWindow.show()
    }

    private func currentCommandWheelSnapshot() -> CommandWheelSnapshot {
        let settings = AppSettings.standard
        let localReady = downloads.contains { !$0.rewords && $0.state == .installed }
            || AppSettings.externalLocalSelection(in: .standard) != nil
        let badge: String? = madeChat.map { chat in
            UnifiedBalanceBuilder.snapshot(
                settings: settings,
                wallet: chat.wallet,
                veniceMode: chat.veniceMode,
                surplusMode: chat.surplusMode,
                arcMode: chat.arcMode,
                payer: chat.payer,
                nearMode: nearMode
            ).menuBadge
        } ?? nil

        return CommandWheelSnapshot.build(
            profile: settings.securityProfile,
            localReady: localReady,
            connectedAppsCount: door.apps.count,
            appsPaused: settings.doorPaused,
            balanceSummary: badge
        )
    }

    private func performCommandWheelAction(_ action: CommandWheelActionID) {
        let settings = AppSettings.standard
        switch action {
        // North — Ask
        case .quickBar:
            toggleQuickBar()
        case .newLocalChat:
            openNewChat(mode: .llama)
        case .newCloudChat:
            guard settings.securityProfile.allowsAnyCloud else {
                showSettings(on: .general)
                return
            }
            let target: Chat.Kind = settings.securityProfile == .anonCloud ? .v : .near
            openNewChat(mode: target)
        case .voiceNote:
            showVoiceNotes()

        // East — Posture
        case .profileLocalOnly:
            settings.securityProfile = .localOnly
            publishWidgetSnapshot()
        case .profileAnonOnly:
            settings.securityProfile = .anonCloud
            publishWidgetSnapshot()
        case .profileAllModes:
            settings.securityProfile = .privateCloud
            publishWidgetSnapshot()
        case .togglePauseApps:
            settings.doorPaused.toggle()
            door.setPaused(settings.doorPaused)
            publishWidgetSnapshot()

        // South — Protect
        case .scrubClipboard:
            scrubClipboardNow()
        case .testSecretBlock:
            _ = SecretFirewallDemo.run()
            showActivityDashboard()
        case .liveActivity:
            showActivityDashboard()
        case .trustProofs:
            showTrustProofs()

        // West — Open
        case .connectedApps:
            showAgents()
        case .cloudAndFunds:
            showCloudAndFunds()
        case .library:
            showLocalWorkspace()
        case .settings:
            showSettings()
        }
    }

    private func scrubClipboardNow() {
        let source = NSPasteboard.general.string(forType: .string) ?? ""
        let (cleaned, count) = ClipboardSecretGuard.scrubText(source)
        if count > 0 {
            Clipboard.copy(cleaned)
            Notifier.shared.post(
                id: "sh.regents.cloak.clipboard.scrubbed",
                title: "Scrubbed \(count) secret\(count == 1 ? "" : "s") from clipboard.",
                chat: nil
            )
        } else {
            Notifier.shared.post(
                id: "sh.regents.cloak.clipboard.clean",
                title: "Clipboard clean — no secrets detected.",
                chat: nil
            )
        }
    }
}
