import AppKit
import CloakChat
import CloakControl
#if DARKBLOOM
import CloakDarkbloom
#endif
import CloakDoor
import CloakSupervisor
import os
import SwiftUI

/// Launch, reopen, opened links and quit.
extension AppDelegate {
    private static let welcomed = "welcomed"

    func applicationDidFinishLaunching(_ notification: Notification) {
        if PerfBench.isActive { PerfBench.launchCodeBeginMs = Speed.millisecondsSinceLaunch() }
        Speed.sinceLaunch("launch code begins")
        signal(SIGPIPE, SIG_IGN)
        UserDefaults.standard.register(defaults: ["NSInitialToolTipDelay": 1000])
        NSWindow.allowsAutomaticWindowTabbing = false
        Self.current = self
        let chatFolder = Launch.layout.conversations
        if FileManager.default.fileExists(atPath: chatFolder.appending(path: "phone-handoff.sealed").path) {
            Task {
                if let key = try? await Keychain.find() {
                    conversations.phone.configure(folder: chatFolder, key: key, settings: .standard)
                    conversations.phone.attachCompanion(chat: conversations)
                }
            }
        }
        logger.notice("opened \(Launch.manifest.release, privacy: .public) (\(Launch.manifest.build, privacy: .public))")
        door.setPaused(AppSettings.standard.doorPaused)
        menu = StatusMenu(
            supervisor: supervisor, download: download, settings: .standard, door: door, indicator: menuBarIndicator,
            showChat: showChat, showConnectedApps: showAgents, showLocalWorkspace: showLocalWorkspace,
            showShieldedWallet: showShieldedWallet, inspectDoorRequest: inspectDoorRequest, showFunds: showCloudAndFunds,
            showTour: showTour, showDetails: showDetails, showSettings: showSettings,
            showCommandWheel: { [unowned self] in self.presentCommandWheel() },
            checkForUpdates: updates.check,
            submitPrompt: { [unowned self] text in conversations.compose(text); showChat() },
            tryCloudModel: { [unowned self] in
                guard AppSettings.standard.securityProfile.allowsAnyCloud else { showSettings(on: .general); return }
                let target: Chat.Kind = AppSettings.standard.securityProfile == .anonCloud ? .v : .near
                if conversations.isOpen { conversations.selectMode(target) } else { conversations.kind = target }
                showChat(); publishWidgetSnapshot()
            },
            selectMode: { [unowned self] mode in
                if conversations.isOpen { conversations.selectMode(mode) }
                else if conversations.isModeAllowed(mode) { conversations.kind = mode }
                publishWidgetSnapshot()
            },
            activeMode: { [unowned self] in madeChat?.kind ?? .llama },
            fundsBadge: { [unowned self] in
                guard let chat = madeChat else { return nil }
                return UnifiedBalanceBuilder.snapshot(
                    settings: .standard, wallet: chat.wallet, veniceMode: chat.veniceMode,
                    surplusMode: chat.surplusMode, arcMode: chat.arcMode, payer: chat.payer, nearMode: nearMode
                ).menuBadge
            },
            cloudCreditGlance: { [unowned self] in makeCloudCreditGlance() },
            menuStatusSnapshot: { [unowned self] in makeMenuStatusSnapshot() })

        Task { [door] in for await paused in Observations({ AppSettings.standard.doorPaused }) { door.setPaused(paused) } }
        if !Places.isDev { startWidgetSync(); registerWidgetCommandObserver() }
        _ = prompt
        _ = commandWheel
        Notifier.shared.onOpen = { [unowned self] conversation in
            if let conversation { conversations.show(conversation) }
            showChat()
        }
        Notifier.shared.start()
        noticeFinishedDownloads()
        supervisor.allowStart = { AppSettings.standard.securityProfile.allowsAnyCloud }
        supervisor.allowDirectCloud = { AppSettings.standard.securityProfile == .privateCloud }
        supervisor.persistEncryptedKVCache = { AppSettings.standard.persistEncryptedKVCache }
        supervisor.door = { [door] socket in door.accept(guest: socket) }
        Task { [door] in await door.refreshSpendSnapshot() }
        do {
            server = try ControlServer(path: Places.socket) { [supervisor] request in await supervisor.handle(request) }
        } catch {
            logger.error("cannot serve the control channel: \(String(describing: error), privacy: .public)")
            Launch.stop("Cloak can't open.", "Quit Cloak, then open it again.")
        }
        startLaunchObservers()
        Launch.networkMonitor.start {
            let sup = Launch.supervisor, wallet = ShieldedWallet.shared
            var torPIDs: Set<pid_t> = []
            if let p = sup.torPID { torPIDs.insert(p) }
            if let p = wallet.torPID { torPIDs.insert(p) }
            let cloudTorStarting: Bool = if case .preparing = sup.phase { sup.startStep == .tor } else { false }
            return NetworkTrafficMonitor.PolicyInput(
                profileRaw: AppSettings.standard.securityProfile.rawValue,
                cloudTorRunning: sup.torSocket != nil,
                cloudTorStarting: cloudTorStarting,
                walletTorRunning: wallet.torPosture == .connected,
                walletTorStarting: wallet.torPosture == .bootstrapping,
                knownTorPIDs: torPIDs
            )
        }
        if PerfBench.isActive { PerfBench.menuBarReadyMs = Speed.millisecondsSinceLaunch() }
        Speed.sinceLaunch("menu bar ready")
        Task { _ = await LoginItem.fresh() }
        DispatchQueue.main.async { [weak self] in NSUpdateDynamicServices(); self?.prompt.warmPanel() }
        if AppSettings.standard.doorNeuralPII { Task { NeuralPIIManager.shared.refreshInstallState(loadIfPresent: true) } }
        if PerfBench.isActive { PerfBench.runIfRequested(delegate: self); return }
        if MoveToApplications.promptIfNeeded() { return }
        #if CLOAK_SHIELDED_WALLET_DEV
        if Places.isWalletPreview {
            UserDefaults.standard.set(true, forKey: Self.welcomed)
            showShieldedWallet()
            return
        }
        #endif
        if !UserDefaults.standard.bool(forKey: Self.welcomed) {
            UserDefaults.standard.set(true, forKey: Self.welcomed)
            AppSettings.standard.releaseNotesSeen = ReleaseNotes.current?.version
            if !conversations.firstLocalDownload.fits { conversations.kind = .near }
            conversations.showingTour = true
            showChat()
        } else if AppSettings.standard.depositExpires != nil {
            _ = conversations
        }
    }

