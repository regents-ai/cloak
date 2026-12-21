import AppKit
import CloakChat
import CloakControl
import Observation
import os
import Sparkle
import SwiftUI

extension Notification.Name {
    static let cloakSecurityProfileChanged = Notification.Name("sh.regents.cloak.securityProfileChanged")
}

/// Observable update status powering both the menu bar blue dot and the Settings General Updates card.
@MainActor @Observable
final class UpdateAvailability {
    enum Status: Equatable {
        case idle, checking, switching, upToDate, available(String, UpdateChannel), paused(String), devBuild, error(String)
    }
    var availableVersion: String?
    var status: Status = .idle
    var lastCheckedAt: Date?
    var latestStableVersion: String?
    var isCheckingStableVersion = false
    var stableCheckFailed = false
}

/// Sparkle updates: clearnet-only maintenance traffic, EdDSA + mandatory ML-DSA-65,
/// disabled in Cloak Dev and paused under Local only / Anon only.
@MainActor
final class Updates: NSObject {
    nonisolated static let changelogURL = URL(string: "https://github.com/regents-ai/cloak/releases")!

    let availability = UpdateAvailability()
    private lazy var pqGate = SparklePQSessionGate(publicKeyBase64: Self.pinnedPQPublicKey(), logger: logger)
    private lazy var userDriver = CloakUpdateUserDriver(hostBundle: .main, delegate: self, pqGate: pqGate)
    private lazy var updater = SPUUpdater(hostBundle: .main, applicationBundle: .main, userDriver: userDriver, delegate: self)
    private let logger = Logger(subsystem: "sh.regents.cloak.app", category: "updates")
    private let updatesEnabled = !Places.isDev && Bundle.main.object(forInfoDictionaryKey: "SUFeedURL") != nil
    private static let savedAutoCheckKey = "cloak.updates.userChecksAutomatically"
    private static let lastCheckedAtKey = "cloak.updates.lastCheckedAt"
    private static let latestStableVersionKey = "cloak.updates.latestStableVersion"
    private static let silentCheckInterval: TimeInterval = 1_800
    private var updaterStarted = false
    private var channel = AppSettings.standard.updateChannel
    private var pendingChannelCheck: NSKeyValueObservation?
    private var interactiveInstall = false
    private var lastSilentCheck: Date?
    private var deferredCheckTask: Task<Void, Never>?
    private var stableFeedTask: Task<Void, Never>?
    private var stableFetchToken = UUID()
    private var lastStableFetch: Date?
    private var profileObserver: NSObjectProtocol?

    private nonisolated static func pinnedPQPublicKey() -> String? {
        guard let raw = Bundle.main.object(forInfoDictionaryKey: "RegentsPQReleasePublicKey") as? String else { return nil }
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : trimmed
    }

    private var profileAllowsClearnetUpdates: Bool {
        AppSettings.securityProfile(in: .standard) == .privateCloud && !AppSettings.offlineSessionEnforced(in: .standard)
    }
    private var pausedPolicyTitle: String {
        AppSettings.offlineSessionEnforced(in: .standard) ? "Offline session" : AppSettings.securityProfile(in: .standard).title
    }
    var currentVersion: String {
        let info = Bundle.main.infoDictionary
        return "\(info?["CFBundleShortVersionString"] as? String ?? "–") (\(info?["CFBundleVersion"] as? String ?? "–"))"
    }

    override init() {
        super.init()
        availability.lastCheckedAt = UserDefaults.standard.object(forKey: Self.lastCheckedAtKey) as? Date
        availability.latestStableVersion = UserDefaults.standard.string(forKey: Self.latestStableVersionKey)
        guard updatesEnabled else { availability.status = .devBuild; return }
        updater.userAgentString = "curl/8.7.1"
        applySecurityProfile()
        profileObserver = NotificationCenter.default.addObserver(forName: .cloakSecurityProfileChanged, object: nil, queue: .main) { [weak self] _ in
            Task { @MainActor [weak self] in self?.applySecurityProfile() }
        }
    }

