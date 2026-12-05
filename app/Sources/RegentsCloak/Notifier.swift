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
        permission =
            switch await center.notificationSettings().authorizationStatus {
            case .authorized, .provisional, .ephemeral: .allowed
            case .denied: .refused
            case .notDetermined: .undecided
            @unknown default: .undecided
            }
    }

    /// Asks macOS to allow notices: from a press, or for a deposit that can
    /// expire (`ExpiryReminders`).
    func ask() async {
        guard let center else { return }
        _ = try? await center.requestAuthorization(options: [.alert, .sound])
        await refresh()
    }

    /// Posts a notice now, or schedules it for `date`, while notices are
    /// allowed. Pressing it opens `chat`'s conversation when one is named.
    func post(id: String, title: String, body: String = "", chat: UUID? = nil, at date: Date? = nil) {
        guard let center else { return }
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
        Task { [logger] in
            await refresh()
            guard permission == .allowed else { return }
            do {
                try await center.add(request)
            } catch {
                logger.error("could not post a notice: \(String(describing: error), privacy: .public)")
            }
        }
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