    private func makeCloudCreditGlance() -> CloudCreditGlance? {
        let settings = AppSettings.standard
        guard settings.securityProfile.allowsAnyCloud, let chat = madeChat else { return nil }
        let now = Date.now
        if settings.securityProfile.allowsZkAPI, let band = chat.payer.band(at: now) {
            switch band {
            case .due:
                return CloudCreditGlance(title: "Anon Inference deposit expired", detail: "Withdraw ETH now in Funds",
                                         badgeText: "Withdraw", tone: .blocked, symbol: "exclamationmark.triangle.fill")
            case .near:
                let countdown = chat.payer.expiryCountdownText(now: now) ?? "Expiring soon"
                return CloudCreditGlance(title: "Anon Inference deposit expiring", detail: "\(countdown) · Withdraw before expiry",
                                         badgeText: "Soon", tone: .attention, symbol: "clock.badge.exclamationmark")
            case .far: break
            }
        }
        if settings.securityProfile.allowsTokenInference, settings.venicePays == .key, chat.veniceMode.hasKey == true {
            switch chat.veniceMode.accountReadiness(at: now) {
            case .expired:
                return CloudCreditGlance(title: "Venice API key expired", detail: "Replace key in Funds → Venice",
                                         badgeText: "Expired", tone: .blocked, symbol: "key.slash.fill")
            case .accessDenied:
                return CloudCreditGlance(title: "Venice access denied", detail: "Check API key permissions in Funds",
                                         badgeText: "Denied", tone: .blocked, symbol: "exclamationmark.shield.fill")
            case .ready(let account):
                if let diem = account.diem {
                    let refresh = account.nextRefreshText(now: now).map { "Refreshes \($0.lowercased())" } ?? "Daily DIEM credit active"
                    return CloudCreditGlance(title: "Venice · \(VeniceAccountCreditSection.formatDIEM(diem)) DIEM", detail: refresh,
                                             badgeText: "Ready", tone: .ready, symbol: "bolt.shield.fill")
                }
                if let usd = account.usd {
                    return CloudCreditGlance(title: "Venice · \(usd.formatted(.currency(code: "USD"))) credits", detail: "Account credits active",
                                             badgeText: "Ready", tone: .ready, symbol: "bolt.shield.fill")
                }
            case .zeroCredit(let account):
                let refresh = account.nextRefreshText(now: now).map { "Refreshes \($0.lowercased())" } ?? "Check DIEM / credits in Funds"
                return CloudCreditGlance(title: "Venice · 0 credits left", detail: refresh,
                                         badgeText: "Empty", tone: .attention, symbol: "bolt.shield")
            case .noKey, .keychainUnreadable, .uncheckedSaved, .checkFailed: break
            }
        }
        return nil
    }

