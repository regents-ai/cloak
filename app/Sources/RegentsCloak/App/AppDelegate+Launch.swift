import AppKit
import CloakChat
import CloakControl
#if DARKBLOOM
import CloakDarkbloom
#endif
import CloakDoor
import os
import SwiftUI

/// Launch, reopen, opened links and quit.
extension AppDelegate {
    func applicationDidFinishLaunching(_ notification: Notification) {
        if PerfBench.isActive {
            PerfBench.launchCodeBeginMs = Speed.millisecondsSinceLaunch()
        }
        Speed.sinceLaunch("launch code begins")
        // A write to a worker or a guest connection that has gone must fail
        // (the callers handle that), not end Cloak, as the signal's default
        // would. `cloak-host` and the worker do the same.
        signal(SIGPIPE, SIG_IGN)
        // Help shows after a second's rest on a control, not the system's two.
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
        // With "quit" below, the two ends of a run in the Mac's log: a run
        // with no "quit" ended some other way (`app/log.sh`).
        logger.notice("opened \(Launch.manifest.release, privacy: .public) (\(Launch.manifest.build, privacy: .public))")
        door.setPaused(AppSettings.standard.doorPaused)
        menu = StatusMenu(
            supervisor: supervisor, download: download, settings: .standard,
            door: door,
            indicator: menuBarIndicator,
            showChat: showChat, showConnectedApps: showAgents, showLocalWorkspace: showLocalWorkspace, showShieldedWallet: showShieldedWallet, inspectDoorRequest: inspectDoorRequest, showFunds: showCloudAndFunds, showTour: showTour,
            showDetails: showDetails, showSettings: showSettings, showCommandWheel: { [unowned self] in self.presentCommandWheel() }, checkForUpdates: updates.check,
            submitPrompt: { [unowned self] text in
                conversations.compose(text)
                showChat()
            },
            tryCloudModel: { [unowned self] in
                guard AppSettings.standard.securityProfile.allowsAnyCloud else {
                    showSettings(on: .general)
                    return
                }
                let target: Chat.Kind = AppSettings.standard.securityProfile == .anonCloud ? .v : .near
                if conversations.isOpen {
                    conversations.selectMode(target)
                } else {
                    conversations.kind = target
                }
                showChat()
                publishWidgetSnapshot()
            },
            selectMode: { [unowned self] mode in
                if conversations.isOpen {
                    conversations.selectMode(mode)
                } else if conversations.isModeAllowed(mode) {
                    conversations.kind = mode
                }
                publishWidgetSnapshot()
            },
            activeMode: { [unowned self] in
                madeChat?.kind ?? .llama
            },
            fundsBadge: { [unowned self] in
                guard let chat = madeChat else { return nil }
                return UnifiedBalanceBuilder.snapshot(
                    settings: .standard,
                    wallet: chat.wallet,
                    veniceMode: chat.veniceMode,
                    surplusMode: chat.surplusMode,
                    arcMode: chat.arcMode,
                    payer: chat.payer,
                    nearMode: nearMode
                ).menuBadge
            },
            cloudCreditGlance: { [unowned self] in
                let settings = AppSettings.standard
                guard settings.securityProfile.allowsAnyCloud, let chat = madeChat else { return nil }
                let now = Date.now
                // Priority 1: Urgent zkAPI ETH deposit expiry warning (never silent).
                if settings.securityProfile.allowsZkAPI, let band = chat.payer.band(at: now) {
                    switch band {
                    case .due:
                        return CloudCreditGlance(
                            title: "Anon Inference deposit expired",
                            detail: "Withdraw ETH now in Funds",
                            badgeText: "Withdraw",
                            tone: .blocked,
                            symbol: "exclamationmark.triangle.fill")
                    case .near:
                        let countdown = chat.payer.expiryCountdownText(now: now) ?? "Expiring soon"
                        return CloudCreditGlance(
                            title: "Anon Inference deposit expiring",
                            detail: "\(countdown) · Withdraw before expiry",
                            badgeText: "Soon",
                            tone: .attention,
                            symbol: "clock.badge.exclamationmark")
                    case .far:
                        break
                    }
                }
                // Priority 2: Live Venice recurring DIEM credit glance when API-key route is configured.
                if settings.securityProfile.allowsTokenInference,
                   settings.venicePays == .key,
                   chat.veniceMode.hasKey == true
                {
                    switch chat.veniceMode.accountReadiness(at: now) {
                    case .expired:
                        return CloudCreditGlance(
                            title: "Venice API key expired",
                            detail: "Replace key in Funds → Venice",
                            badgeText: "Expired",
                            tone: .blocked,
                            symbol: "key.slash.fill")
                    case .accessDenied:
                        return CloudCreditGlance(
                            title: "Venice access denied",
                            detail: "Check API key permissions in Funds",
                            badgeText: "Denied",
                            tone: .blocked,
                            symbol: "exclamationmark.shield.fill")
                    case .ready(let account):
                        if let diem = account.diem {
                            let refresh = account.nextRefreshText(now: now).map { "Refreshes \($0.lowercased())" }
                                ?? "Daily DIEM credit active"
                            return CloudCreditGlance(
                                title: "Venice · \(VeniceAccountCreditSection.formatDIEM(diem)) DIEM",
                                detail: refresh,
                                badgeText: "Ready",
                                tone: .ready,
                                symbol: "bolt.shield.fill")
                        }
                        if let usd = account.usd {
                            return CloudCreditGlance(
                                title: "Venice · \(usd.formatted(.currency(code: "USD"))) credits",
                                detail: "Account credits active",
                                badgeText: "Ready",
                                tone: .ready,
                                symbol: "bolt.shield.fill")
                        }
                    case .zeroCredit(let account):
                        let refresh = account.nextRefreshText(now: now).map { "Refreshes \($0.lowercased())" }
                            ?? "Check DIEM / credits in Funds"
                        return CloudCreditGlance(
                            title: "Venice · 0 credits left",
                            detail: refresh,
                            badgeText: "Empty",
                            tone: .attention,
                            symbol: "bolt.shield")
                    case .noKey, .keychainUnreadable, .uncheckedSaved, .checkFailed:
                        break
                    }
                }
                return nil
            },
            menuStatusSnapshot: { [unowned self] in
                let chatLocal = madeChat?.activeLocalRequestCount ?? 0
                let chatCloud = madeChat?.activeCloudRequestCount ?? 0
                let doorLocal = door.activeLocalRequestCount
                let doorCloud = door.activeCloudRequestCount
                let transcribing = madeChat?.isTranscribingLocally ?? false
                let activeLocalMissing: Bool = {
                    if AppSettings.standard.externalLocalSelection != nil { return false }
                    if let chat = madeChat {
                        return chat.llamaBlock != nil
                    }
                    return download.state != .installed
                }()
                let downloadingAny = download.isUnderWay
                    || (madeChat?.downloads.contains(where: \.isUnderWay) ?? false)
                return CloakMenuStatus.Snapshot(
                    localRequests: chatLocal + doorLocal,
                    cloudRequests: chatCloud + doorCloud,
                    transcribingLocally: transcribing,
                    torStarting: supervisor.phase.state == .preparing,
                    torStartingStep: supervisor.startStep?.menuTitle,
                    torNeedsAttention: supervisor.phase.state == .needsAttention,
                    connectedAppsPaused: door.isPaused,
                    localModelMissing: activeLocalMissing,
                    modelDownloading: downloadingAny,
                    servingActive: menuBarIndicator.isDarkbloomServing)
            })
        Task { [door] in
            for await paused in Observations({ AppSettings.standard.doorPaused }) {
                door.setPaused(paused)
            }
        }
        if !Places.isDev {
            startWidgetSync()
            registerWidgetCommandObserver()
        }
        // Made now, so the Quick Bar and Command Wheel shortcuts work from launch.
        _ = prompt
        _ = commandWheel
        // A pressed notice opens Chat, on the conversation it is about.
        Notifier.shared.onOpen = { [unowned self] conversation in
            if let conversation { conversations.show(conversation) }
            showChat()
        }
        Notifier.shared.start()
        noticeFinishedDownloads()
        // Authoritative Local Only / Anon Only choke points: block VM/Tor starts
        // under Local only and block direct non-Tor HTTPS outside All modes.
        supervisor.allowStart = { AppSettings.standard.securityProfile.allowsAnyCloud }
        supervisor.allowDirectCloud = { AppSettings.standard.securityProfile == .privateCloud }
        // The agent's model requests from the guest come in at the door.
        supervisor.door = { [door] socket in door.accept(guest: socket) }
        Task { [door] in await door.refreshSpendSnapshot() }
        do {
            server = try ControlServer(path: Places.socket) { [supervisor] request in
                await supervisor.handle(request)
            }
        } catch {
            logger.error("cannot serve the control channel: \(String(describing: error), privacy: .public)")
            Launch.stop("Cloak can't open.", "Quit Cloak, then open it again.")
        }
        // The door is open while Cloak is Running, or immediately when Connected
        // Apps uses a non-VM rail (Local, direct NEAR, or direct Venice); a new port moves it at once.
        Task { [unowned self, supervisor] in
            for await _ in Observations({
                (
                    supervisor.phase == .running,
                    supervisor.phase.state == .stopping,
                    AppSettings.standard.doorPayment,
                    AppSettings.standard.nearTor,
                    AppSettings.standard.tokenTor,
                    AppSettings.standard.securityProfile,
                    AppSettings.standard.doorPort,
                    Places.isWalletPreview && AppSettings.standard.doorPaused,
                    self.door.apps
                )
            }) {
                turnDoor()
            }
        }
        // Cover Traffic toggles live over Tor without restarting Cloak.
        Task { [supervisor] in
            for await _ in Observations({ (supervisor.phase == .running, AppSettings.standard.cover) }) {
                supervisor.syncCover()
            }
        }
        // Strictly opt-in Clipboard Secret Guard follows its setting live.
        Task {
            for await enabled in Observations({ AppSettings.standard.clipboardSecretGuard }) {
                ClipboardSecretGuard.shared.setEnabled(enabled)
            }
        }
        // Event-driven FSEvents live RAG watcher for approved Local Access & Project Profile folders.
        Task { [folderRAGWatcher] in
            for await folders in Observations({
                ProjectProfileResolver.effectiveApprovedFolders(
                    active: AppSettings.standard.activeProjectProfile,
                    globalFolders: AppSettings.standard.localApprovedFolders
                )
            }) {
                folderRAGWatcher.watch(folders: folders)
            }
        }
        #if DARKBLOOM
        // Keep event-driven Mac QoS guardrails (IOKit AC/battery, Low Power Mode,
        // thermal pressure, quiet hours) active in the background when Darkbloom is installed.
        if Darkbloom.systemFits, FileManager.default.fileExists(atPath: Darkbloom.cli.path) {
            _ = darkbloomMode
        }
        #endif
        // Register system-wide macOS Services; defer dynamic-services XPC refresh
        // until after the menu bar icon is ready so cold launch stays non-blocking.
        NSApp.servicesProvider = servicesProvider
        // Enforcing a stricter Security Profile immediately stops disallowed
        // outbound services (Tor/VM in Local Only, network serving outside Private Cloud).
        Task { [unowned self, supervisor] in
            for await profile in Observations({ AppSettings.standard.securityProfile }) {
                if !profile.allowsAnyCloud,
                    supervisor.phase == .running || supervisor.phase.state == .preparing || supervisor.phase == .stopping(.restart)
                {
                    _ = supervisor.send(.pause)
                }
                if !profile.allowsTokenInference {
                    self.madeChat?.veniceMode.clearSensitiveState()
                    self.madeChat?.surplusMode.clearSensitiveState()
                    self.madeChat?.wallet.clearSensitiveState()
                }
                if !profile.allowsNear {
                    self.madeChat?.nearMode.clearSensitiveState()
                }
                if profile != .privateCloud {
                    supervisor.stopDirectSender()
                    self.madeChat?.arcMode.clearSensitiveState()
                } else if AppSettings.standard.walletTermsAccepted {
                    Task { await self.madeChat?.arcMode.refresh() }
                }
                #if DARKBLOOM
                if !profile.allowsNetworkServing,
                    let dm = self.madeDarkbloomMode,
                    dm.servingMode == .network
                {
                    dm.setServingMode(.localOnly)
                }
                #endif
            }
        }
        // Sleep pauses a run, so a wake finds none running and starts
        // nothing. A worker up for Local chats stays, and rests as
        // ever.
        NSWorkspace.shared.notificationCenter.addObserver(
            forName: NSWorkspace.willSleepNotification, object: nil, queue: .main
        ) { [weak self, supervisor] _ in
            MainActor.assumeIsolated {
                self?.madeChat?.voice.stopAll()
                _ = supervisor.send(.sleep)
            }
        }
        // A minimized window reads "Cloak - Chat" and so on in the Dock;
        // Settings reads "Cloak - Settings" whatever pane it shows. Set as it
        // minimizes, since every change of title resets it.
        NotificationCenter.default.addObserver(
            forName: NSWindow.willMiniaturizeNotification, object: nil, queue: .main
        ) { notification in
            guard let window = notification.object as? ClosingWindow else { return }
            MainActor.assumeIsolated {
                let name = window.contentViewController is NSHostingController<SettingsView> ? "Settings" : window.title
                window.miniwindowTitle = "Cloak - \(name)"
            }
        }
        if PerfBench.isActive {
            PerfBench.menuBarReadyMs = Speed.millisecondsSinceLaunch()
        }
        Speed.sinceLaunch("menu bar ready")
        // Non-blocking post-launch warmups: Login Item status, dynamic Services
        // registration, Quick Bar glass panel, and optional Neural PII model check.
        Task { _ = await LoginItem.fresh() }
        DispatchQueue.main.async { [weak self] in
            NSUpdateDynamicServices()
            self?.prompt.warmPanel()
        }
        if AppSettings.standard.doorNeuralPII {
            Task { NeuralPIIManager.shared.refreshInstallState(loadIfPresent: true) }
        }
        if PerfBench.isActive {
            PerfBench.runIfRequested(delegate: self)
            return
        }
        // Offer to move out of a mounted DMG / Downloads before opening UI.
        if MoveToApplications.promptIfNeeded() { return }

        #if CLOAK_SHIELDED_WALLET_DEV
        if Places.isWalletPreview {
            UserDefaults.standard.set(true, forKey: Self.welcomed)
            showShieldedWallet()
            return
        }
        #endif

        // Once, on the first launch: open Chat in Local with the Welcome sheet
        // on it, which starts nothing until a press. A Mac too small for a
        // local model opens in NEAR AI.
        if !UserDefaults.standard.bool(forKey: Self.welcomed) {
            UserDefaults.standard.set(true, forKey: Self.welcomed)
            // A new install has no earlier release to hear news of.
            AppSettings.standard.releaseNotesSeen = ReleaseNotes.current?.version
            if !conversations.firstLocalDownload.fits {
                conversations.kind = .near
            }
            conversations.showingTour = true
            showChat()
        } else if AppSettings.standard.depositExpires != nil {
            // Ensure ExpiryGuard is active immediately even when Cloak runs
            // purely in the menu bar without opening Chat or Settings.
            _ = conversations
        }
    }

