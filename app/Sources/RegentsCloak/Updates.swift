import AppKit
import CloakChat
import CloakControl
import os
import Sparkle
import SwiftUI

extension Notification.Name {
    static let cloakSecurityProfileChanged = Notification.Name("sh.regents.cloak.securityProfileChanged")
}

/// Sparkle updates: clearnet-only maintenance traffic, EdDSA-verified,
/// disabled in Cloak Dev and paused under Local only / Anon only.
@MainActor
final class Updates: NSObject {
    nonisolated static let changelogURL = URL(string: "https://github.com/regents-ai/cloak/releases")!
    nonisolated static func pausedTitle(for profile: SecurityProfile) -> String { profile.updatesPausedTitle }

    private let statusPresenter = UpdateStatusPresenter()
    private lazy var userDriver = CloakUpdateUserDriver(hostBundle: .main, delegate: self, statusPresenter: statusPresenter)
    private lazy var updater = SPUUpdater(hostBundle: .main, applicationBundle: .main, userDriver: userDriver, delegate: self)
    private let logger = Logger(subsystem: "sh.regents.cloak.app", category: "updates")
    private let updatesEnabled = !Places.isDev && Bundle.main.object(forInfoDictionaryKey: "SUFeedURL") != nil
    private static let savedAutoCheckKey = "cloak.updates.userChecksAutomatically"
    private var updaterStarted = false
    private var profileObserver: NSObjectProtocol?

    private var profileAllowsClearnetUpdates: Bool { AppSettings.securityProfile(in: .standard) == .privateCloud }