    private func startUpdaterIfNeeded() {
        guard updatesEnabled, !updaterStarted else { return }
        do { try updater.start(); updaterStarted = true }
        catch { logger.error("updater could not start: \(String(describing: error), privacy: .public)") }
    }

    private func recordCheckedNow() {
        let now = Date()
        availability.lastCheckedAt = now
        UserDefaults.standard.set(now, forKey: Self.lastCheckedAtKey)
    }

    private func recordLatestStable(_ version: String) {
        let trimmed = version.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        availability.latestStableVersion = trimmed
        availability.stableCheckFailed = false
        UserDefaults.standard.set(trimmed, forKey: Self.latestStableVersionKey)
    }

    private func cancelStableFetch() {
        stableFetchToken = UUID()
        stableFeedTask?.cancel()
        stableFeedTask = nil
        availability.isCheckingStableVersion = false
    }

    func refreshLatestStableIfNeeded(force: Bool = false) {
        guard channel == .beta, updatesEnabled, profileAllowsClearnetUpdates else {
            cancelStableFetch()
            return
        }
        guard force || checksAutomatically else { return }
        guard let rawURL = Bundle.main.object(forInfoDictionaryKey: "SUFeedURL") as? String,
              let feedURL = URL(string: rawURL)
        else { return }
        if !force, availability.latestStableVersion != nil,
           let last = lastStableFetch, Date().timeIntervalSince(last) < Self.silentCheckInterval { return }
        guard stableFeedTask == nil else { return }
        stableFetchToken = UUID()
        let token = stableFetchToken
        availability.isCheckingStableVersion = true
        availability.stableCheckFailed = false
        lastStableFetch = Date()
        stableFeedTask = Task { @MainActor [weak self] in
            defer {
                if let self, self.stableFetchToken == token {
                    self.availability.isCheckingStableVersion = false
                    self.stableFeedTask = nil
                }
            }
            do {
                let stable = try await SparkleAppcast.fetchLatestStableVersion(from: feedURL)
                guard let self, self.stableFetchToken == token, !Task.isCancelled, self.profileAllowsClearnetUpdates else { return }
                if let stable { self.recordLatestStable(stable.displayString) }
                else { self.availability.stableCheckFailed = true }
            } catch {
                guard let self, self.stableFetchToken == token, !Task.isCancelled else { return }
                self.availability.stableCheckFailed = true
                self.logger.debug("stable feed check failed: \(error.localizedDescription, privacy: .public)")
            }
        }
    }

    private func applySecurityProfile() {
        deferredCheckTask?.cancel(); deferredCheckTask = nil
        guard updatesEnabled else { cancelStableFetch(); availability.availableVersion = nil; availability.status = .devBuild; return }
        if profileAllowsClearnetUpdates {
            if case .paused = availability.status { availability.status = .idle }
            if UserDefaults.standard.object(forKey: Self.savedAutoCheckKey) != nil {
                updater.automaticallyChecksForUpdates = UserDefaults.standard.bool(forKey: Self.savedAutoCheckKey)
            }
            startUpdaterIfNeeded()
            if checksAutomatically {
                deferredCheckTask = Task { @MainActor [weak self] in
                    try? await Task.sleep(for: .seconds(4))
                    guard !Task.isCancelled else { return }
                    self?.refreshAvailabilityIfAllowed()
                }
            }
        } else {
            cancelStableFetch(); lastStableFetch = nil
            let title = pausedPolicyTitle
            availability.availableVersion = nil; availability.status = .paused(title); lastSilentCheck = nil
            interactiveInstall = false
            if UserDefaults.standard.object(forKey: Self.savedAutoCheckKey) == nil {
                UserDefaults.standard.set(updater.automaticallyChecksForUpdates, forKey: Self.savedAutoCheckKey)
            }
            updater.automaticallyChecksForUpdates = false
            if updaterStarted { userDriver.cancelActiveOffer() }
        }
        // Restoring defaults resets the channel and posts the profile change notification.
        refreshChannelIfChanged(checkNow: checksAutomatically)
    }

