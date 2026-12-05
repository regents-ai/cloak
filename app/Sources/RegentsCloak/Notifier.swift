import AppKit
import Observation
import os
import UserNotifications

/// Cloak's macOS notices, in one place: the only code that asks for
/// permission (`ask`: from a press, or for a deposit that can expire),
/// posts and schedules notices,
/// and hears one pressed (`onOpen`). A notice never shows a prompt, an
/// answer, a chat title or an amount of money. Nothing posts without a
/// bundle identifier, as in a run from the command line.
@MainActor
@Observable
final class Notifier {
    static let shared = Notifier()

    enum Permission: Sendable {
        case undecided, allowed, refused, unavailable
    }

    /// macOS's answer, read at launch (`start`), on each `refresh` and after `ask`.
    private(set) var permission = Permission.undecided

    /// Last notification registration or delivery error reported by macOS, if any.
    private(set) var lastError: String?

    /// Runs when a notice is pressed, with the chat it is about, if any.
    @ObservationIgnored var onOpen: ((UUID?) -> Void)?

    @ObservationIgnored private let delegate = Delegate()
    @ObservationIgnored private let logger = Logger(subsystem: "sh.regents.cloak.app", category: "notices")
    nonisolated private static let chatKey = "chat"

    private var center: UNUserNotificationCenter? {
        Bundle.main.bundleIdentifier == nil ? nil : .current()
    }

    private init() {}

    /// Hears pressed notices and reads the permission; once, at launch.
    func start() {
        center?.delegate = delegate
        Task { await refresh() }
    }

    func refresh() async {
        guard let center else {
            permission = .unavailable
            return
        }
        let status = await center.notificationSettings().authorizationStatus
        switch status {
        case .authorized, .provisional, .ephemeral:
            lastError = nil
            permission = .allowed
        case .denied:
            lastError = nil
            permission = .refused
        case .notDetermined:
            permission = lastError == nil ? .undecided : .unavailable
        @unknown default:
            permission = .undecided
        }
    }

    /// Asks macOS to allow notices: from a press, or for a deposit that can
    /// expire (`ExpiryReminders`).
    func ask() async {
        guard let center else {
            permission = .unavailable
            lastError = "Notifications require an app bundle identifier."
            return
        }
        do {
            _ = try await center.requestAuthorization(options: [.alert, .sound])
            lastError = nil
        } catch {
            lastError = error.localizedDescription
            logger.error("could not ask for notice permission: \(String(describing: error), privacy: .public)")
        }
        await refresh()
    }

    /// Pending notification identifiers currently registered with macOS.
    func pendingIdentifiers() async -> Set<String> {
        guard let center else { return [] }
        return Set(await center.pendingNotificationRequests().map(\.identifier))
    }

    /// Posts a notice now, or schedules it for `date`, while notices are
    /// allowed. Returns `nil` once accepted by macOS, or the error string.
    @discardableResult
    func deliver(id: String, title: String, body: String = "", chat: UUID? = nil, at date: Date? = nil) async -> String? {
        guard let center else { return "Notifications require an app bundle identifier." }
        await refresh()
        guard permission == .allowed else {
            return lastError ?? "Notifications aren't enabled in System Settings."
        }
        let content = UNMutableNotificationContent()
        content.title = title
        content.body = body
        content.sound = .default
        if let chat { content.userInfo = [Self.chatKey: chat.uuidString] }
        let trigger = date.map {
            UNCalendarNotificationTrigger(
                dateMatching: Calendar.current.dateComponents([.year, .month, .day, .hour, .minute], from: $0), repeats: false)
        }
        let request = UNNotificationRequest(identifier: id, content: content, trigger: trigger)
        do {
            try await center.add(request)
            lastError = nil
            return nil
        } catch {
            let message = error.localizedDescription
            lastError = message
            logger.error("could not post a notice: \(String(describing: error), privacy: .public)")
            return message
        }
    }

    /// Posts a notice now, or schedules it for `date`, while notices are
    /// allowed. Pressing it opens `chat`'s conversation when one is named.
    func post(id: String, title: String, body: String = "", chat: UUID? = nil, at date: Date? = nil) {
        Task { _ = await deliver(id: id, title: title, body: body, chat: chat, at: date) }
    }

    func removePending(_ ids: [String]) {
        center?.removePendingNotificationRequests(withIdentifiers: ids)
    }

    func openSystemSettings() {
        guard let url = URL(string: "x-apple.systempreferences:com.apple.Notifications-Settings.extension") else { return }
        NSWorkspace.shared.open(url)
    }

    private final class Delegate: NSObject, UNUserNotificationCenterDelegate {
        /// Shown while Cloak is in front too: each is posted only while the
        /// window it is about is not.
        func userNotificationCenter(
            _ center: UNUserNotificationCenter, willPresent notification: UNNotification
        ) async -> UNNotificationPresentationOptions {
            [.banner, .sound]
        }

        func userNotificationCenter(_ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse) async {
            let chat = (response.notification.request.content.userInfo[Notifier.chatKey] as? String).flatMap(UUID.init(uuidString:))
            await MainActor.run { Notifier.shared.onOpen?(chat) }
        }
    }
}
