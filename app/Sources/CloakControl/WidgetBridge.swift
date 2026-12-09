import Foundation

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

    public var requiresURLConfirmation: Bool { switch self { case .start, .pause, .toggleTor, .enableCover, .disableCover, .toggleCover: true; default: false } }
    public var externalActionDescription: String {
        switch self {
        case .start: "start Cloak's private connection"; case .pause: "pause Cloak's private connection"
        case .toggleTor: "toggle Cloak's private connection"; case .enableCover: "turn on cover traffic"
        case .disableCover: "turn off cover traffic"; case .toggleCover: "toggle cover traffic"; default: rawValue
        }
    }
}

public enum WidgetBridge {
    public static let appGroup = "367G3Z7G3J.sh.regents.cloak"
    public static let darwinCommandNotification = "sh.regents.cloak.widgetCommand"
    private static let snapshotKey = "cloak.widget.snapshot.v1"
    private static let commandKey = "cloak.widget.command.v1"
    private static let urlTokenKey = "cloak.widget.urlToken.v1"

    private struct PendingCommand: Codable { let id: UUID; let command: WidgetCommand; let createdAt: Date }
    private static var defaults: UserDefaults { UserDefaults(suiteName: appGroup) ?? .standard }

    public static func readSnapshot() -> WidgetSnapshot {
        defaults.data(forKey: snapshotKey).flatMap { try? JSONDecoder().decode(WidgetSnapshot.self, from: $0) } ?? WidgetSnapshot()
    }

    public static func writeSnapshot(_ snapshot: WidgetSnapshot) {
        guard !Places.isDev, let data = try? JSONEncoder().encode(snapshot) else { return }
        defaults.set(data, forKey: snapshotKey)
    }

    public static func sendCommand(_ command: WidgetCommand) {
        if let data = try? JSONEncoder().encode(PendingCommand(id: UUID(), command: command, createdAt: .now)) {
            defaults.set(data, forKey: commandKey)
        }
        CFNotificationCenterPostNotification(CFNotificationCenterGetDarwinNotifyCenter(), CFNotificationName(darwinCommandNotification as CFString), nil, nil, true)
    }

    public static func takePendingCommand(maxAge: TimeInterval = 30) -> WidgetCommand? {
        guard let data = defaults.data(forKey: commandKey), let pending = try? JSONDecoder().decode(PendingCommand.self, from: data) else { return nil }
        defaults.removeObject(forKey: commandKey)
        return Date.now.timeIntervalSince(pending.createdAt) <= maxAge ? pending.command : nil
    }

    public static var urlScheme: String { Bundle.main.bundleIdentifier == "sh.regents.cloak.dev" ? "cloak-dev" : "cloak" }
    public static func ensureURLToken() { _ = urlToken() }
    private static func urlToken() -> String {
        if let s = defaults.string(forKey: urlTokenKey), s.count >= 32 { return s }
        let s = (UUID().uuidString + UUID().uuidString).replacingOccurrences(of: "-", with: "").lowercased()
        defaults.set(s, forKey: urlTokenKey); return s
    }
    public static func actionURL(for command: WidgetCommand) -> URL { URL(string: "\(urlScheme)://action/\(command.rawValue)?t=\(urlToken())")! }
    public static func hasValidToken(in url: URL) -> Bool {
        guard let exp = defaults.string(forKey: urlTokenKey), exp.count >= 32,
              let got = URLComponents(url: url, resolvingAgainstBaseURL: false)?.queryItems?.first(where: { $0.name == "t" })?.value else { return false }
        let a = Array(exp.utf8), b = Array(got.utf8); return a.count == b.count && zip(a, b).reduce(0) { $0 | ($1.0 ^ $1.1) } == 0
    }
    public static func command(from url: URL) -> WidgetCommand? {
        guard url.scheme?.lowercased() == urlScheme, url.host?.lowercased() == "action" else { return nil }
        return WidgetCommand(rawValue: url.path.trimmingCharacters(in: CharacterSet(charactersIn: "/")))
    }
}