    func selectChannel(_ selection: UpdateChannel) {
        AppSettings.standard.updateChannel = selection
        refreshChannelIfChanged(checkNow: true)
    }

    private func refreshChannelIfChanged(checkNow: Bool) {
        let selection = AppSettings.standard.updateChannel
        if channel == selection { return }
        channel = selection
        interactiveInstall = false
        availability.availableVersion = nil
        if profileAllowsClearnetUpdates { availability.status = .idle }
        availability.lastCheckedAt = nil
        UserDefaults.standard.removeObject(forKey: Self.lastCheckedAtKey)
        UserDefaults.standard.removeObject(forKey: "SUSkippedVersion")
        lastSilentCheck = nil
        pendingChannelCheck = nil
        if selection == .beta {
            lastStableFetch = nil
            if checkNow || checksAutomatically { refreshLatestStableIfNeeded(force: checkNow) }
        } else {
            cancelStableFetch()
        }
        if updaterStarted && updater.sessionInProgress {
            // Scheduling and permission prompts also occupy Sparkle without finishing an update check.
            if profileAllowsClearnetUpdates && checkNow { availability.status = .switching }
            pendingChannelCheck = updater.observe(\.sessionInProgress) { [weak self] _, _ in
                // Let Sparkle deliver the previous session's final callbacks first.
                Task { @MainActor [weak self] in
                    if let self, self.pendingChannelCheck != nil, !self.updater.sessionInProgress {
                        self.pendingChannelCheck = nil
                        if checkNow { self.checkInline() }
                    }
                }
            }
            userDriver.cancelActiveOffer()
        } else if checkNow { checkInline() }
    }

    private var acceptsCheckResult: Bool {
        pendingChannelCheck == nil && profileAllowsClearnetUpdates && channel == AppSettings.standard.updateChannel
    }

    fileprivate func accepts(_ item: SUAppcastItem) -> Bool {
        acceptsCheckResult && (channel == .beta ? (item.channel == "beta" || item.channel == nil) : item.channel == nil)
    }

    fileprivate func reject(_ item: SUAppcastItem, _ state: SPUUserUpdateState?) -> SPUUserUpdateChoice {
        guard let state else { return .skip } // Cancel a prepared install, including install on quit.
        if state.stage == .notDownloaded && !item.isMajorUpgrade && !item.isInformationOnlyUpdate { return .dismiss }
        return .skip
    }

    func checkInline() { refreshAvailabilityIfAllowed(force: true) }

    /// Settings and the menu share one check. Only automatic refreshes are throttled.
    func refreshAvailabilityIfAllowed(force: Bool = false) {
        guard updatesEnabled else { availability.availableVersion = nil; availability.status = .devBuild; return }
        guard profileAllowsClearnetUpdates else {
            availability.availableVersion = nil
            availability.status = .paused(pausedPolicyTitle)
            return
        }
        guard force || checksAutomatically else { return }
        refreshLatestStableIfNeeded(force: force)
        if !force, let last = lastSilentCheck, Date().timeIntervalSince(last) < Self.silentCheckInterval { return }
        startUpdaterIfNeeded()
        guard updaterStarted else { availability.status = .error("Update engine could not start."); return }
        guard pendingChannelCheck == nil, updater.canCheckForUpdates, !updater.sessionInProgress else { return }
        if force { UserDefaults.standard.removeObject(forKey: "SUSkippedVersion") }
        if force || availability.status == .idle { availability.status = .checking }
        lastSilentCheck = Date()
        updater.checkForUpdateInformation()
    }

    /// Launches Sparkle's interactive installer.
    func installAvailableUpdate() {
        guard updatesEnabled, profileAllowsClearnetUpdates else { checkInline(); return }
        startUpdaterIfNeeded()
        guard updaterStarted else { availability.status = .error("Update engine could not start."); return }
        guard pendingChannelCheck == nil, updater.canCheckForUpdates, !updater.sessionInProgress else { return }
        UserDefaults.standard.removeObject(forKey: "SUSkippedVersion")
        interactiveInstall = true
        NSApp.setActivationPolicy(.regular)
        NSApp.activate(ignoringOtherApps: true)
        updater.checkForUpdates()
    }

