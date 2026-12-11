import AppKit
import CloakAntseed
import CloakChat
import CloakControl
#if DARKBLOOM
import CloakDarkbloom
#endif
import CloakDoor
import CloakFFI
import CloakSupervisor
import os
import SwiftUI

/// Launch, reopen, opened links and quit.
extension AppDelegate {
    private static let welcomed = "welcomed"

    func applicationDidFinishLaunching(_ notification: Notification) {
        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
        if let i = CommandLine.arguments.firstIndex(of: "--break-ui-snapshot"), i + 1 < CommandLine.arguments.count {
            BreakUISnapshotRunner.run(outDir: CommandLine.arguments[i + 1], app: self); NSApp.terminate(nil); return
        }
        #endif
        if PerfBench.isActive { PerfBench.launchCodeBeginMs = Speed.millisecondsSinceLaunch() }
        Speed.sinceLaunch("launch code begins")
        signal(SIGPIPE, SIG_IGN)
        UserDefaults.standard.register(defaults: ["NSInitialToolTipDelay": 1000])
        NSWindow.allowsAutomaticWindowTabbing = false
        ModalOutsideClickMonitor.shared.install()
        Self.current = self
        if ColonyWorker.needsRecovery(in: .standard) || UserDefaults.standard.data(forKey: "antseed.processes") != nil {
            _ = antseedMode
        }
        AppWindow.applyPresentationPreferences(settings: .standard)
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
        menuBarIndicator.modelDownloads = downloads.filter { !$0.rewords }
        menu = StatusMenu(
            supervisor: supervisor, download: download, settings: .standard, door: door, indicator: menuBarIndicator,
            updateAvailability: updates.availability,
            showChat: showChat, showLocalWork: { [unowned self] in self.showLocalWork() }, showConnectedApps: showAgents, showLocalWorkspace: showLocalWorkspace,
            showShieldedWallet: showShieldedWallet, inspectDoorRequest: inspectDoorRequest, showFunds: showCloudAndFunds,
            showTour: showTour, showDetails: showDetails, showSettings: showSettings,
            showCommandWheel: { [unowned self] in self.presentCommandWheel() },
            checkForUpdates: { [unowned self] in self.showUpdatesInSettings() },
            refreshUpdateAvailability: { [unowned self] in self.updates.refreshAvailabilityIfAllowed() },
            submitPrompt: { [unowned self] text in conversations.compose(text); showChat() },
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
        Notifier.shared.onOpenTaskmarket = { [unowned self] _ in
            self.showLocalWork(tab: .taskmarket)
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
        Launch.networkMonitor.start { [weak self] in
            let sup = Launch.supervisor, wallet = ShieldedWallet.shared
            var torPIDs: Set<pid_t> = []
            if let p = sup.torPID { torPIDs.insert(p) }
            if let p = wallet.torPID { torPIDs.insert(p) }
            let cloudTorStarting: Bool = if case .preparing = sup.phase { sup.startStep == .tor } else { false }
            let modelDownloading = (self?.downloads.contains(where: \.isUnderWay) ?? false)
                || (self?.adapterDownloads.values.contains(where: \.isUnderWay) ?? false)
                || !OfflineDataManager.shared.activeDownloads.isEmpty
            struct ShareFlags: Decodable { let httpsActive, p2pDownloadActive, p2pSeedActive: Bool }
            let sf: ShareFlags? = try? CloakFFI.invoke("models.share_telemetry_flags")
            return NetworkTrafficMonitor.PolicyInput(
                profileRaw: AppSettings.standard.securityProfile.rawValue,
                cloudTorRunning: sup.torSocket != nil,
                cloudTorStarting: cloudTorStarting,
                walletTorRunning: wallet.torPosture == .connected,
                walletTorStarting: wallet.torPosture == .bootstrapping,
                knownTorPIDs: torPIDs,
                provisioningActive: modelDownloading || (sf?.httpsActive ?? false),
                offlineSessionEnforced: AppSettings.standard.offlineSessionEnforced,
                p2pDownloadGrantActive: sf?.p2pDownloadActive ?? false,
                p2pSharingGrantActive: sf?.p2pSeedActive ?? false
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
            if !conversations.recommendedLocalDownload.fits { conversations.kind = .near }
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
            servingActive: menuBarIndicator.isDarkbloomServing)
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
            var wasLocalOnly = false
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
                if let antseed = self.madeAntseedMode { Task { await antseed.enforce(allowsCloud: profile.allowsCloudIntegrations, allowsServing: profile.allowsNetworkServing) } }
                #if DARKBLOOM
                self.madeDarkbloomMode?.enforceSecurityProfile(allowsNetworkServing: profile.allowsNetworkServing)
                #endif
                if profile == .localOnly { wasLocalOnly = true; self.madeChat?.phone.stop() } else {
                    self.madeChat?.phone.syncBonjour(settings: .standard)
                    let chatFolder = Launch.layout.conversations
                    if wasLocalOnly {
                        wasLocalOnly = false
                        if FileManager.default.fileExists(atPath: chatFolder.appending(path: "phone-handoff.sealed").path) {
                            Task { [weak self] in
                                guard let self else { return }
                                if let phone = self.madeChat?.phone { await phone.refresh() }
                                else if let key = try? await Keychain.find() { self.conversations.phone.configure(folder: chatFolder, key: key, settings: .standard); self.conversations.phone.attachCompanion(chat: self.conversations) }
                            }
                        }
                    }
                }
            }
        }
        Task {
            struct PolicyPair: Equatable { let profileRaw: String; let offline: Bool }
            let dir = Launch.layout.support.path
            for await pair in Observations({ PolicyPair(profileRaw: AppSettings.standard.securityProfile.rawValue, offline: AppSettings.standard.offlineSessionEnforced) }) {
                // Both receivers apply changes in arrival order. Finish this pair before reading the next one.
                await Task.detached(priority: .userInitiated) { [logger] in
                    struct MReq: Encodable { let securityProfile: String; let offlineSessionEnforced: Bool }
                    struct SReq: Encodable { let dataDir, securityProfile: String; let offlineSessionEnforced: Bool }
                    struct Ignored: Decodable {}
                    do { let _: Ignored = try CloakFFI.invoke("models.sync_policy", params: MReq(securityProfile: pair.profileRaw, offlineSessionEnforced: pair.offline)) }
                    catch { logger.error("Could not apply model download settings") }
                    do { let _: Ignored = try CloakFFI.invoke("models.share_sync_policy", params: SReq(dataDir: dir, securityProfile: pair.profileRaw, offlineSessionEnforced: pair.offline)) }
                    catch { logger.error("Could not apply model sharing settings") }
                }.value
            }
        }
        NSWorkspace.shared.notificationCenter.addObserver(forName: NSWorkspace.willSleepNotification, object: nil, queue: .main) { [weak self, supervisor] _ in
            MainActor.assumeIsolated { self?.madeChat?.voice.stopAll(); _ = supervisor.send(.sleep) }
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
            if (url.scheme == "cloak" || url.scheme == "cloak-dev"), url.host == "oauth", url.path == "/orbio/callback" {
                orbioMode.handleOAuthCallback(url: url)
                showPrivateCloudSettings(.orbio)
            } else if url.scheme == "cloak", url.host == "credits" { showCredits() }
            else if let dispatched = WidgetBridge.dispatchedCommand(from: url) { handleExternalURLCommand(dispatched.command, id: dispatched.id, authenticated: WidgetBridge.hasValidToken(in: url)) }
        }
    }

    private func noticeFinishedDownloads() {
        Task { [unowned self] in
            var previous = downloads.map { ($0.state, $0.isReplacing) }
            for await states in Observations({ self.downloads.map { ($0.state, $0.isReplacing) } }) {
                for (download, (old, wasReplacing)) in zip(downloads, previous) where old != download.state {
                    let name = download.model.name
                    // Cancel also restores .installed, but only a completed swap verifies the replacement.
                    if download.state != .installed || (wasReplacing && download.verification != .verified) {
                        menuBarIndicator.finishedModels.remove(name)
                        continue
                    }
                    if !download.rewords { menuBarIndicator.finishedModels.insert(name) }
                    if case .stopped = old { continue }
                    guard AppSettings.standard.shouldNotify(.download), !isChatWindowVisibleAndKey else { continue }
                    Notifier.shared.post(id: "sh.regents.cloak.ready.\(download.model.name)", title: "\(download.model.label) installed.", category: .download)
                }
                previous = states
            }
        }
    }

    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        Launch.networkMonitor.stop()
        ShieldedWallet.shared.stopForQuit()
        ZcashWallet.shared.stopForQuit()
        madeChat?.keepDraft()
        let antseedToStop = madeAntseedMode
        #if DARKBLOOM
        let darkbloomToStop = madeDarkbloomMode
        darkbloomQoSMonitor.stop(mode: madeDarkbloomMode)
        #endif
        near.stop()
        madeChat?.phone.stop()
        let pendingDoor = doorTurn
        supervisor.quit { [server, door, logger] in
            server?.close()
            Task {
                await antseedToStop?.stopForQuit()
                #if DARKBLOOM
                await darkbloomToStop?.stopNetworkServingForQuit()
                #endif
                let shareDir = Launch.layout.support.path
                await Task.detached(priority: .userInitiated) {
                    struct StopReq: Encodable { let dataDir: String; let id: String? }
                    struct Ignored: Decodable {}
                    let _: Ignored? = try? CloakFFI.invoke("models.share_stop", params: StopReq(dataDir: shareDir, id: nil))
                }.value
                await pendingDoor?.value
                await door.close()
                logger.notice("quit")
                NSApp.reply(toApplicationShouldTerminate: true)
            }
        }
        return .terminateLater
    }
}
