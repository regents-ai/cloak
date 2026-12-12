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
    var hasUpdate: Bool { availableVersion != nil }
}

/// Sparkle updates: clearnet-only maintenance traffic, EdDSA + optional ML-DSA-65,
/// disabled in Cloak Dev and paused under Local only / Anon only.
@MainActor
final class Updates: NSObject {
    nonisolated static let changelogURL = URL(string: "https://github.com/regents-ai/cloak/releases")!
    nonisolated static func pausedTitle(for profile: SecurityProfile) -> String { profile.updatesPausedTitle }

    let availability = UpdateAvailability()
    private lazy var pqGate = SparklePQSessionGate(publicKeyBase64: Self.pinnedPQPublicKey(), logger: logger)
    private lazy var userDriver = CloakUpdateUserDriver(hostBundle: .main, delegate: self, pqGate: pqGate)
    private lazy var updater = SPUUpdater(hostBundle: .main, applicationBundle: .main, userDriver: userDriver, delegate: self)
    private let logger = Logger(subsystem: "sh.regents.cloak.app", category: "updates")
    private let updatesEnabled = !Places.isDev && Bundle.main.object(forInfoDictionaryKey: "SUFeedURL") != nil
    private static let savedAutoCheckKey = "cloak.updates.userChecksAutomatically"
    private static let lastCheckedAtKey = "cloak.updates.lastCheckedAt"
    private static let silentCheckInterval: TimeInterval = 1_800
    private var updaterStarted = false
    private var channel = AppSettings.standard.updateChannel
    private var pendingChannelCheck: NSKeyValueObservation?
    private enum Recovery { case idle, resume, skipped, rechecking }
    private var recovery = Recovery.idle
    private var lastSilentCheck: Date?
    private var deferredCheckTask: Task<Void, Never>?
    private var profileObserver: NSObjectProtocol?

    private nonisolated static func pinnedPQPublicKey() -> String? {
        guard let raw = Bundle.main.object(forInfoDictionaryKey: "RegentsPQReleasePublicKey") as? String else { return nil }
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : trimmed
    }

    private var profileAllowsClearnetUpdates: Bool { AppSettings.securityProfile(in: .standard) == .privateCloud }
    var currentVersion: String {
        let info = Bundle.main.infoDictionary
        return "\(info?["CFBundleShortVersionString"] as? String ?? "–") (\(info?["CFBundleVersion"] as? String ?? "–"))"
    }

