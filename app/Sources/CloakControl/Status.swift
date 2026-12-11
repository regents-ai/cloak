import Foundation

/// Versioned status document for `cloak status --json` and UI; never carries prompts, keys, or secrets.
public struct StatusDocument: Codable, Sendable, Equatable {
    public static let currentVersion = 1
    public var version = currentVersion
    public var release: String; public var build: String
    public var state: State; public var status: Status; public var reason: Reason?
    public var nextAction: NextAction; public var model: Model; public var check: Check?; public var detail: String

    public init(release: String, build: String, state: State, status: Status, reason: Reason?,
                nextAction: NextAction, model: Model, check: Check?, detail: String) {
        self.release = release; self.build = build; self.state = state; self.status = status; self.reason = reason
        self.nextAction = nextAction; self.model = model; self.check = check; self.detail = detail
    }

    public struct Model: Codable, Sendable, Equatable {
        public var name: String; public var label: String
        public init(name: String, label: String) { self.name = name; self.label = label }
    }

    public struct Check: Codable, Sendable, Equatable {
        public var passed: Bool; public var at: Date; public var detail: String
        public init(passed: Bool, at: Date, detail: String) { self.passed = passed; self.at = at; self.detail = detail }
    }
}

public enum State: String, Codable, Sendable, CaseIterable {
    case preparing, ready, running, paused, stopping
    case needsAttention = "needs_attention"

    public var title: String {
        switch self {
        case .preparing: "Starting"; case .ready: "Ready"; case .running: "Running"
        case .paused: "Paused"; case .stopping: "Stopping"; case .needsAttention: "Needs attention"
        }
    }
}

public enum Status: String, Codable, Sendable, CaseIterable {
    case unsupportedHardware = "unsupported_hardware", checking, ready, running, paused, failed
}

public enum Reason: String, Codable, Sendable, CaseIterable {
    case unsupportedHardware = "unsupported_hardware"
    case partMissing = "part_missing", partChanged = "part_changed"
    case modelMissing = "model_missing", modelChanged = "model_changed", modelUnreadable = "model_unreadable"
    case torUnavailable = "tor_unavailable", torStopped = "tor_stopped"
    case workerUnavailable = "worker_unavailable", workerStopped = "worker_stopped"
    case guestFailed = "guest_failed", checkFailed = "check_failed"

    public var title: String {
        switch self {
        case .unsupportedHardware: "This Mac isn't supported."
        case .partMissing: "Part of Cloak is missing."
        case .partChanged: "Part of Cloak has changed."
        case .modelMissing: "The model isn't installed."
        case .modelChanged: "The model has changed."
        case .modelUnreadable: "Cloak can't open this model."
        case .torUnavailable: "Couldn't connect to Tor."
        case .torStopped: "Tor stopped."
        case .workerUnavailable: "The model couldn't load."
        case .workerStopped: "The model stopped."
        case .guestFailed: "The workspace stopped."
        case .checkFailed: "The startup check failed."
        }
    }

    public var remedy: String {
        switch self {
        case .unsupportedHardware: "It likely lacks Apple silicon or enough memory for the model. Use a Mac with Apple silicon and more memory."
        case .partMissing: "A file Cloak needs may have been moved or deleted. Reinstall Cloak."
        case .partChanged: "A file Cloak needs may have been edited or replaced. Reinstall Cloak."
        case .modelMissing: "Its download may not have finished. Download the model, then start again."
        case .modelChanged: "A file in its folder may have been added or edited. Delete the model's folder, download it again, then start again."
        case .modelUnreadable: "This version of Cloak may not support it. Choose another model, or update Cloak."
        case .torUnavailable: "The internet may be down, or this network may block Tor. Check your connection, then start again."
        case .torStopped: "It may have quit unexpectedly, or been closed by another app. Start again."
        case .workerUnavailable: "Other apps may be using the memory it needs. Quit some, then start again."
        case .workerStopped: "It may have run out of memory. Quit some apps, then start again."
        case .guestFailed: "This Mac may be short of memory, or Keychain couldn't unlock Cloak's Anon Inference wallet. Quit some apps or unlock Keychain, then start again."
        case .checkFailed: "The Mac may have been too busy to finish it in time. Start again."
        }
    }
}

public enum NextAction: String, Codable, Sendable, CaseIterable { case start, pause, wait, none }
