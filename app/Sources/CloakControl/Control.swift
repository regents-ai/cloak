import Foundation

/// Control channel messages: one JSON line per request/response; commands only, never task text (INS03).
public enum Command: String, Codable, Sendable, CaseIterable {
    case status, start, pause, resume, stop, verify, doctor
}

public struct Request: Codable, Sendable, Equatable {
    public var version = StatusDocument.currentVersion
    public var command: Command
    public init(_ command: Command) { self.command = command }
}

public struct Response: Codable, Sendable, Equatable {
    public var version = StatusDocument.currentVersion
    public var refusal: Refusal?
    public var status: StatusDocument
    public var findings: [Finding]?
    public init(refusal: Refusal?, status: StatusDocument, findings: [Finding]? = nil) {
        self.refusal = refusal; self.status = status; self.findings = findings
    }
}

public enum Refusal: String, Codable, Sendable, CaseIterable {
    case busy
    case notPaused = "not_paused"
    case localOnly = "local_only"

    public var title: String {
        switch self {
        case .busy: "Cloak is busy. Try again in a moment."
        case .notPaused: "Cloak isn't paused."
        case .localOnly: "Cloak is set to Local only. Choose another profile in Settings → General → Connections to start."
        }
    }
}

public struct Finding: Codable, Sendable, Equatable {
    public var name: String
    public var passed: Bool
    public var detail: String
    public init(name: String, passed: Bool, detail: String) {
        self.name = name; self.passed = passed; self.detail = detail
    }
}

public enum ControlCoding {
    public static func encoder() -> JSONEncoder {
        let e = JSONEncoder()
        e.keyEncodingStrategy = .convertToSnakeCase
        e.dateEncodingStrategy = .iso8601
        e.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        return e
    }
    public static func decoder() -> JSONDecoder {
        let d = JSONDecoder()
        d.keyDecodingStrategy = .convertFromSnakeCase
        d.dateDecodingStrategy = .iso8601
        return d
    }
}
