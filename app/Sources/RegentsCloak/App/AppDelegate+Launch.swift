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
        if AppSettings.standard.effectiveSecurityProfile.allowsCloudIntegrations,
           FileManager.default.fileExists(atPath: chatFolder.appending(path: "phone-handoff.sealed").path) {
            Task {
                guard AppSettings.standard.effectiveSecurityProfile.allowsCloudIntegrations else { return }
                if let key = try? await Keychain.find() {
                    guard AppSettings.standard.effectiveSecurityProfile.allowsCloudIntegrations else { return }
                    conversations.phone.configure(folder: chatFolder, key: key, settings: .standard)
                    conversations.phone.attachCompanion(chat: conversations)
                }
            }
        }
        logger.notice("opened \(Launch.manifest.release, privacy: .public) (\(Launch.manifest.build, privacy: .public))")
        door.setPaused(AppSettings.standard.doorPaused)
        menuBarIndicator.modelDownloads = downloads.filter { !$0.rewords }
        let menuActions = MenuPanelController.Actions(
            showChat: showChat, showLocalWork: { [unowned self] in self.showLocalWork() }, showConnectedApps: showAgents, showLocalWorkspace: showLocalWorkspace,
            showShieldedWallet: showShieldedWallet, inspectDoorRequest: inspectDoorRequest, showFunds: showCloudAndFunds,
            showTour: showTour, showDetails: showDetails, showSettings: showSettings,
            showCommandWheel: { [unowned self] in self.presentCommandWheel() },
            checkForUpdates: { [unowned self] in self.showUpdatesInSettings() },
            refreshUpdateAvailability: { [unowned self] in self.updates.refreshAvailabilityIfAllowed() },
            selectMode: { [unowned self] mode in
                if conversations.isOpen { conversations.selectMode(mode) }
                else if conversations.isModeAllowed(mode) { conversations.kind = mode }
                publishWidgetSnapshot()
            },
            activeMode: { [unowned self] in madeChat?.kind ?? .llama },
            lastChat: { AppDelegate.current.lastChat?.at },
            continueLastChat: { AppDelegate.current.continueLastChat() },
            fundsBadge: { [unowned self] in
                guard let chat = madeChat else { return nil }
                return UnifiedBalanceBuilder.snapshot(
                    settings: .standard, wallet: chat.wallet, veniceMode: chat.veniceMode,
                    surplusMode: chat.surplusMode, arcMode: chat.arcMode, payer: chat.payer, nearMode: nearMode
                ).menuBadge
            },
            cloudCreditGlance: { [unowned self] in makeCloudCreditGlance() },
            menuStatusSnapshot: { [unowned self] in makeMenuStatusSnapshot() })
        menu = StatusMenu(
            supervisor: supervisor, download: download, settings: .standard, door: door, indicator: menuBarIndicator,
            updateAvailability: updates.availability, actions: menuActions)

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
        Notifier.shared.onOpenIMD = { [unowned self] _ in
            self.showLocalWork(tab: .imd)
        }
        Notifier.shared.onOpenPOIDH = { [unowned self] target in
            self.showLocalWork(tab: .poidh)
            if let target, !target.isEmpty {
                NotificationCenter.default.post(name: .cloakPoidhNotificationTarget, object: target)
            }
        }
        Notifier.shared.start()
        noticeFinishedDownloads()
        supervisor.allowStart = { AppSettings.standard.effectiveSecurityProfile.allowsAnyCloud }
        supervisor.allowDirectCloud = { AppSettings.standard.effectiveSecurityProfile == .privateCloud }
        supervisor.isParanoidModeLocked = { AppSettings.standard.paranoidModeEnabled }
        supervisor.runtimePacks.fundsTransportResolver = { id, allowTorAutoStart in
            switch id {
            case .zcash: try await ZcashWallet.shared.runtimePackTransport(allowTorAutoStart: allowTorAutoStart)
            case .privacyPoolsV2: try await ShieldedWallet.shared.runtimePackTransport(allowTorAutoStart: allowTorAutoStart)
            case .aztec: try await AztecWallet.shared.runtimePackTransport(allowTorAutoStart: allowTorAutoStart)
            case .zama: try await ZamaWallet.shared.runtimePackTransport()
            case .seal: try await SealSession.shared.runtimePackTransport(allowTorAutoStart: allowTorAutoStart)
            default: .offline
            }
        }
        supervisor.runtimePacks.onPackInstallFinished = { id in
            switch id {
            case .privacyPoolsV2: ShieldedWallet.ifInitialized?.stopTemporaryPackTorIfHidden()
            case .zcash: ZcashWallet.ifInitialized?.stopTemporaryPackTorIfIdle()
            case .aztec: AztecWallet.ifInitialized?.stopTemporaryPackTorIfIdle()
            case .seal: SealSession.ifInitialized?.stopTemporaryPackTorIfIdle()
            default: break
            }
        }
        supervisor.runtimePacks.needsTorBeforeDownload = { [weak supervisor] id in
            let mainTorUp = !(supervisor?.torSocket ?? "").isEmpty
            if mainTorUp { return false }
            switch id {
            case .privacyPoolsV2: return ShieldedWallet.currentTransportDecision == .torRequired
            case .zcash: return ZcashWallet.currentTransportDecision == .torRequired
            case .aztec: return AztecWallet.currentTransportDecision == .torRequired
            case .seal: return SealSession.ifInitialized?.activeTorSocket == nil
            default: return AppSettings.standard.effectiveSecurityProfile == .anonCloud
            }
        }
        supervisor.runtimePacks.transportResolver = { [weak supervisor] _, allowTorAutoStart in
            switch AppSettings.standard.effectiveSecurityProfile {
            case .localOnly: return .offline
            case .anonCloud:
                if let sock = supervisor?.torSocket, !sock.isEmpty { return .torUnixSocket(path: sock) }
                guard allowTorAutoStart, let supervisor else {
                    return .torRequiredUnavailable("Anon only routes all downloads over Tor. Start Tor above to download over Tor.")
                }
                if supervisor.phase == .paused || supervisor.phase == .ready { supervisor.send(.start) }
                for await _ in Observations({ (supervisor.torSocket, supervisor.phase, AppSettings.standard.effectiveSecurityProfile) }) {
                    try Task.checkCancellation()
                    switch AppSettings.standard.effectiveSecurityProfile {
                    case .localOnly: return .offline
                    case .privateCloud: return .direct
                    case .anonCloud: break
                    }
                    if let sock = supervisor.torSocket, !sock.isEmpty { return .torUnixSocket(path: sock) }
                    if supervisor.phase == .paused || supervisor.phase == .ready || supervisor.phase.state == .needsAttention { break }
                }
                switch AppSettings.standard.effectiveSecurityProfile {
                case .localOnly: return .offline
                case .privateCloud: return .direct
                case .anonCloud:
                    if let sock = supervisor.torSocket, !sock.isEmpty { return .torUnixSocket(path: sock) }
                    return .torRequiredUnavailable("Tor did not finish starting. Start Tor above to download over Tor.")
                }
            case .privateCloud: return .direct
            }
        }
        supervisor.persistEncryptedKVCache = { AppSettings.standard.persistEncryptedKVCache }
        supervisor.preferredMlxEngine = { AppSettings.standard.preferredMlxEngine }
        supervisor.localSpeculativeStrategy = { AppSettings.standard.localSpeculativeStrategy.rawValue }
        supervisor.isHistorySaved = { AppSettings.standard.savedChats }
        supervisor.door = { [door] socket in door.accept(guest: socket) }
        Task { [door] in await door.refreshSpendSnapshot() }
        do {
            server = try ControlServer(path: Places.socket) { [supervisor] request in await supervisor.handle(request) }
        } catch {
            logger.error("cannot serve the control channel: \(String(describing: error), privacy: .public)")
            Launch.stop("Cloak can't open.", "Quit Cloak, then open it again.")
        }
        startLaunchObservers()
        struct ShareFlags: Decodable, Sendable { let httpsActive, p2pDownloadActive, p2pSeedActive: Bool }
        var cachedShareFlags: (fetchedAt: ContinuousClock.Instant, value: ShareFlags)? = nil
        if !Launch.isHeadlessInvocation {
            Launch.networkMonitor.onSnapshot = { snap in
                NetworkLeakHUDController.shared.handleSnapshot(snap)
            }
        }
        Launch.networkMonitor.start(isVisible: {
            NSApp.windows.contains { $0.isVisible && !$0.isMiniaturized }
        }) { [weak self] in
            let sup = Launch.supervisor
            let wallet = ShieldedWallet.ifInitialized
            var torPIDs: Set<pid_t> = []
            if let p = sup.torPID { torPIDs.insert(p) }
            if let p = wallet?.torPID { torPIDs.insert(p) }
            if let p = AztecWallet.ifInitialized?.torPID { torPIDs.insert(p) }
            if let p = ZamaWallet.ifInitialized?.torPID { torPIDs.insert(p) }
            let cloudTorStarting: Bool = if case .preparing = sup.phase { sup.startStep == .tor || sup.torPID != nil } else { false }
            let modelDownloading = (self?.downloads.contains(where: \.isUnderWay) ?? false)
                || (self?.adapterDownloads.values.contains(where: \.isUnderWay) ?? false)
                || !(OfflineDataManager.ifInitialized?.activeDownloads.isEmpty ?? true)
            let now = ContinuousClock.now
            let sf: ShareFlags?
            if let cached = cachedShareFlags, cached.fetchedAt.duration(to: now) < .seconds(5) {
                sf = cached.value
            } else if let fresh: ShareFlags = try? CloakFFI.invoke("models.share_telemetry_flags") {
                cachedShareFlags = (now, fresh)
                sf = fresh
            } else {
                sf = cachedShareFlags?.value
            }
            return NetworkTrafficMonitor.PolicyInput(
                profileRaw: AppSettings.standard.securityProfile.rawValue,
                cloudTorRunning: sup.torSocket != nil,
                cloudTorStarting: cloudTorStarting,
                walletTorRunning: wallet?.torPosture == .connected,
                walletTorStarting: wallet?.torPosture == .bootstrapping,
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
            if !conversations.recommendedLocalDownload.fits, AppSettings.standard.effectiveSecurityProfile.allowsNear { conversations.kind = .near }
            conversations.showingTour = true
            showChat()
        } else if AppSettings.standard.depositExpires != nil {
            _ = conversations
        }
    }

    private func makeCloudCreditGlance() -> CloudCreditGlance? {
        let settings = AppSettings.standard, profile = settings.effectiveSecurityProfile
        guard profile.allowsAnyCloud, let chat = madeChat else { return nil }
        let now = Date.now
        if profile.allowsZkAPI, let band = chat.payer.band(at: now) {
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
        if profile.allowsTokenInference, settings.venicePays == .key, chat.veniceMode.hasKey == true {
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
        let hasLocalChatModel = downloads.contains { !$0.rewords && $0.state == .installed }
        let activeLocalMissing: Bool = AppSettings.standard.externalLocalSelection == nil
            && (madeChat.map { $0.llamaBlock != nil } ?? !hasLocalChatModel)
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
                 AppSettings.standard.offlineSessionEnforced, AppSettings.standard.doorPort, Places.isWalletPreview && AppSettings.standard.doorPaused, self.door.apps)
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
            for await _ in Observations({ (supervisor.phase == .running, AppSettings.standard.cover, AppSettings.standard.paranoidModeEnabled) }) { supervisor.syncCover() }
        }
        Task {
            for await enabled in Observations({ AppSettings.standard.clipboardSecretGuard }) {
                ClipboardSecretGuard.setEnabledIfNeeded(enabled)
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
            var wasNetworkBlocked = false
            for await (profile, offline, paranoid) in Observations({
                (
                    AppSettings.standard.securityProfile,
                    AppSettings.standard.offlineSessionEnforced,
                    AppSettings.standard.paranoidModeEnabled
                )
            }) {
                OwnerAuth.invalidateGraceWindow()
                self.boundless.endVerification()
                let effective: SecurityProfile = offline ? .localOnly : profile
                if !effective.allowsAnyCloud,
                   supervisor.phase == .running || supervisor.phase.state == .preparing || supervisor.phase == .stopping(.restart) {
                    _ = supervisor.send(.pause)
                }
                if effective == .localOnly {
                    supervisor.shredEncryptedKVCache(force: true)
                    CloakFFI.clearAdaptiveSessions()
                }
                if !effective.allowsTokenInference || offline || paranoid {
                    self.madeChat?.cancelCloudSendTasks()
                    Self.cancelDirectCompatTasks()
                    self.boundless.clearSensitiveState()
                }
                if !effective.allowsTokenInference {
                    self.madeChat?.veniceMode.clearSensitiveState()
                    self.madeChat?.surplusMode.clearSensitiveState()
                    self.madeChat?.wallet.clearSensitiveState()
                    self.madeChat?.phalaMode.clearSensitiveState()
                    GrayStore.shared.clearSensitiveState()
                }
                if !effective.allowsNear {
                    self.madeChat?.nearMode.clearSensitiveState()
                    self.near.stop()
                }
                if effective != .privateCloud {
                    NotificationCenter.default.post(name: .cloakEmergencyLockdown, object: nil)
                    CloakFFI.clearAdaptiveSessions()
                    Task.detached(priority: .userInitiated) {
                        struct Ignored: Decodable {}
                        let _: Ignored? = try? CloakFFI.invoke("visa.stop")
                        let _: Ignored? = try? CloakFFI.invoke("blackthorn.stop_bridge")
                        if !effective.allowsAnyCloud {
                            let _: Ignored? = try? CloakFFI.invoke("agent.clear")
                        }
                    }
                    supervisor.stopDirectSender()
                    supervisor.runtimePacks.cancelAll()
                    OfflineDataManager.ifInitialized?.cancelAll()
                    NeuralPIIManager.shared.cancelDownload()
                    LoraTrainer.shared.stopActive()
                    StagedDecisionModelController.shared.enforcePolicy(
                        effectiveProfile: effective,
                        offlineSessionEnforced: AppSettings.standard.offlineSessionEnforced
                    )
                    for download in self.downloads where download.isUnderWay { download.pause() }
                    for download in self.adapterDownloads.values where download.isUnderWay { download.pause() }
                    if LocalVoice.modelDownload?.isUnderWay == true { LocalVoice.modelDownload?.pause() }
                    self.madeChat?.arcMode.clearSensitiveState()
                } else if AppSettings.standard.walletTermsAccepted {
                    Task { await self.madeChat?.arcMode.refresh() }
                }
                if !effective.allowsCloudIntegrations {
                    SecretsBrokerService.ifInitialized?.broker.revokeAllApprovals()
                    SecretsBrokerService.ifInitialized?.stopTunnel()
                }
                if let antseed = self.madeAntseedMode { Task { await antseed.enforce(allowsCloud: effective.allowsCloudIntegrations, allowsServing: effective.allowsNetworkServing) } }
                #if DARKBLOOM
                self.madeDarkbloomMode?.enforceSecurityProfile(allowsNetworkServing: effective.allowsNetworkServing)
                #endif
                if !effective.allowsCloudIntegrations { wasNetworkBlocked = true; self.madeChat?.phone.stop() } else {
                    self.madeChat?.phone.syncBonjour(settings: .standard)
                    let chatFolder = Launch.layout.conversations
                    if wasNetworkBlocked {
                        wasNetworkBlocked = false
                        if FileManager.default.fileExists(atPath: chatFolder.appending(path: "phone-handoff.sealed").path) {
                            Task { [weak self] in
                                guard let self, AppSettings.standard.effectiveSecurityProfile.allowsCloudIntegrations else { return }
                                if let phone = self.madeChat?.phone { await phone.refresh() }
                                else if let key = try? await Keychain.find() {
                                    guard AppSettings.standard.effectiveSecurityProfile.allowsCloudIntegrations else { return }
                                    self.conversations.phone.configure(folder: chatFolder, key: key, settings: .standard)
                                    self.conversations.phone.attachCompanion(chat: self.conversations)
                                }
                            }
                        }
                    }
                }
            }
        }
        Task { [supervisor] in
            struct PolicySyncSnapshot: Equatable, Sendable {
                let rawProfile: String
                let offline: Bool
                let dimensions: PolicyDimensions
            }
            let dir = Launch.layout.support.path
            _ = try? await PersonalAgentHomeClient.reconcileJobsOnStartup(dataDir: dir)
            for await snap in Observations({
                PolicySyncSnapshot(
                    rawProfile: AppSettings.standard.effectiveSecurityProfile.rawValue,
                    offline: AppSettings.standard.offlineSessionEnforced,
                    dimensions: AgentHomeStore.liveDimensions(settings: .standard, supervisor: supervisor)
                )
            }) {
                // Receivers apply changes in arrival order; finish this snapshot before reading the next one.
                await Task.detached(priority: .userInitiated) { [logger] in
                    struct MReq: Encodable { let securityProfile: String; let offlineSessionEnforced: Bool }
                    struct SReq: Encodable { let dataDir, securityProfile: String; let offlineSessionEnforced: Bool }
                    struct PReq: Encodable { let dataDir: String; let dimensions: PolicyDimensions }
                    struct Ignored: Decodable {}
                    do { let _: Ignored = try CloakFFI.invoke("models.sync_policy", params: MReq(securityProfile: snap.rawProfile, offlineSessionEnforced: snap.offline)) }
                    catch { logger.error("Could not apply model download settings: \(String(describing: error), privacy: .public)") }
                    do { let _: Ignored = try CloakFFI.invoke("models.share_sync_policy", params: SReq(dataDir: dir, securityProfile: snap.rawProfile, offlineSessionEnforced: snap.offline)) }
                    catch { logger.error("Could not apply model sharing settings: \(String(describing: error), privacy: .public)") }
                    do { let _: PolicySnapshot = try CloakFFI.invoke("agent_home.policy_snapshot", params: PReq(dataDir: dir, dimensions: snap.dimensions)) }
                    catch { logger.error("Could not sync Personal Agent Home policy epoch: \(String(describing: error), privacy: .public)") }
                }.value
                await UnifiedAgentProposalsStore.shared.refresh(settings: .standard)
            }
        }
        Task { [unowned self] in
            for await _ in Observations({ AppSettings.standard.tokenTor }) {
                self.boundless.tokenTorChanged()
                if !AppSettings.standard.tokenTor {
                    await self.boundless.restoreAndReconcileIfNeeded()
                }
            }
        }
        Task { [unowned self, supervisor] in
            for await running in Observations({ supervisor.phase == .running }) {
                if running {
                    await self.boundless.restoreAndReconcileIfNeeded()
                }
            }
        }
        Task { [unowned self] in
            for await _ in Observations({
                (
                    AppSettings.spendPolicy(in: .standard),
                    AppSettings.standard.doorPaused,
                    self.door.permissionCenter.grants,
                    self.door.apps.map { ($0.id, $0.policy) }
                )
            }) {
                self.boundless.recheckTaskSessionPolicy(door: self.door)
            }
        }
        let endSession: @Sendable (Notification) -> Void = { [weak self] _ in
            MainActor.assumeIsolated { self?.boundless.endVerification() }
        }
        DistributedNotificationCenter.default().addObserver(
            forName: .init("com.apple.screenIsLocked"), object: nil, queue: .main, using: endSession)
        NSWorkspace.shared.notificationCenter.addObserver(
            forName: NSWorkspace.sessionDidResignActiveNotification, object: nil, queue: .main, using: endSession)
        NSWorkspace.shared.notificationCenter.addObserver(forName: NSWorkspace.willSleepNotification, object: nil, queue: .main) { [weak self, supervisor] _ in
            MainActor.assumeIsolated {
                OwnerAuth.invalidateGraceWindow()
                self?.boundless.endVerification()
                self?.madeChat?.voice.stopAll()
                _ = supervisor.send(.sleep)
                PrivateFundsLifecycle.shared.deactivateAll(reason: .systemSleep) {
                    self?.mainSelection.privateRail = .defaultRail
                }
            }
        }
        NSWorkspace.shared.notificationCenter.addObserver(forName: NSWorkspace.screensDidSleepNotification, object: nil, queue: .main) { [weak self] _ in
            MainActor.assumeIsolated {
                OwnerAuth.invalidateGraceWindow()
                self?.boundless.endVerification()
                PrivateFundsLifecycle.shared.deactivateAll(reason: .screenSleep) {
                    self?.mainSelection.privateRail = .defaultRail
                }
            }
        }
        NotificationCenter.default.addObserver(forName: NSWindow.willMiniaturizeNotification, object: nil, queue: .main) { notification in
            guard let window = notification.object as? ClosingWindow else { return }
            MainActor.assumeIsolated {
                let name = window.contentViewController is NSHostingController<SettingsView> ? "Settings" : window.title
                window.miniwindowTitle = "Cloak - \(name)"
            }
        }
    }

    func applicationDidHide(_ notification: Notification) {
        OwnerAuth.invalidateGraceWindow()
        // Keep active 1-hour Connected App Base TaskSessions alive across ⌘H;
        // only chat Touch ID grace expires on hide.
        boundless.endChatVerification()
        PrivateFundsLifecycle.shared.deactivateAll(reason: .windowHidden) {
            self.mainSelection.privateRail = .defaultRail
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
            } else if (url.scheme == "cloak" || url.scheme == "cloak-dev"), url.host == "oauth", url.path == "/monerium/callback" {
                MoneriumStore.shared.handleOAuthCallback(url: url)
                showShieldedWallet(rail: .monerium)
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
        supervisor.runtimePacks.cancelAll()
        OfflineDataManager.ifInitialized?.cancelAll()
        boundless.clearSensitiveState()
        madeChat?.cancelAllSendTasks()
        Self.cancelDirectCompatTasks()
        NotificationCenter.default.post(name: .cloakEmergencyLockdown, object: nil)
        CloakFFI.clearAdaptiveSessions()
        PrivateFundsLifecycle.shared.stopAllForQuit()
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
                    let _: Ignored? = try? CloakFFI.invoke("visa.stop")
                    let _: Ignored? = try? CloakFFI.invoke("blackthorn.stop_bridge")
                    let _: Ignored? = try? CloakFFI.invoke(
                        "models.share_stop",
                        params: StopReq(dataDir: shareDir, id: nil)
                    )
                    let _: Ignored? = try? CloakFFI.invoke("agent.clear")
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