    var updatesAvailabilityReason: String? {
        if !updatesEnabled { return "Disabled in Cloak Dev — release Cloak.app updates independently." }
        if !profileAllowsClearnetUpdates {
            if AppSettings.offlineSessionEnforced(in: .standard) {
                return "Paused during Strict Offline Session (updates use direct HTTPS). End Offline Session to enable."
            }
            let profile = AppSettings.securityProfile(in: .standard)
            return "Paused under \(profile.title) (updates use direct HTTPS). Switch Connections to All modes to enable."
        }
        return nil
    }

    var checksAutomatically: Bool {
        get { (updatesEnabled && profileAllowsClearnetUpdates) ? updater.automaticallyChecksForUpdates : false }
        set {
            guard updatesEnabled else { return }
            UserDefaults.standard.set(newValue, forKey: Self.savedAutoCheckKey)
            let effective = profileAllowsClearnetUpdates ? newValue : false
            updater.automaticallyChecksForUpdates = effective
            if effective { startUpdaterIfNeeded() }
        }
    }

    func check() {
        if let app = AppDelegate.current { app.showUpdatesInSettings() } else { checkInline() }
    }
}

extension Updates: @preconcurrency SPUUpdaterDelegate {
    func updaterMayCheck(forUpdates updater: SPUUpdater) -> Bool { updatesEnabled && profileAllowsClearnetUpdates }
    func feedURLString(for updater: SPUUpdater) -> String? {
        channel == .beta ? Bundle.main.object(forInfoDictionaryKey: "RegentsBetaFeedURL") as? String : nil
    }

    func allowedChannels(for updater: SPUUpdater) -> Set<String> { channel == .beta ? ["beta"] : [] }

    func updater(_ updater: SPUUpdater, didFindValidUpdate item: SUAppcastItem) {
        if !acceptsCheckResult { return }
        guard accepts(item) else {
            availability.availableVersion = nil
            availability.status = .error("The previous update is still closing. Check again in a moment.")
            return
        }
        recordCheckedNow()
        let version = "\(item.displayVersionString) (\(item.versionString))"
        if channel == .stable { recordLatestStable(version) }
        availability.availableVersion = version
        availability.status = .available(version, channel)
    }

    func updater(_ updater: SPUUpdater, didFinishUpdateCycleFor updateCheck: SPUUpdateCheck, error: (any Error)?) {
        userDriver.clearOffer()
        interactiveInstall = false
        guard acceptsCheckResult, error == nil else { return }
        if availability.status == .switching { checkInline() }
        else if availability.status == .checking { availability.status = .idle }
    }

    func updater(_ updater: SPUUpdater, willInstallUpdate item: SUAppcastItem) { availability.availableVersion = nil }

    func updater(_ updater: SPUUpdater, shouldProceedWithUpdate updateItem: SUAppcastItem, updateCheck: SPUUpdateCheck) throws {
        guard accepts(updateItem) else { throw CancellationError() }
        try pqGate.validateEndpoint(for: updateItem)
    }

    func updater(_ updater: SPUUpdater, didDownloadUpdate item: SUAppcastItem) {
        userDriver.clearOffer()
        pqGate.verifyDownloadedArchive(for: item)
    }

    func updater(_ updater: SPUUpdater, didAbortWithError error: any Error) {
        pqGate.reset()
        let wasInteractive = interactiveInstall
        interactiveInstall = false
        if !acceptsCheckResult { return }
        let nsError = error as NSError
        if nsError.domain == SUSparkleErrorDomain && nsError.code == Int(SUError.noUpdateError.rawValue) {
            recordCheckedNow()
            availability.availableVersion = nil
            let reason = (nsError.userInfo[SPUNoUpdateFoundReasonKey] as? NSNumber)?.intValue
            if channel == .stable && reason == Int(SPUNoUpdateFoundReason.onLatestVersion.rawValue) {
                recordLatestStable(currentVersion)
            }
            let current = reason == Int(SPUNoUpdateFoundReason.onLatestVersion.rawValue)
                || reason == Int(SPUNoUpdateFoundReason.onNewerThanLatestVersion.rawValue) || reason == nil
            availability.status = current ? .upToDate : .error(nsError.localizedDescription)
            return
        }
        if error is CancellationError || (nsError.domain == SUSparkleErrorDomain && nsError.code == Int(SUError.installationCanceledError.rawValue)) {
            if availability.status == .checking { availability.status = .idle }
            return
        }
        if wasInteractive || availability.status == .checking || availability.status == .switching {
            availability.status = .error(nsError.localizedDescription.isEmpty ? "Could not reach the update server." : nsError.localizedDescription)
        }
        logger.error("update stopped: \(nsError.domain, privacy: .public) \(nsError.code, privacy: .public)")
    }
}