    private func makeMenuStatusSnapshot() -> CloakMenuStatus.Snapshot {
        let activeLocalMissing: Bool = AppSettings.standard.externalLocalSelection == nil
            && (madeChat.map { $0.llamaBlock != nil } ?? (download.state != .installed))
        return CloakMenuStatus.Snapshot(
            localRequests: (madeChat?.activeLocalRequestCount ?? 0) + door.activeLocalRequestCount,
            cloudRequests: (madeChat?.activeCloudRequestCount ?? 0) + door.activeCloudRequestCount,
            transcribingLocally: madeChat?.isTranscribingLocally ?? false,
            torStarting: supervisor.phase.state == .preparing,
            torStartingStep: supervisor.startStep?.menuTitle,
            torNeedsAttention: supervisor.phase.state == .needsAttention,
            connectedAppsPaused: door.isPaused,
            localModelMissing: activeLocalMissing,
            modelDownloading: download.isUnderWay || (madeChat?.downloads.contains(where: \.isUnderWay) ?? false),
            servingActive: menuBarIndicator.isAnyServing)
    }

    private func startLaunchObservers() {
        Task { [unowned self, supervisor] in
            for await _ in Observations({
                (supervisor.phase == .running, supervisor.phase.state == .stopping, AppSettings.standard.doorPayment,
                 AppSettings.standard.nearTor, AppSettings.standard.tokenTor, AppSettings.standard.securityProfile,
                 AppSettings.standard.doorPort, Places.isWalletPreview && AppSettings.standard.doorPaused, self.door.apps)
            }) { turnDoor() }
        }
        Task { [unowned self] in
            for await _ in Observations({
                (AppSettings.standard.doorPayment, AppSettings.standard.securityProfile, AppSettings.standard.answerModel,
                 AppSettings.standard.nearModel, AppSettings.standard.veniceModel, AppSettings.standard.surplusModel,
                 AppSettings.standard.doorModel, AppSettings.standard.doorPort, AppSettings.standard.externalLocalSelection, self.door.apps)
            }) { syncPrimeAgentProfileIfWired() }
        }
        Task { [supervisor] in
            for await _ in Observations({ (supervisor.phase == .running, AppSettings.standard.cover) }) { supervisor.syncCover() }
        }
        Task {
            for await enabled in Observations({ AppSettings.standard.clipboardSecretGuard }) {
                ClipboardSecretGuard.shared.setEnabled(enabled)
            }
        }
        Task { [folderRAGWatcher] in
            for await folders in Observations({
                ProjectProfileResolver.effectiveApprovedFolders(
                    active: AppSettings.standard.activeProjectProfile, globalFolders: AppSettings.standard.localApprovedFolders)
            }) { folderRAGWatcher.watch(folders: folders) }
        }
        #if DARKBLOOM
        if Darkbloom.systemFits, FileManager.default.fileExists(atPath: Darkbloom.cli.path) { _ = darkbloomMode }
        #endif
        NSApp.servicesProvider = servicesProvider
        Task { [unowned self, supervisor] in
            for await profile in Observations({ AppSettings.standard.securityProfile }) {
                if !profile.allowsAnyCloud,
                   supervisor.phase == .running || supervisor.phase.state == .preparing || supervisor.phase == .stopping(.restart) {
                    _ = supervisor.send(.pause)
                }
                if profile == .localOnly { supervisor.shredEncryptedKVCache(force: true) }
                if !profile.allowsTokenInference {
                    self.madeChat?.veniceMode.clearSensitiveState()
                    self.madeChat?.surplusMode.clearSensitiveState()
                    self.madeChat?.wallet.clearSensitiveState()
                }
                if !profile.allowsNear { self.madeChat?.nearMode.clearSensitiveState(); self.near.stop() }
                if profile != .privateCloud {
                    supervisor.stopDirectSender()
                    self.madeChat?.arcMode.clearSensitiveState()
                } else if AppSettings.standard.walletTermsAccepted {
                    Task { await self.madeChat?.arcMode.refresh() }
                }
                #if DARKBLOOM
                if !profile.allowsNetworkServing, let dm = self.madeDarkbloomMode, dm.servingMode == .network {
                    dm.setServingMode(.localOnly)
                }
                #endif
                self.madeSGLNodeMode?.enforceSecurityProfile(allowsNetworkServing: profile.allowsNetworkServing)
                if profile == .localOnly { self.madeChat?.phone.stop() }
                self.madeChat?.phone.syncBonjour(settings: .standard)
            }
        }
        NSWorkspace.shared.notificationCenter.addObserver(forName: NSWorkspace.willSleepNotification, object: nil, queue: .main) { [weak self, supervisor] _ in
            MainActor.assumeIsolated { self?.madeChat?.voice.stopAll(); self?.madeSGLNodeMode?.stop(); _ = supervisor.send(.sleep) }
        }
        NotificationCenter.default.addObserver(forName: NSWindow.willMiniaturizeNotification, object: nil, queue: .main) { notification in
            guard let window = notification.object as? ClosingWindow else { return }
            MainActor.assumeIsolated {
                let name = window.contentViewController is NSHostingController<SettingsView> ? "Settings" : window.title
                window.miniwindowTitle = "Cloak - \(name)"
            }
        }
    }

    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows flag: Bool) -> Bool {
        if !flag { showChat() }
        return true
    }

    func application(_ application: NSApplication, open urls: [URL]) {
        for url in urls {
            if url.scheme == "cloak", url.host == "credits" { showCredits() }
            else if let command = WidgetBridge.command(from: url) { handleWidgetCommand(command) }
        }
    }

    private func noticeFinishedDownloads() {
        Task { [unowned self] in
            var wasUnderWay: Set<String> = []
            for await underWay in Observations({ Set(self.downloads.filter(\.isUnderWay).map(\.model.name)) }) {
                for download in downloads where wasUnderWay.contains(download.model.name) && download.state == .installed {
                    guard AppSettings.standard.notifyWhenReady, !isChatWindowVisibleAndKey else { continue }
                    Notifier.shared.post(id: "sh.regents.cloak.ready.\(download.model.name)", title: "\(download.model.label) is ready.")
                }
                wasUnderWay = underWay
            }
        }
    }

    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        Launch.networkMonitor.stop()
        ShieldedWallet.shared.stopForQuit()
        madeChat?.keepDraft()
        #if DARKBLOOM
        darkbloomQoSMonitor.stop(darkbloom: madeDarkbloomMode, sgl: madeSGLNodeMode)
        #else
        darkbloomQoSMonitor.stop(sgl: madeSGLNodeMode)
        #endif
        let sglForQuit = madeSGLNodeMode
        near.stop()
        madeChat?.phone.stop()
        let pendingDoor = doorTurn
        supervisor.quit { [server, door, logger, sglForQuit] in
            server?.close()
            Task {
                await sglForQuit?.stopForQuit()
                await pendingDoor?.value
                await door.close()
                logger.notice("quit")
                NSApp.reply(toApplicationShouldTerminate: true)
            }
        }
        return .terminateLater
    }
}
