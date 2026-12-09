import Foundation
import Synchronization

/// Privacy-safe operational status bridge between Cloak.app and CloakWidgets.appex (never carries prompts, keys, or addresses).
public struct WidgetSnapshot: Codable, Sendable, Equatable {
    public var phaseRaw: String; public var phaseTitle: String; public var startStepTitle: String?
    public var coverEnabled: Bool; public var activeMode: String; public var localReady: Bool
    public var anonVExpiryDays: Int?; public var servingActive: Bool?; public var servingModel: String?
    public var servingTPS: Double?; public var servingRequests: Int?; public var updatedAt: Date

    public init(
        phaseRaw: String = "paused", phaseTitle: String = "Paused", startStepTitle: String? = nil,
        coverEnabled: Bool = true, activeMode: String = "local", localReady: Bool = false,
        anonVExpiryDays: Int? = nil, servingActive: Bool? = nil, servingModel: String? = nil,
        servingTPS: Double? = nil, servingRequests: Int? = nil, updatedAt: Date = .now
    ) {
        self.phaseRaw = phaseRaw; self.phaseTitle = phaseTitle; self.startStepTitle = startStepTitle
        self.coverEnabled = coverEnabled; self.activeMode = activeMode; self.localReady = localReady
        self.anonVExpiryDays = anonVExpiryDays; self.servingActive = servingActive; self.servingModel = servingModel
        self.servingTPS = servingTPS; self.servingRequests = servingRequests; self.updatedAt = updatedAt
    }

    public var isRunning: Bool { phaseRaw == "running" }
    public var isStarting: Bool { phaseRaw == "preparing" }
    public var isActiveOrStarting: Bool { isRunning || isStarting }

    public var modeLabel: String {
        switch activeMode { case "near": "NEAR AI"; case "token": "Private Cloud"; case "v": "Anon Inference"; default: "Local" }
    }
    public var modeSymbol: String {
        switch activeMode { case "near": "cpu"; case "token": "dollarsign.circle"; case "v": "theatermasks"; default: "laptopcomputer" }
    }

    public static let placeholder = WidgetSnapshot(phaseRaw: "running", phaseTitle: "Running", coverEnabled: true, activeMode: "local", localReady: true, updatedAt: .now)
}

public enum WidgetCommand: String, Codable, Sendable, CaseIterable {
    case start, pause, toggleTor, enableCover, disableCover, toggleCover
    case newChat, newLocalChat, newNearChat, newTokenChat, newAnonChat
    case openFunds, openTour, openSettings, openServing
}

public struct DispatchedWidgetCommand: Equatable, Sendable {
    public let id: UUID?
    public let command: WidgetCommand
    public init(id: UUID?, command: WidgetCommand) { self.id = id; self.command = command }
}

public enum WidgetBridge {
    public static let appGroup = "367G3Z7G3J.sh.regents.cloak"
    public static let darwinCommandNotification = "sh.regents.cloak.widgetCommand"
    private static let snapshotKey = "cloak.widget.snapshot.v1"
    private static let commandKey = "cloak.widget.command.v1"
    private static let handledCommandIDs = Mutex<[UUID]>([])

    private struct PendingCommand: Codable { let id: UUID; let command: WidgetCommand; let createdAt: Date }
    private static var defaults: UserDefaults { UserDefaults(suiteName: appGroup) ?? .standard }

    public static func readSnapshot() -> WidgetSnapshot {
        defaults.data(forKey: snapshotKey).flatMap { try? JSONDecoder().decode(WidgetSnapshot.self, from: $0) } ?? WidgetSnapshot()
    }

    public static func writeSnapshot(_ snapshot: WidgetSnapshot) {
        guard !Places.isDev, let data = try? JSONEncoder().encode(snapshot) else { return }
        defaults.set(data, forKey: snapshotKey)
    }

    @discardableResult
    public static func sendCommand(_ command: WidgetCommand, id: UUID = UUID()) -> UUID {
        if let data = try? JSONEncoder().encode(PendingCommand(id: id, command: command, createdAt: .now)) {
            defaults.set(data, forKey: commandKey)
        }
        CFNotificationCenterPostNotification(CFNotificationCenterGetDarwinNotifyCenter(), CFNotificationName(darwinCommandNotification as CFString), nil, nil, true)
        return id
    }

    public static func takePendingCommand(maxAge: TimeInterval = 30) -> WidgetCommand? {
        takePendingDispatchedCommand(maxAge: maxAge)?.command
    }

    public static func takePendingDispatchedCommand(maxAge: TimeInterval = 30) -> DispatchedWidgetCommand? {
        guard let data = defaults.data(forKey: commandKey), let pending = try? JSONDecoder().decode(PendingCommand.self, from: data) else { return nil }
        defaults.removeObject(forKey: commandKey)
        guard Date.now.timeIntervalSince(pending.createdAt) <= maxAge else { return nil }
        return DispatchedWidgetCommand(id: pending.id, command: pending.command)
    }

    /// Claims a dispatched command ID so duplicate Darwin + URL deliveries execute at most once.
    public static func claimCommand(id: UUID?) -> Bool {
        guard let id else { return true }
        return handledCommandIDs.withLock { ids in
            if ids.contains(id) { return false }
            ids.append(id)
            if ids.count > 64 { ids.removeFirst(ids.count - 64) }
            return true
        }
    }

    public static var urlScheme: String { Bundle.main.bundleIdentifier == "sh.regents.cloak.dev" ? "cloak-dev" : "cloak" }
    public static func actionURL(for command: WidgetCommand, id: UUID? = nil) -> URL {
        var comps = URLComponents()
        comps.scheme = urlScheme
        comps.host = "action"
        comps.path = "/\(command.rawValue)"
        if let id { comps.queryItems = [URLQueryItem(name: "id", value: id.uuidString)] }
        return comps.url!
    }
    public static func command(from url: URL) -> WidgetCommand? {
        dispatchedCommand(from: url)?.command
    }
    public static func dispatchedCommand(from url: URL) -> DispatchedWidgetCommand? {
        guard url.scheme?.lowercased() == urlScheme, url.host?.lowercased() == "action",
              let cmd = WidgetCommand(rawValue: url.path.trimmingCharacters(in: CharacterSet(charactersIn: "/"))) else { return nil }
        let id = URLComponents(url: url, resolvingAgainstBaseURL: false)?
            .queryItems?.first(where: { $0.name == "id" })?.value.flatMap(UUID.init(uuidString:))
        return DispatchedWidgetCommand(id: id, command: cmd)
    }
}