extension Updates: @preconcurrency SPUStandardUserDriverDelegate {
    var supportsGentleScheduledUpdateReminders: Bool { true }
    func standardUserDriverShouldShowVersionHistory(for item: SUAppcastItem) -> Bool { true }
    func standardUserDriverShowVersionHistory(for item: SUAppcastItem) { NSWorkspace.shared.open(item.fullReleaseNotesURL ?? Self.changelogURL) }
    func standardUserDriverWillHandleShowingUpdate(_ handleShowingUpdate: Bool, forUpdate update: SUAppcastItem, state: SPUUserUpdateState) {
        NSApp.setActivationPolicy(.regular)
    }
    func standardUserDriverWillFinishUpdateSession() { AppWindow.leaveDock() }
}

@MainActor
private final class SparklePQSessionGate {
    let publicKeyBase64: String?
    private let logger: Logger, cacheRoot = SparklePQVerifier.sparkleCacheRoot()
    private var manifest: SparklePQVerifier.VerifiedManifest?, archiveVerified = false, archiveFailure: Error?, archiveTask: Task<Void, Never>?
    init(publicKeyBase64: String?, logger: Logger) { self.publicKeyBase64 = publicKeyBase64; self.logger = logger }
    private func requiredPublicKey() throws -> String {
        try SparklePQVerifier.requirePinnedPublicKey(publicKeyBase64)
    }
    func reset() { archiveTask?.cancel(); archiveTask = nil; manifest = nil; archiveVerified = false; archiveFailure = nil }
    func validateEndpoint(for item: SUAppcastItem) throws {
        do {
            _ = try requiredPublicKey()
            _ = try SparklePQVerifier.parseReleaseEndpoint(from: item.fileURL)
        } catch {
            logger.error("blocked Sparkle update: \(error.localizedDescription, privacy: .public)")
            throw NSError(
                domain: "sh.regents.cloak.pq-update",
                code: 1,
                userInfo: [NSLocalizedDescriptionKey: error.localizedDescription]
            )
        }
    }
    private func deltaFilename(for item: SUAppcastItem) -> String? {
        if item.isDeltaUpdate {
            return item.fileURL?.lastPathComponent
        }
        guard let current = Bundle.main.object(forInfoDictionaryKey: "CFBundleVersion") as? String else {
            return nil
        }
        return item.deltaUpdates?[current]?.fileURL?.lastPathComponent
    }
    func verifyBeforeDownload(item: SUAppcastItem) async -> Error? {
        reset()
        guard let key = try? requiredPublicKey() else {
            logger.error("ML-DSA-65 Stage 1 blocked: missing or invalid pinned release public key")
            return SparklePQVerifier.VerificationError.missingReleasePublicKey
        }
        let delta = deltaFilename(for: item)
        do {
            manifest = try await SparklePQVerifier.verifyManifest(
                fileURL: item.fileURL,
                displayVersion: item.displayVersionString,
                build: item.versionString,
                deltaFilename: delta,
                publicKeyBase64: key
            )
            return nil
        } catch {
            logger.error("ML-DSA-65 Stage 1 verification failed")
            return error
        }
    }
    func verifyDownloadedArchive(for item: SUAppcastItem) {
        archiveTask?.cancel()
        archiveVerified = false
        archiveFailure = nil
        guard (try? requiredPublicKey()) != nil else {
            archiveFailure = SparklePQVerifier.VerificationError.missingReleasePublicKey
            logger.error("ML-DSA-65 Stage 2 blocked: missing or invalid pinned release public key")
            return
        }
        guard let manifest else {
            archiveFailure = SparklePQVerifier.VerificationError.artifactNotFound("downloaded archive")
            return
        }
        let delta = deltaFilename(for: item)
        var names: [String] = []
        for candidate in [item.fileURL?.lastPathComponent, delta, manifest.checksums.dmgFilename] {
            if let name = candidate, !name.isEmpty, !names.contains(name) {
                names.append(name)
            }
        }
        guard !names.isEmpty else {
            archiveFailure = SparklePQVerifier.VerificationError.artifactNotFound("downloaded archive")
            return
        }
        let candidates = names
        let cacheRoot = self.cacheRoot
        let logger = self.logger
        archiveTask = Task { [weak self] in
            let outcome: Result<URL, Error> = await Task.detached(priority: .userInitiated) {
                Result {
                    try SparklePQVerifier.verifyDownloadedArchive(
                        filenames: candidates,
                        manifest: manifest,
                        sparkleCacheRoot: cacheRoot
                    )
                }
            }.value
            guard let self, !Task.isCancelled else { return }
            switch outcome {
            case .success:
                self.archiveVerified = true
                self.archiveFailure = nil
            case .failure(let err):
                self.archiveVerified = false
                self.archiveFailure = err
                logger.error("ML-DSA-65 Stage 2 archive verification failed")
            }
        }
    }
    func verifyBeforeInstall() async -> Error? {
        guard (try? requiredPublicKey()) != nil else {
            logger.error("ML-DSA-65 Stage 3 blocked: missing or invalid pinned release public key")
            return SparklePQVerifier.VerificationError.missingReleasePublicKey
        }
        await archiveTask?.value
        guard let manifest else { return SparklePQVerifier.VerificationError.signatureInvalid("missing verified release manifest") }
        if let archiveFailure { return archiveFailure }
        do { _ = try await SparklePQVerifier.verifyStagedAppBundle(manifest: manifest, sparkleCacheRoot: cacheRoot); return nil }
        catch SparklePQVerifier.VerificationError.artifactNotFound where archiveVerified { return nil }
        catch { logger.error("ML-DSA-65 Stage 3 pre-install verification failed"); return error }
    }
}

