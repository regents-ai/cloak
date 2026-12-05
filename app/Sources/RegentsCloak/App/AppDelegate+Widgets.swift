import AppKit
import CloakControl
import WidgetKit

/// Widget commands and snapshots.
extension AppDelegate {
    /// Executes a privacy-safe control command from Control Center, Desktop
    /// Widgets, Spotlight App Intents, or the menu bar.
    func handleWidgetCommand(_ command: WidgetCommand) {
        let profile = AppSettings.standard.securityProfile
        switch command {
        case .start:
            guard profile.allowsAnyCloud else { return }
            supervisor.send(.start)
        case .pause:
            supervisor.send(.pause)
        case .toggleTor:
            if supervisor.phase == .running || supervisor.phase.state == .preparing {
                supervisor.send(.pause)
            } else if profile.allowsAnyCloud {
                supervisor.send(.start)
            }
        case .enableCover:
            guard profile.allowsAnyCloud else { return }
            AppSettings.standard.cover = true
        case .disableCover:
            guard !profile.enforcesTorAndCover else { return }
            AppSettings.standard.cover = false
        case .toggleCover:
            guard profile.allowsAnyCloud, !profile.enforcesTorAndCover else { return }
            AppSettings.standard.cover.toggle()
        case .newChat:
            openNewChat(mode: nil)
        case .newLocalChat:
            openNewChat(mode: .llama)
        case .newNearChat:
            openNewChat(mode: .near)
        case .newTokenChat:
            openNewChat(mode: .token)
        case .newAnonChat:
            openNewChat(mode: .v)
        case .openFunds:
            guard profile.allowsAnyCloud else { showSettings(on: .general); return }
            showFunds()
        case .openTour:
            showTour()
        case .openSettings:
            showSettings()
        case .openServing:
            #if DARKBLOOM
            showDarkbloom()
            #else
            showChat()
            #endif
        }
        publishWidgetSnapshot()
    }

    /// Publishes non-sensitive operational status to the shared App Group so
    /// Control Center switches and the Desktop Privacy Posture Widget stay live.
    func startWidgetSync() {
        publishWidgetSnapshot()
        Task { [unowned self, supervisor, download] in
            for await _ in Observations({
                #if DARKBLOOM
                (
                    supervisor.phase,
                    supervisor.startStep,
                    AppSettings.standard.cover,
                    download.state,
                    self.madeChat?.kind,
                    self.madeChat?.payer.expiry,
                    self.madeDarkbloomMode?.state == .serving,
                    self.madeDarkbloomMode?.snapshot?.liveMetrics?.resolvedTPS,
                    self.madeDarkbloomMode?.snapshot?.liveMetrics?.resolvedRequests
                )
                #else
                (
                    supervisor.phase,
                    supervisor.startStep,
                    AppSettings.standard.cover,
                    download.state,
                    self.madeChat?.kind,
                    self.madeChat?.payer.expiry
                )
                #endif
            }) {
                #if DARKBLOOM
                if let dm = self.madeDarkbloomMode {
                    self.menuBarIndicator.isDarkbloomServing = dm.state == .serving
                }
                #endif
                self.publishWidgetSnapshot()
            }
        }
    }

    func publishWidgetSnapshot() {
        let phase = supervisor.phase
        let phaseRaw: String = switch phase {
        case .running: "running"
        case .preparing: "preparing"
        case .paused: "paused"
        case .ready: "ready"
        case .stopping: "stopping"
        case .needsAttention: "needsAttention"
        }
        let activeKind = madeChat?.kind ?? .llama
        let activeMode: String = switch activeKind {
        case .llama: "local"
        case .near: "near"
        case .token: "token"
        case .v: "v"
        }
        let localReady = downloads.contains { $0.state == .installed }
        let expiryDays: Int? = madeChat?.payer.expiry.map { expiry in
            max(0, Int(expiry.timeIntervalSinceNow / 86_400))
        }
        #if DARKBLOOM
        let servingActive = madeDarkbloomMode.map { $0.state == .serving }
        let servingModel = madeDarkbloomMode?.recommended?.displayName
        let servingTPS = madeDarkbloomMode?.snapshot?.liveMetrics?.resolvedTPS
        let servingRequests = madeDarkbloomMode?.snapshot?.liveMetrics?.resolvedRequests
        #else
        let servingActive: Bool? = nil
        let servingModel: String? = nil
        let servingTPS: Double? = nil
        let servingRequests: Int? = nil
        #endif
        let snapshot = WidgetSnapshot(
            phaseRaw: phaseRaw,
            phaseTitle: phase.title,
            startStepTitle: phase.state == .preparing ? supervisor.startStep?.menuTitle : nil,
            coverEnabled: AppSettings.standard.cover,
            activeMode: activeMode,
            localReady: localReady,
            anonVExpiryDays: expiryDays,
            servingActive: servingActive,
            servingModel: servingModel,
            servingTPS: servingTPS,
            servingRequests: servingRequests,
            updatedAt: .now
        )
        WidgetBridge.writeSnapshot(snapshot)
        WidgetCenter.shared.reloadAllTimelines()
        ControlCenter.shared.reloadAllControls()
    }

    func registerWidgetCommandObserver() {
        let center = CFNotificationCenterGetDarwinNotifyCenter()
        CFNotificationCenterAddObserver(
            center,
            nil,
            { _, _, _, _, _ in
                Task { @MainActor in
                    guard let command = WidgetBridge.takePendingCommand() else { return }
                    AppDelegate.current?.handleWidgetCommand(command)
                }
            },
            WidgetBridge.darwinCommandNotification as CFString,
            nil,
            .deliverImmediately
        )
    }
}