    /// Reopening Cloak from Spotlight, Finder, or the Dock when no window is
    /// visible opens Chat instead of doing nothing (fixes `LSUIElement`
    /// menu-bar apps feeling unresponsive when the menu icon is behind a notch).
    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows flag: Bool) -> Bool {
        if !flag { showChat() }
        return true
    }

    /// Handles `cloak://action/<command>` deep links from Control Center controls
    /// and Desktop Widgets. Strictly control-only — never accepts prompt text.
    func application(_ application: NSApplication, open urls: [URL]) {
        for url in urls {
            if url.scheme == "cloak", url.host == "credits" {
                showCredits()
            } else if let command = WidgetBridge.command(from: url) {
                handleWidgetCommand(command)
            }
        }
    }

    /// The flag in the defaults, set on the first launch.
    private static let welcomed = "welcomed"

    /// Posts "<model> is ready." as a model's download finishes while Chat
    /// is not in front.
    private func noticeFinishedDownloads() {
        Task { [unowned self] in
            var wasUnderWay: Set<String> = []
            for await underWay in Observations({ Set(self.downloads.filter(\.isUnderWay).map(\.model.name)) }) {
                for download in downloads where wasUnderWay.contains(download.model.name) && download.state == .installed {
                    guard AppSettings.standard.notifyWhenReady, !chat.isVisibleAndKey else { continue }
                    Notifier.shared.post(id: "sh.regents.cloak.ready.\(download.model.name)", title: "\(download.model.label) is ready.")
                }
                wasUnderWay = underWay
            }
        }
    }

    /// Quit, from the menu or the system, goes through the one shutdown,
    /// and ends once every app with a request under way has been answered.
    /// NEAR mode's helper ends at once, a message under way or not.
    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        #if CLOAK_SHIELDED_WALLET_DEV
        ShieldedWallet.shared.stopForQuit()
        #endif
        madeChat?.keepDraft()
        #if DARKBLOOM
        darkbloomQoSMonitor.stop(mode: madeDarkbloomMode)
        #endif
        near.stop()
        let pendingDoor = doorTurn
        supervisor.quit { [server, door, logger] in
            server?.close()
            Task {
                await pendingDoor?.value
                await door.close()
                logger.notice("quit")
                NSApp.reply(toApplicationShouldTerminate: true)
            }
        }
        return .terminateLater
    }
}