    override init() {
        super.init()
        availability.lastCheckedAt = UserDefaults.standard.object(forKey: Self.lastCheckedAtKey) as? Date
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

    private func applySecurityProfile() {
        deferredCheckTask?.cancel(); deferredCheckTask = nil
        guard updatesEnabled else { availability.availableVersion = nil; availability.status = .devBuild; return }
        if profileAllowsClearnetUpdates {
            if case .paused = availability.status { availability.status = .idle }
            if UserDefaults.standard.object(forKey: Self.savedAutoCheckKey) != nil {
                updater.automaticallyChecksForUpdates = UserDefaults.standard.bool(forKey: Self.savedAutoCheckKey)
            }
            startUpdaterIfNeeded()
            deferredCheckTask = Task { @MainActor [weak self] in
                try? await Task.sleep(for: .seconds(4))
                guard !Task.isCancelled else { return }
                self?.refreshAvailabilityIfAllowed()
            }
        } else {
            let title = AppSettings.securityProfile(in: .standard).title
            availability.availableVersion = nil; availability.status = .paused(title); lastSilentCheck = nil
            if UserDefaults.standard.object(forKey: Self.savedAutoCheckKey) == nil {
                UserDefaults.standard.set(updater.automaticallyChecksForUpdates, forKey: Self.savedAutoCheckKey)
            }
            updater.automaticallyChecksForUpdates = false
            if updaterStarted { userDriver.cancelOffer?() }
        }
        // Restoring defaults resets the channel and posts the profile change notification.
        refreshChannelIfChanged()
    }

    func selectChannel(_ selection: UpdateChannel) {
        AppSettings.standard.updateChannel = selection
        refreshChannelIfChanged()
    }

    private func refreshChannelIfChanged() {
        let selection = AppSettings.standard.updateChannel
        if channel == selection { return }
        channel = selection
        availability.availableVersion = nil
        if profileAllowsClearnetUpdates { availability.status = .idle }
        availability.lastCheckedAt = nil
        UserDefaults.standard.removeObject(forKey: Self.lastCheckedAtKey)
        lastSilentCheck = nil
        pendingChannelCheck = nil
        if updaterStarted && updater.sessionInProgress {
            // Scheduling and permission prompts also occupy Sparkle without finishing an update check.
            if profileAllowsClearnetUpdates { availability.status = .switching }
            pendingChannelCheck = updater.observe(\.sessionInProgress) { [weak self] _, _ in
                // Let Sparkle deliver the previous session's final callbacks first.
                Task { @MainActor [weak self] in
                    if let self, self.pendingChannelCheck != nil, !self.updater.sessionInProgress {
                        self.pendingChannelCheck = nil
                        self.checkInline()
                    }
                }
            }
            userDriver.cancelOffer?()
        } else { checkInline() }
    }

    private var acceptsCheckResult: Bool {
        pendingChannelCheck == nil && profileAllowsClearnetUpdates && channel == AppSettings.standard.updateChannel
    }

    fileprivate func accepts(_ item: SUAppcastItem) -> Bool {
        acceptsCheckResult && item.channel == (channel == .beta ? "beta" : nil)
    }

    fileprivate func reject(_ item: SUAppcastItem, _ state: SPUUserUpdateState?) -> SPUUserUpdateChoice {
        guard let state else { return .skip } // Cancel a prepared install, including install on quit.
        if state.stage == .notDownloaded && !item.isMajorUpgrade && !item.isInformationOnlyUpdate { return .dismiss }
        recovery = .skipped
        return .skip
    }

    func checkInline() { refreshAvailabilityIfAllowed(force: true) }

    /// Settings and the menu share one check. Only automatic refreshes are throttled.
    func refreshAvailabilityIfAllowed(force: Bool = false) {
        guard updatesEnabled else { availability.availableVersion = nil; availability.status = .devBuild; return }
        guard profileAllowsClearnetUpdates else {
            availability.availableVersion = nil
            availability.status = .paused(AppSettings.securityProfile(in: .standard).title)
            return
        }
        if !force, let last = lastSilentCheck, Date().timeIntervalSince(last) < Self.silentCheckInterval { return }
        startUpdaterIfNeeded()
        guard updaterStarted else { availability.status = .error("Update engine could not start."); return }
        guard pendingChannelCheck == nil, updater.canCheckForUpdates, !updater.sessionInProgress else { return }
        if force || availability.status == .idle { availability.status = .checking }
        lastSilentCheck = Date()
        // A probe cannot cancel a staged update. A user check can, and the
        // next one clears Sparkle's skip marker, which spans both channels.
        if recovery == .idle { updater.checkForUpdateInformation() }
        else {
            recovery = recovery == .skipped ? .rechecking : .idle
            updater.checkForUpdates()
        }
    }

    /// Launches Sparkle's interactive installer.
    func installAvailableUpdate() {
        guard updatesEnabled, profileAllowsClearnetUpdates else { checkInline(); return }
        startUpdaterIfNeeded()
        NSApp.setActivationPolicy(.regular)
        NSApp.activate(ignoringOtherApps: true)
        updater.checkForUpdates()
    }

    var updatesAvailabilityReason: String? {
        if !updatesEnabled { return "Disabled in Cloak Dev — release Cloak.app updates independently." }
        if !profileAllowsClearnetUpdates {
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

    func allowedChannels(for updater: SPUUpdater) -> Set<String> { AppSettings.standard.updateChannel == .beta ? ["beta"] : [] }

    func updater(_ updater: SPUUpdater, didFindValidUpdate item: SUAppcastItem) {
        if !acceptsCheckResult { return }
        guard accepts(item) else {
            availability.availableVersion = nil
            if recovery == .rechecking {
                availability.status = .error("The previous update is still closing. Check again in a moment.")
            } else {
                recovery = .resume
                availability.status = .switching
            }
            return
        }
        recordCheckedNow()
        let version = "\(item.displayVersionString) (\(item.versionString))"
        availability.availableVersion = version
        availability.status = .available(version, channel)
    }

    func updater(_ updater: SPUUpdater, didFinishUpdateCycleFor updateCheck: SPUUpdateCheck, error: (any Error)?) {
        userDriver.cancelOffer = nil
        if recovery == .rechecking { recovery = .idle }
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
        userDriver.cancelOffer = nil
        pqGate.verifyDownloadedArchive(for: item)
    }

    func updater(_ updater: SPUUpdater, didAbortWithError error: any Error) {
        pqGate.reset()
        if !acceptsCheckResult { return }
        let nsError = error as NSError
        if nsError.domain == SUSparkleErrorDomain && nsError.code == Int(SUError.noUpdateError.rawValue) {
            recordCheckedNow()
            availability.availableVersion = nil
            let reason = (nsError.userInfo[SPUNoUpdateFoundReasonKey] as? NSNumber)?.intValue
            let current = reason == Int(SPUNoUpdateFoundReason.onLatestVersion.rawValue)
                || reason == Int(SPUNoUpdateFoundReason.onNewerThanLatestVersion.rawValue) || reason == nil
            availability.status = current ? .upToDate : .error(nsError.localizedDescription)
            return
        }
        if availability.status == .checking || availability.status == .switching {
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
    private var manifest: SparklePQVerifier.VerifiedManifest?, archiveVerified = false, archiveFailure: Error?
    init(publicKeyBase64: String?, logger: Logger) { self.publicKeyBase64 = publicKeyBase64; self.logger = logger }
    var isEnforced: Bool { publicKeyBase64 != nil }
    func reset() { manifest = nil; archiveVerified = false; archiveFailure = nil }
    func validateEndpoint(for item: SUAppcastItem) throws {
        guard isEnforced else { return }
        do { _ = try SparklePQVerifier.parseReleaseEndpoint(from: item.fileURL) } catch {
            logger.error("blocked untrusted Sparkle enclosure URL")
            throw NSError(domain: "sh.regents.cloak.pq-update", code: 1, userInfo: [NSLocalizedDescriptionKey: error.localizedDescription])
        }
    }
    func verifyBeforeDownload(item: SUAppcastItem) async -> Error? {
        reset(); guard let key = publicKeyBase64 else { return nil }
        let delta = (Bundle.main.object(forInfoDictionaryKey: "CFBundleVersion") as? String).flatMap { item.deltaUpdates?[$0]?.fileURL?.lastPathComponent }
        do { manifest = try await SparklePQVerifier.verifyManifest(fileURL: item.fileURL, displayVersion: item.displayVersionString, build: item.versionString, deltaFilename: delta, publicKeyBase64: key); return nil }
        catch { logger.error("ML-DSA-65 Stage 1 verification failed"); return error }
    }
    func verifyDownloadedArchive(for item: SUAppcastItem) {
        guard isEnforced else { return }
        guard let manifest, let name = item.fileURL?.lastPathComponent else { archiveVerified = false; archiveFailure = SparklePQVerifier.VerificationError.artifactNotFound("downloaded archive"); return }
        do { _ = try SparklePQVerifier.verifyDownloadedArchive(filename: name, manifest: manifest, sparkleCacheRoot: cacheRoot); archiveVerified = true; archiveFailure = nil }
        catch { archiveVerified = false; archiveFailure = error; logger.error("ML-DSA-65 Stage 2 archive verification failed") }
    }
    func verifyBeforeInstall() async -> Error? {
        guard isEnforced else { return nil }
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
    var cancelOffer: (() -> Void)?
    init(hostBundle: Bundle, delegate: Updates, pqGate: SparklePQSessionGate) {
        updates = delegate; self.pqGate = pqGate; super.init(hostBundle: hostBundle, delegate: delegate)
    }
    // Sparkle delivers choices on the main thread. Resolve an open prompt once,
    // even when restoring defaults closes it before the user responds.
    @MainActor private func present(_ item: SUAppcastItem, state: SPUUserUpdateState?, reply: @escaping @Sendable (SPUUserUpdateChoice) -> Void) {
        guard updates?.accepts(item) == true else { reply(updates?.reject(item, state) ?? .skip); return }
        offeredItem = item
        let finish: @MainActor (SPUUserUpdateChoice?) -> Void = { [weak self] choice in
            guard let self, cancelOffer != nil, offeredItem === item else { return }
            cancelOffer = nil
            if choice == nil { superDismiss() }
            if let choice, updates?.accepts(item) == true { reply(choice) }
            else { reply(updates?.reject(item, state) ?? .skip) }
        }
        cancelOffer = { finish(nil) }
        let choose: @Sendable (SPUUserUpdateChoice) -> Void = { choice in
            MainActor.assumeIsolated { finish(choice) }
        }
        if let state { superShowFound(item, state, choose) }
        else { superShowReady(choose) }
    }
    private func superDismiss() { super.dismissUpdateInstallation() }
    override func showDownloadInitiated(cancellation: @escaping () -> Void) {
        cancelOffer = { [weak self] in self?.cancelOffer = nil; cancellation() }
        nonisolated(unsafe) let driver = self
        let allowed = MainActor.assumeIsolated { driver.offeredItem.map { driver.updates?.accepts($0) == true } == true }
        if allowed { super.showDownloadInitiated { [weak self] in self?.cancelOffer?() } }
        else { cancelOffer?() }
    }
    private func superShowFound(_ item: SUAppcastItem, _ state: SPUUserUpdateState, _ reply: @escaping @Sendable (SPUUserUpdateChoice) -> Void) { super.showUpdateFound(with: item, state: state, reply: reply) }
    private func superShowReady(_ reply: @escaping @Sendable (SPUUserUpdateChoice) -> Void) { super.showReady(toInstallAndRelaunch: reply) }
    @MainActor private static func showPQBlockedAlert(title: String, message: String) {
        let alert = NSAlert(); alert.alertStyle = .critical; alert.messageText = title; alert.informativeText = message
        alert.addButton(withTitle: "OK"); alert.runModal()
    }
    override func showUpdateFound(with appcastItem: SUAppcastItem, state: SPUUserUpdateState, reply: @escaping @Sendable (SPUUserUpdateChoice) -> Void) {
        let gate = pqGate; nonisolated(unsafe) let driver = self, item = appcastItem, st = state
        Task { @MainActor in
            guard driver.updates?.accepts(item) == true else { reply(driver.updates?.reject(item, st) ?? .skip); return }
            if let err = await gate.verifyBeforeDownload(item: item) {
                driver.superDismiss()
                Self.showPQBlockedAlert(title: "Update Blocked (ML-DSA-65 Check Failed)", message: "\(err.localizedDescription)\n\nCloak refused to download this update because its post-quantum signature failed verification.")
                reply(st.stage == .notDownloaded ? .dismiss : .skip); return
            }
            driver.present(item, state: st, reply: reply)
        }
    }
    override func showReady(toInstallAndRelaunch reply: @escaping @Sendable (SPUUserUpdateChoice) -> Void) {
        let gate = pqGate; nonisolated(unsafe) let driver = self
        Task { @MainActor in
            guard let item = driver.offeredItem, driver.updates?.accepts(item) == true else { reply(.skip); return }
            if let err = await gate.verifyBeforeInstall() {
                driver.superDismiss()
                Self.showPQBlockedAlert(title: "Install Blocked (ML-DSA-65 Check Failed)", message: "\(err.localizedDescription)\n\nCloak blocked installation because the downloaded update failed post-quantum byte verification.")
                reply(.skip); return
            }
            driver.present(item, state: nil, reply: reply)
        }
    }
    override func showUpdateNotFoundWithError(_ error: any Error, acknowledgement: @escaping () -> Void) {
        super.dismissUpdateInstallation(); acknowledgement()
    }
    override func showUpdaterError(_ error: any Error, acknowledgement: @escaping () -> Void) {
        super.dismissUpdateInstallation(); acknowledgement()
    }
}