private final class CloakUpdateUserDriver: SPUStandardUserDriver {
    private let pqGate: SparklePQSessionGate
    private weak var updates: Updates?
    @MainActor private var offeredItem: SUAppcastItem?
    @MainActor private var offerToken = UUID()
    @MainActor private var pendingTask: Task<Void, Never>?
    @MainActor private var activeCancel: (() -> Void)?
    init(hostBundle: Bundle, delegate: Updates, pqGate: SparklePQSessionGate) {
        updates = delegate; self.pqGate = pqGate; super.init(hostBundle: hostBundle, delegate: delegate)
    }
    @MainActor func clearOffer() {
        offerToken = UUID(); pendingTask?.cancel(); pendingTask = nil; activeCancel = nil
    }
    @MainActor func cancelActiveOffer() {
        let cancel = activeCancel
        clearOffer()
        cancel?()
    }
    // Sparkle delivers choices on the main thread. Resolve an open prompt once,
    // even when restoring defaults or switching channels cancels during async PQ verify.
    @MainActor private func runVerifiedOffer(
        _ item: SUAppcastItem, state: SPUUserUpdateState?,
        reply: @escaping @Sendable (SPUUserUpdateChoice) -> Void,
        verify: @escaping @MainActor () async -> (title: String, message: String)?
    ) {
        guard updates?.accepts(item) == true else { reply(updates?.reject(item, state) ?? .skip); return }
        clearOffer()
        offeredItem = item
        let token = UUID(); offerToken = token
        var replied = false
        let finish: @MainActor (SPUUserUpdateChoice?) -> Void = { [weak self] choice in
            guard !replied else { return }
            replied = true
            if let self, self.offerToken == token { self.activeCancel = nil; self.pendingTask = nil }
            if choice == nil { self?.superDismiss() }
            if let choice, self?.updates?.accepts(item) == true { reply(choice) }
            else { reply(self?.updates?.reject(item, state) ?? .skip) }
        }
        activeCancel = { finish(nil) }
        pendingTask = Task { @MainActor [weak self] in
            if let failure = await verify() {
                guard let self, self.offerToken == token, !Task.isCancelled else { finish(nil); return }
                self.superDismiss()
                Self.showPQBlockedAlert(title: failure.title, message: failure.message)
                finish(state?.stage == .notDownloaded ? .dismiss : .skip)
                return
            }
            guard let self, self.offerToken == token, !Task.isCancelled, self.updates?.accepts(item) == true else { finish(nil); return }
            let choose: @Sendable (SPUUserUpdateChoice) -> Void = { choice in MainActor.assumeIsolated { finish(choice) } }
            if let state { self.superShowFound(item, state, choose) } else { self.superShowReady(choose) }
        }
    }
    private func superDismiss() { super.dismissUpdateInstallation() }
    override func showDownloadInitiated(cancellation: @escaping () -> Void) {
        nonisolated(unsafe) let driver = self
        nonisolated(unsafe) let cancelDownload = cancellation
        let allowed = MainActor.assumeIsolated {
            driver.clearOffer()
            driver.activeCancel = { cancelDownload() }
            return driver.offeredItem.map { driver.updates?.accepts($0) == true } == true
        }
        if allowed { super.showDownloadInitiated { MainActor.assumeIsolated { driver.cancelActiveOffer() } } }
        else { MainActor.assumeIsolated { driver.cancelActiveOffer() } }
    }
    private func superShowFound(_ item: SUAppcastItem, _ state: SPUUserUpdateState, _ reply: @escaping @Sendable (SPUUserUpdateChoice) -> Void) { super.showUpdateFound(with: item, state: state, reply: reply) }
    private func superShowReady(_ reply: @escaping @Sendable (SPUUserUpdateChoice) -> Void) { super.showReady(toInstallAndRelaunch: reply) }
    @MainActor private static func showPQBlockedAlert(title: String, message: String) {
        let alert = NSAlert(); alert.alertStyle = .critical; alert.messageText = title; alert.informativeText = message
        alert.addButton(withTitle: "OK"); alert.runModal()
    }
    override func showUpdateFound(with appcastItem: SUAppcastItem, state: SPUUserUpdateState, reply: @escaping @Sendable (SPUUserUpdateChoice) -> Void) {
        let gate = pqGate; nonisolated(unsafe) let driver = self, item = appcastItem, st = state
        MainActor.assumeIsolated {
            driver.runVerifiedOffer(item, state: st, reply: reply) {
                guard let err = await gate.verifyBeforeDownload(item: item) else { return nil }
                return ("Update Blocked (ML-DSA-65 Check Failed)", "\(err.localizedDescription)\n\nCloak refused to download this update because its post-quantum signature failed verification.")
            }
        }
    }
    override func showReady(toInstallAndRelaunch reply: @escaping @Sendable (SPUUserUpdateChoice) -> Void) {
        let gate = pqGate; nonisolated(unsafe) let driver = self
        MainActor.assumeIsolated {
            guard let item = driver.offeredItem else { reply(.skip); return }
            driver.runVerifiedOffer(item, state: nil, reply: reply) {
                guard let err = await gate.verifyBeforeInstall() else { return nil }
                return ("Install Blocked (ML-DSA-65 Check Failed)", "\(err.localizedDescription)\n\nCloak blocked installation because the downloaded update failed post-quantum byte verification.")
            }
        }
    }
    override func showUpdateNotFoundWithError(_ error: any Error, acknowledgement: @escaping () -> Void) {
        super.dismissUpdateInstallation(); acknowledgement()
    }
    override func showUpdaterError(_ error: any Error, acknowledgement: @escaping () -> Void) {
        super.dismissUpdateInstallation(); acknowledgement()
    }
}
