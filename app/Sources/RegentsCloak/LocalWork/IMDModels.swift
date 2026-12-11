import Foundation

enum IMDRoute: Hashable {
    case workers, wallet(String), worker(UInt64), activity, job(UUID), goal(UUID)

    var title: String {
        switch self {
        case .workers: "Workers"
        case .wallet: "Watched wallet"
        case .worker(let seat): "Seat #\(seat)"
        case .activity: "Activity"
        case .job: "Job"
        case .goal: "Goal"
        }
    }

    static func lookup(_ input: String, workers: Bool) -> Self? {
        let value = input.trimmingCharacters(in: .whitespacesAndNewlines)
        if workers {
            if value.utf8.count == 42, value.hasPrefix("0x"), value.dropFirst(2).allSatisfy({ $0.isASCII && $0.isHexDigit }) {
                return .wallet(value.lowercased())
            }
            let number = value.hasPrefix("#") ? String(value.dropFirst()) : value
            return UInt64(number).map(Self.worker)
        }
        if let id = UUID(uuidString: value) { return .job(id) }
        // Rebuild the API path from a UUID. Never fetch a pasted URL or pass through its query.
        for kind in ["jobs", "goals"] {
            let prefix = "https://explorer.imd.fun/\(kind)/"
            if value.hasPrefix(prefix), let id = UUID(uuidString: String(value.dropFirst(prefix.count))) {
                return kind == "jobs" ? .job(id) : .goal(id)
            }
        }
        return nil
    }
}

// Public IMD protocol 1. The paid discovery document describes actions, not read access.
struct IMDVersion: Decodable, Sendable {
    let protocolVersion: Int
    let commit: String?
}

struct IMDCapabilities: Decodable, Sendable {
    struct Action: Decodable { let action, version: String }
    let actions: [Action]

    var summary: String {
        let known = ["job.open": "job-1", "job.continue": "job-1", "goal.start": "goal-start-1"]
        let matched = known.filter { name, version in
            actions.filter { $0.action == name }.map(\.version) == [version]
        }
        return matched.count == known.count ? "Jobs v1 · Goals v1" : "Missing or changed job or goal version"
    }
}

struct IMDSwarm: Decodable, Sendable {
    struct Health: Decodable { let reachable: Bool; let agentsOnline, workingNow: Int }
    struct Seat: Decodable, Identifiable {
        let tokenId: UInt64
        let working: Bool
        let accepted, pending: Int
        let last: String?
        var id: UInt64 { tokenId }
    }
    let at: Int64
    let health: Health
    let seats: [String: Seat]
}

struct IMDWallet: Decodable, Sendable {
    struct Seat: Decodable {
        struct Device: Decodable { let online: Bool }
        let tokenId: String
        let device: Device?
    }
    let tokens: [Seat]
}

struct IMDSeat: Decodable, Sendable {
    struct Work: Decodable {
        let jobId: UUID?
        let objective, status, submittedAt: String?
    }
    let tokenId: String
    let agentId: String?
    let accepted, rejected, failed, pending: Int
    let work: [Work]
}

struct IMDStanding: Decodable, Sendable {
    struct Enrollment: Decodable { let status, tokenId: String }
    struct Presence: Decodable {
        struct Runtime: Decodable {
            struct Model: Decodable { let model: String }
            let id: String
            let premiumModel: Model?
        }
        let connected, stale: Bool
        let acceptingWork: Bool?
        let daemonVersion, lastHeartbeatAt: String?
        let runtimes: [Runtime]?
    }
    struct Dispatch: Decodable {
        struct Assignment: Decodable { let jobId: UUID; let objective: String? }
        let working: Int
        let pausedUntil, pausedByOwnerAt: String?
        let running: [Assignment]
    }
    struct Contract: Decodable { let qualifies: Bool }
    let tokenId, at: String
    let enrollment: Enrollment?
    let presence: Presence?
    let standing: Dispatch
    let contract: Contract?

    private enum Pause: String { case owner = "Owner paused", network = "Network paused", unknown = "Pause unknown" }

    private var pause: Pause? {
        if standing.pausedByOwnerAt != nil { return .owner }
        if let until = standing.pausedUntil {
            guard let expiry = imdDate(until), let observed = imdDate(at) else { return .unknown }
            if expiry > observed { return .network }
        }
        return nil
    }

    var intake: String? {
        if let pause { return pause.rawValue }
        guard let presence, presence.connected, !presence.stale, let accepts = presence.acceptingWork else { return nil }
        return accepts ? "Accepting work" : "Declining work"
    }

    var state: String {
        guard let presence else { return "Unknown" }
        if presence.stale { return "Stale heartbeat" }
        if !presence.connected { return "Offline" }
        if standing.working > 0 {
            return pause == .owner || pause == .network ? "Finishing work" : "Working"
        }
        if pause == nil, presence.acceptingWork == true, enrollment?.status != "active" { return "Connected" }
        if let intake { return intake }
        return "Connected"
    }
}

struct IMDJobs: Decodable, Sendable { let jobs: [IMDJob] }

struct IMDJob: Decodable, Identifiable, Sendable {
    struct Step: Decodable {
        struct Seat: Decodable { let tokenId: String }
        struct Verdict: Decodable { let status: String; let evaluation: String? }
        let key, state: String
        let seat: Seat?
        let verdict: Verdict?
    }
    let id: UUID
    let state, objective, updatedAt: String
    let template, blockedReason: String?
    let nodes: [Step]?
}

struct IMDGoal: Decodable, Sendable {
    struct Items: Decodable { let total, accepted, running, failed, waiting: Int }
    let jobId: UUID
    let objective, state: String
    let items: Items
}

struct IMDResult: Decodable, Sendable {
    struct File: Decodable { let name, hash: String; let bytes: Int }
    struct Delivery: Decodable {
        let requested: Bool
        let deliveredAt, failure: String?

        var status: String {
            if failure != nil { return "Delivery failed" }
            if deliveredAt.flatMap(imdDate) != nil { return "Delivered" }
            return requested ? "Delivery requested" : "No delivery requested"
        }
    }
    let jobId: UUID
    let state: String
    let complete: Bool
    let files: [File]
    let delivery: Delivery?
}

struct IMDRecords: Decodable, Sendable {
    struct Record: Decodable { let chainId: UInt64; let status: String; let txHash: String? }
    let records: [Record]
}

func imdDate(_ value: String) -> Date? {
    (try? Date(value, strategy: Date.ISO8601FormatStyle(includingFractionalSeconds: true)))
        ?? (try? Date(value, strategy: .iso8601))
}
