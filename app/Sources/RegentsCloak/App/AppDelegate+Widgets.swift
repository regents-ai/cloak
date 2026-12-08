import AppKit
import CloakControl
import WidgetKit

/// Widget commands and snapshots.
extension AppDelegate {
    func handleWidgetCommand(_ command: WidgetCommand) {
        let profile = AppSettings.standard.securityProfile
        switch command {
        case .start: guard profile.allowsAnyCloud else { return }; supervisor.send(.start)
        case .pause: supervisor.send(.pause)
        case .toggleTor:
            if supervisor.phase == .running || supervisor.phase.state == .preparing { supervisor.send(.pause) }
            else if profile.allowsAnyCloud { supervisor.send(.start) }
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
        publishWidgetSnapshot()
    }

    func startWidgetSync() {
        publishWidgetSnapshot()
        Task { [unowned self, supervisor, download] in
            for await _ in Observations({
                #if DARKBLOOM
                (supervisor.phase, supervisor.startStep, AppSettings.standard.cover, download.state,
                 self.madeChat?.kind, self.madeChat?.payer.expiry,
                 self.madeDarkbloomMode?.state == .serving,
                 self.madeSGLNodeMode?.isServing == true,
                 self.madeDarkbloomMode?.snapshot?.liveMetrics?.resolvedTPS,
                 self.madeDarkbloomMode?.snapshot?.liveMetrics?.resolvedRequests)
                #else
                (supervisor.phase, supervisor.startStep, AppSettings.standard.cover, download.state,
                 self.madeChat?.kind, self.madeChat?.payer.expiry,
                 self.madeSGLNodeMode?.isServing == true)
                #endif
            }) {
                #if DARKBLOOM
                if let dm = self.madeDarkbloomMode { self.menuBarIndicator.isDarkbloomServing = dm.state == .serving }
                #endif
                self.menuBarIndicator.isSGLServing = self.madeSGLNodeMode?.isServing == true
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
        let sglActive = madeSGLNodeMode?.isServing == true
        #if DARKBLOOM
        let dbActive = madeDarkbloomMode?.state == .serving
        let servingActive: Bool? = sglActive ? true : dbActive
        let servingModel = sglActive ? madeSGLNodeMode?.modelName : madeDarkbloomMode?.recommended?.displayName
        let servingTPS = sglActive ? nil : madeDarkbloomMode?.snapshot?.liveMetrics?.resolvedTPS
        let servingRequests = sglActive ? madeSGLNodeMode?.nodeStatus?.jobsCompleted.map(Int.init) : madeDarkbloomMode?.snapshot?.liveMetrics?.resolvedRequests
        #else
        let servingActive: Bool? = sglActive ? true : nil, servingModel = sglActive ? madeSGLNodeMode?.modelName : nil
        let servingTPS: Double? = nil, servingRequests = sglActive ? madeSGLNodeMode?.nodeStatus?.jobsCompleted.map(Int.init) : nil
        #endif
        WidgetBridge.writeSnapshot(WidgetSnapshot(
            phaseRaw: phaseRaw, phaseTitle: phase.title,
            startStepTitle: phase.state == .preparing ? supervisor.startStep?.menuTitle : nil,
            coverEnabled: AppSettings.standard.cover, activeMode: activeMode,
            localReady: downloads.contains { $0.state == .installed }, anonVExpiryDays: expiryDays,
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
                    guard let command = WidgetBridge.takePendingCommand() else { return }
                    AppDelegate.current?.handleWidgetCommand(command)
                }
            },
            WidgetBridge.darwinCommandNotification as CFString, nil, .deliverImmediately)
    }
}
