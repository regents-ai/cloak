import AppKit
import Observation
import os
import UserNotifications

/// Cloak's macOS notification hub: permission checks, scheduling, and click routing.
@MainActor
@Observable
final class Notifier {
    static let shared = Notifier()

    enum Permission: Sendable { case undecided, allowed, refused, unavailable }
    enum Category: String, Sendable { case security, download, chat, work, general }

    private(set) var permission = Permission.undecided
    private(set) var lastError: String?
    @ObservationIgnored var onOpen: ((UUID?) -> Void)?
    @ObservationIgnored var onOpenTaskmarket: ((String?) -> Void)?
    @ObservationIgnored private let delegate = Delegate()
    @ObservationIgnored private let logger = Logger(subsystem: "sh.regents.cloak.app", category: "notices")
    nonisolated private static let chatKey = "chat"
    nonisolated private static let taskmarketOpKey = "taskmarketOp"

    private var center: UNUserNotificationCenter? { Bundle.main.bundleIdentifier == nil ? nil : .current() }
    private init() {}

    func start() { center?.delegate = delegate; Task { await refresh() } }

    func refresh() async {
        guard let center else { permission = .unavailable; return }
        switch await center.notificationSettings().authorizationStatus {
        case .authorized, .provisional, .ephemeral: lastError = nil; permission = .allowed
        case .denied: lastError = nil; permission = .refused
        case .notDetermined: permission = lastError == nil ? .undecided : .unavailable
        @unknown default: permission = .undecided
        }
    }

    func ask() async {
        guard let center else {
            permission = .unavailable; lastError = "Notifications require an app bundle identifier."; return
        }
        do { _ = try await center.requestAuthorization(options: [.alert, .sound]); lastError = nil }
        catch {
            lastError = error.localizedDescription
            logger.error("could not ask for notice permission: \(String(describing: error), privacy: .public)")
        }
        await refresh()
    }

    func pendingIdentifiers() async -> Set<String> {
        guard let center else { return [] }
        return Set(await center.pendingNotificationRequests().map(\.identifier))
    }

    @discardableResult
    func deliver(id: String, title: String, body: String = "", chat: UUID? = nil, taskmarketOpID: String? = nil, at date: Date? = nil, category: Category = .general, bypassCategoryFilter: Bool = false) async -> String? {
        let effectiveCategory: Category = (category == .general && taskmarketOpID != nil) ? .work : category
        guard bypassCategoryFilter || AppSettings.standard.shouldNotify(effectiveCategory) else { return nil }
        guard let center else { return "Notifications require an app bundle identifier." }
        await refresh()
        guard permission == .allowed else { return lastError ?? "Notifications aren't enabled in System Settings." }
        let content = UNMutableNotificationContent()
        content.title = title; content.body = body; content.sound = AppSettings.standard.notifySound ? .default : nil
        var info: [AnyHashable: Any] = [:]
        if let chat { info[Self.chatKey] = chat.uuidString }
        if let taskmarketOpID { info[Self.taskmarketOpKey] = taskmarketOpID }
        if !info.isEmpty { content.userInfo = info }
        let trigger = date.map {
            UNCalendarNotificationTrigger(dateMatching: Calendar.current.dateComponents([.year, .month, .day, .hour, .minute], from: $0), repeats: false)
        }
        do {
            try await center.add(UNNotificationRequest(identifier: id, content: content, trigger: trigger))
            lastError = nil; return nil
        } catch {
            lastError = error.localizedDescription
            logger.error("could not post a notice: \(String(describing: error), privacy: .public)")
            return error.localizedDescription
        }
    }

    func post(id: String, title: String, body: String = "", chat: UUID? = nil, taskmarketOpID: String? = nil, at date: Date? = nil, category: Category = .general) {
        Task { _ = await deliver(id: id, title: title, body: body, chat: chat, taskmarketOpID: taskmarketOpID, at: date, category: category) }
    }

    func removePending(_ ids: [String]) { center?.removePendingNotificationRequests(withIdentifiers: ids) }

    func openSystemSettings() {
        if let url = URL(string: "x-apple.systempreferences:com.apple.Notifications-Settings.extension") { NSWorkspace.shared.open(url) }
    }

    private final class Delegate: NSObject, UNUserNotificationCenterDelegate {
        func userNotificationCenter(_ center: UNUserNotificationCenter, willPresent notification: UNNotification) async -> UNNotificationPresentationOptions {
            let playSound = await MainActor.run { AppSettings.standard.notifySound }
            return playSound ? [.banner, .sound] : [.banner]
        }

        func userNotificationCenter(_ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse) async {
            let info = response.notification.request.content.userInfo
            if let opID = info[Notifier.taskmarketOpKey] as? String {
                await MainActor.run { Notifier.shared.onOpenTaskmarket?(opID) }
                return
            }
            let chat = (info[Notifier.chatKey] as? String).flatMap(UUID.init(uuidString:))
            await MainActor.run { Notifier.shared.onOpen?(chat) }
        }
    }
}