    override init() {
        super.init()
        guard updatesEnabled else { return }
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

    private func applySecurityProfile() {
        guard updatesEnabled else { return }
        if profileAllowsClearnetUpdates {
            if UserDefaults.standard.object(forKey: Self.savedAutoCheckKey) != nil {
                updater.automaticallyChecksForUpdates = UserDefaults.standard.bool(forKey: Self.savedAutoCheckKey)
            }
            startUpdaterIfNeeded()
        } else {
            if UserDefaults.standard.object(forKey: Self.savedAutoCheckKey) == nil {
                UserDefaults.standard.set(updater.automaticallyChecksForUpdates, forKey: Self.savedAutoCheckKey)
            }
            updater.automaticallyChecksForUpdates = false
            if updaterStarted { userDriver.dismissUpdateInstallation() }
            statusPresenter.dismiss()
        }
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
        guard updatesEnabled else {
            statusPresenter.show(
                title: "Updates Disabled in Cloak Dev",
                message: "This is an isolated local test build (sh.regents.cloak.dev). Your release Cloak.app in /Applications updates independently through the normal channel.",
                notes: nil, changelogURL: Self.changelogURL, onDismiss: {})
            return
        }
        guard profileAllowsClearnetUpdates else {
            let profile = AppSettings.securityProfile(in: .standard)
            statusPresenter.show(
                title: Self.pausedTitle(for: profile),
                message: "Sparkle update checks connect directly over clearnet HTTPS and are paused while \(profile.title) is active. Switch Security Profile to All modes to check for updates.",
                notes: nil, changelogURL: Self.changelogURL,
                openSettings: { AppDelegate.current?.showGeneralSettings(.preferences) },
                onDismiss: {})
            return
        }
        startUpdaterIfNeeded()
        NSApp.setActivationPolicy(.regular)
        NSApp.activate(ignoringOtherApps: true)
        updater.checkForUpdates()
    }
}

extension Updates: @preconcurrency SPUUpdaterDelegate {
    func updaterMayCheck(forUpdates updater: SPUUpdater) -> Bool {
        updatesEnabled && profileAllowsClearnetUpdates
    }
    func updater(_ updater: SPUUpdater, didAbortWithError error: any Error) {
        let error = error as NSError
        guard !(error.domain == SUSparkleErrorDomain && error.code == Int(SUError.noUpdateError.rawValue)) else { return }
        logger.error("update stopped: \(error.domain, privacy: .public) \(error.code, privacy: .public)")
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

private final class CloakUpdateUserDriver: SPUStandardUserDriver {
    private let statusPresenter: UpdateStatusPresenter

    init(hostBundle: Bundle, delegate: (any SPUStandardUserDriverDelegate)?, statusPresenter: UpdateStatusPresenter) {
        self.statusPresenter = statusPresenter
        super.init(hostBundle: hostBundle, delegate: delegate)
    }

    override func showUpdateNotFoundWithError(_ error: any Error, acknowledgement: @escaping () -> Void) {
        guard AppSettings.securityProfile(in: .standard) == .privateCloud else {
            super.dismissUpdateInstallation(); acknowledgement(); return
        }
        let nsError = error as NSError
        let reason = (nsError.userInfo[SPUNoUpdateFoundReasonKey] as? NSNumber)?.intValue
        let isUpToDate = reason == Int(SPUNoUpdateFoundReason.onLatestVersion.rawValue)
            || reason == Int(SPUNoUpdateFoundReason.onNewerThanLatestVersion.rawValue) || reason == nil
        super.dismissUpdateInstallation()
        let item = nsError.userInfo[SPULatestAppcastItemFoundKey] as? SUAppcastItem
        let changelogURL = isUpToDate ? (item?.fullReleaseNotesURL ?? Updates.changelogURL) : item?.fullReleaseNotesURL
        let title = nsError.localizedDescription.isEmpty ? "You’re up to date!" : nsError.localizedDescription
        let fallbackVersion = Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? ""
        let message = nsError.localizedRecoverySuggestion ?? (fallbackVersion.isEmpty
            ? "Cloak is currently the newest version available."
            : "Cloak \(fallbackVersion) is currently the newest version available.")
        let presenter = self.statusPresenter
        nonisolated(unsafe) let ack = acknowledgement
        MainActor.assumeIsolated {
            presenter.show(title: title, message: message, notes: isUpToDate ? ReleaseNotes.current : nil, changelogURL: changelogURL, onDismiss: ack)
        }
    }

    override func showUpdaterError(_ error: any Error, acknowledgement: @escaping () -> Void) {
        guard AppSettings.securityProfile(in: .standard) == .privateCloud else {
            super.dismissUpdateInstallation(); acknowledgement(); return
        }
        let nsError = error as NSError
        super.dismissUpdateInstallation()
        let title = nsError.localizedDescription.isEmpty ? "Update Error" : nsError.localizedDescription
        let parts = [nsError.localizedFailureReason, nsError.localizedRecoverySuggestion]
            .compactMap { $0?.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }
        let message = parts.isEmpty ? "An error occurred while checking for updates. Please try again later." : parts.joined(separator: "\n\n")
        let presenter = self.statusPresenter
        nonisolated(unsafe) let ack = acknowledgement
        MainActor.assumeIsolated {
            presenter.show(title: title, message: message, notes: nil, changelogURL: nil, onDismiss: ack)
        }
    }

    override func showUpdateInFocus() {
        let presenter = self.statusPresenter
        if !MainActor.assumeIsolated({ presenter.bringToFrontIfVisible() }) { super.showUpdateInFocus() }
    }

    override func dismissUpdateInstallation() {
        let presenter = self.statusPresenter
        MainActor.assumeIsolated { presenter.dismiss() }
        super.dismissUpdateInstallation()
    }
}

@MainActor
private final class UpdateStatusPresenter: NSObject, NSWindowDelegate {
    private var window: ClosingWindow?
    private var onDismiss: (() -> Void)?

    func show(title: String, message: String, notes: ReleaseNotes?, changelogURL: URL?, openSettings: (() -> Void)? = nil, onDismiss: @escaping () -> Void) {
        dismiss()
        self.onDismiss = onDismiss
        let view = UpdateStatusView(
            title: title, message: message, notes: notes, changelogURL: changelogURL,
            openSettings: openSettings.map { action in { [weak self] in action(); self?.dismiss() } },
            openChangelog: { [weak self] url in NSWorkspace.shared.open(url); self?.dismiss() },
            close: { [weak self] in self?.dismiss() })
        let hosting = NSHostingController(rootView: view)
        let width: CGFloat = 300, height = max(hosting.sizeThatFits(in: CGSize(width: width, height: 540)).height, 180)
        let window = ClosingWindow(contentRect: NSRect(x: 0, y: 0, width: width, height: height),
                                   styleMask: [.titled, .closable], backing: .buffered, defer: false)
        window.title = ""; window.titlebarAppearsTransparent = true; window.isMovableByWindowBackground = true
        window.isReleasedWhenClosed = false
        window.standardWindowButton(.miniaturizeButton)?.isHidden = true
        window.standardWindowButton(.zoomButton)?.isHidden = true
        window.contentViewController = hosting
        window.setContentSize(NSSize(width: width, height: height))
        window.center()
        window.delegate = self
        self.window = window
        let wasAccessory = NSApp.activationPolicy() != .regular
        NSApp.setActivationPolicy(.regular); NSApp.activate(ignoringOtherApps: true); window.makeKeyAndOrderFront(nil)
        if wasAccessory {
            DispatchQueue.main.async { [weak window] in
                guard let window, window.isVisible else { return }
                NSApp.activate(ignoringOtherApps: true); window.makeKeyAndOrderFront(nil)
            }
        }
    }

    func bringToFrontIfVisible() -> Bool {
        guard let window, window.isVisible else { return false }
        NSApp.setActivationPolicy(.regular); NSApp.activate(ignoringOtherApps: true); window.makeKeyAndOrderFront(nil)
        return true
    }

    func dismiss() {
        let closing = window; window = nil
        let callback = onDismiss; onDismiss = nil
        if let closing { closing.delegate = nil; closing.orderOut(nil); AppWindow.leaveDock(closing: closing) }
        callback?()
    }

    func windowWillClose(_ notification: Notification) {
        let closed = notification.object as? NSWindow
        if closed === window { window = nil }
        let callback = onDismiss; onDismiss = nil
        AppWindow.leaveDock(closing: closed)
        callback?()
    }
}

private struct UpdateStatusView: View {
    let title: String
    let message: String
    let notes: ReleaseNotes?
    let changelogURL: URL?
    let openSettings: (() -> Void)?
    let openChangelog: (URL) -> Void
    let close: () -> Void
    @State private var hoveringSettings = false
    @State private var hoveringLink = false

    var body: some View {
        VStack(spacing: 12) {
            Image(nsImage: NSApp.applicationIconImage)
                .resizable().interpolation(.high).frame(width: 64, height: 64).accessibilityHidden(true)
            VStack(spacing: 6) {
                Text(title).font(.headline).multilineTextAlignment(.center)
                Text(message).font(.subheadline).foregroundStyle(.secondary).multilineTextAlignment(.center).fixedSize(horizontal: false, vertical: true)
            }
            if let notes { ReleaseNotesLines(notes: notes).font(.footnote) }
            if let openSettings {
                Button(action: openSettings) {
                    Text("Settings").underline()
                        .font(.footnote.weight(.medium)).foregroundStyle(Color(nsColor: .linkColor))
                }
                .buttonStyle(.plain)
                .onHover { hovering in
                    guard hovering != hoveringSettings else { return }
                    hoveringSettings = hovering
                    if hovering { NSCursor.pointingHand.push() } else { NSCursor.pop() }
                }
                .onDisappear { if hoveringSettings { hoveringSettings = false; NSCursor.pop() } }
                .help("Opens Cloak Settings Preferences.")
                .accessibilityLabel("Settings")
                .accessibilityHint("Opens Cloak Settings Preferences.")
            }
            if let changelogURL {
                Button { openChangelog(changelogURL) } label: {
                    HStack(spacing: 3) {
                        Text("View Changelog on GitHub").underline()
                        Image(systemName: "arrow.up.right").font(.caption2.weight(.semibold)).accessibilityHidden(true)
                    }
                    .font(.footnote.weight(.medium)).foregroundStyle(Color(nsColor: .linkColor))
                }
                .buttonStyle(.plain)
                .onHover { hovering in
                    guard hovering != hoveringLink else { return }
                    hoveringLink = hovering
                    if hovering { NSCursor.pointingHand.push() } else { NSCursor.pop() }
                }
                .onDisappear { if hoveringLink { hoveringLink = false; NSCursor.pop() } }
                .help("Opens Cloak's release notes on GitHub.")
                .accessibilityLabel("View Changelog on GitHub")
                .accessibilityHint("Opens Cloak's releases page on GitHub.")
            }
            Button(action: close) { Text("OK").frame(maxWidth: .infinity) }
                .buttonStyle(.cloakProminent).controlSize(.large).keyboardShortcut(.defaultAction).padding(.top, 4)
        }
        .padding(.horizontal, 22).padding(.top, 4).padding(.bottom, 20).frame(width: 300)
    }
}
