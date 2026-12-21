import AppKit
import CloakControl
import WidgetKit

/// Widget commands and snapshots.
extension AppDelegate {
    func handleExternalURLCommand(_ command: WidgetCommand, id: UUID? = nil, authenticated: Bool) {
        if !authenticated && !AppSettings.standard.effectiveRemoteControlEnabled {
            CommandActionHUD.shared.show(symbol: "hand.raised.fill", tint: .orange, title: "Remote Control Disabled", detail: "Enable Remote Control in Settings → General to allow external links.")
            return
        }
        guard !authenticated && command.requiresURLConfirmation else { handleWidgetCommand(command, id: id); return }
        let alert = NSAlert(); alert.alertStyle = .warning; alert.messageText = "Confirm External Cloak Link"
        alert.informativeText = "Another app or web page asked Cloak to \(command.externalActionDescription). Allow this change?"
        alert.addButton(withTitle: "Cancel"); alert.addButton(withTitle: "Allow")
        NSApp.activate(ignoringOtherApps: true)
        if alert.runModal() == .alertSecondButtonReturn { handleWidgetCommand(command, id: id) }
    }

    func handleWidgetCommand(_ command: WidgetCommand, id: UUID? = nil) {
        guard WidgetBridge.claimCommand(id: id) else { return }
        // Always republish the true state even when a command is refused (e.g. `.localOnly` or
        // Supervisor rejecting `.start`), so optimistic widget states like "Starting…" never stick.
        defer { publishWidgetSnapshot() }
        let profile = AppSettings.standard.effectiveSecurityProfile
        switch command {
        case .start: guard profile.allowsAnyCloud else { return }; _ = supervisor.send(.start)
        case .pause: _ = supervisor.send(.pause)
        case .toggleTor:
            if supervisor.phase == .running || supervisor.phase.state == .preparing { _ = supervisor.send(.pause) }
            else if profile.allowsAnyCloud { _ = supervisor.send(.start) }
        case .enableCover: guard profile.allowsAnyCloud else { return }; AppSettings.standard.cover = true
        case .disableCover: guard !profile.enforcesTorAndCover else { return }; AppSettings.standard.cover = false
        case .toggleCover: guard profile.allowsAnyCloud, !profile.enforcesTorAndCover else { return }; AppSettings.standard.cover.toggle()
        case .newChat: openNewChat(mode: nil)
        case .newLocalChat: openNewChat(mode: .llama)
        case .newNearChat: openNewChat(mode: .near)
        case .newTokenChat: openNewChat(mode: .token)
        case .newAnonChat: openNewChat(mode: .v)
        case .openFunds:
            guard profile.allowsAnyCloud else { showSettings(on: .general); return }
            showFunds()
        case .openTour: showTour()
        case .openSettings: showSettings()
        case .openServing:
            #if DARKBLOOM
            showDarkbloom()
            #else
            showChat()
            #endif
        }
    }

    func startWidgetSync() {
        WidgetBridge.ensureURLToken()
        publishWidgetSnapshot()
        Task { [unowned self, supervisor, download] in
            for await _ in Observations({
                #if DARKBLOOM
                (supervisor.phase, supervisor.startStep, AppSettings.standard.cover, download.state,
                 self.madeChat?.kind, self.madeChat?.payer.expiry,
                 self.madeDarkbloomMode?.state == .serving,
                 self.madeDarkbloomMode?.snapshot?.liveMetrics?.resolvedTPS,
                 self.madeDarkbloomMode?.snapshot?.liveMetrics?.resolvedRequests)
                #else
                (supervisor.phase, supervisor.startStep, AppSettings.standard.cover, download.state,
                 self.madeChat?.kind, self.madeChat?.payer.expiry)
                #endif
            }) {
                #if DARKBLOOM
                if let dm = self.madeDarkbloomMode { self.menuBarIndicator.isDarkbloomServing = dm.state == .serving }
                #endif
                self.publishWidgetSnapshot()
            }
        }
    }

    func publishWidgetSnapshot() {
        let phase = supervisor.phase
        let phaseRaw = switch phase {
        case .running: "running"; case .preparing: "preparing"; case .paused: "paused"
        case .ready: "ready"; case .stopping: "stopping"; case .needsAttention: "needsAttention"
        }
        let activeMode = switch madeChat?.kind ?? .llama {
        case .llama: "local"; case .near: "near"; case .token: "token"; case .v: "v"
        }
        let expiryDays = madeChat?.payer.expiry.map { max(0, Int($0.timeIntervalSinceNow / 86_400)) }
        #if DARKBLOOM
        let servingActive = madeDarkbloomMode.map { $0.state == .serving }
        let servingModel = madeDarkbloomMode?.recommended?.displayName
        let servingTPS = madeDarkbloomMode?.snapshot?.liveMetrics?.resolvedTPS
        let servingRequests = madeDarkbloomMode?.snapshot?.liveMetrics?.resolvedRequests
        #else
        let servingActive: Bool? = nil, servingModel: String? = nil, servingTPS: Double? = nil, servingRequests: Int? = nil
        #endif
        WidgetBridge.writeSnapshot(WidgetSnapshot(
            phaseRaw: phaseRaw, phaseTitle: phase.title,
            startStepTitle: phase.state == .preparing ? supervisor.startStep?.menuTitle : nil,
            coverEnabled: AppSettings.standard.cover, activeMode: activeMode,
            localReady: AppSettings.standard.externalLocalSelection != nil
                || downloads.contains { !$0.rewords && $0.state == .installed }, anonVExpiryDays: expiryDays,
            servingActive: servingActive, servingModel: servingModel, servingTPS: servingTPS,
            servingRequests: servingRequests, updatedAt: .now))
        WidgetCenter.shared.reloadAllTimelines()
        ControlCenter.shared.reloadAllControls()
    }

    func registerWidgetCommandObserver() {
        CFNotificationCenterAddObserver(
            CFNotificationCenterGetDarwinNotifyCenter(), nil,
            { _, _, _, _, _ in
                Task { @MainActor in
                    guard let dispatched = WidgetBridge.takePendingDispatchedCommand() else { return }
                    AppDelegate.current?.handleWidgetCommand(dispatched.command, id: dispatched.id)
                }
            },
            WidgetBridge.darwinCommandNotification as CFString, nil, .deliverImmediately)
    }
}
