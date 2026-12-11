import Foundation
import Observation

struct IMDSnapshot {
    let page: IMDPage
    let received: Date
    let previous: String?

    var asOf: Date { min(received, page.observed ?? received) }
    func stale(at now: Date) -> Bool { now.timeIntervalSince(asOf) >= 60 }

    // Only fixed vocabulary and counts cross into Chat. No remote brief, link, name or address.
    func draft(stale: Bool) -> String {
        let change = previous.map { " Previously, \($0)." } ?? ""
        return """
        Explain this \(stale ? "stale" : "public") IMD snapshot from \(asOf.ISO8601Format()).
        \(page.summary).\(change)\(page.context)
        Separate observed progress from unknowns. Suggest the next read-only check. Do not run tools or infer ownership, local runtime access, payment or settlement.
        """
    }
}

extension IMDPage {
    var context: String {
        switch self {
        case .worker(_, let status):
            let eligibility = status?.contract.map { $0.qualifies ? "eligible" : "ineligible" } ?? "unknown"
            return " Reported contract eligibility is \(eligibility). Runtime sign-in is unknown."
        case .job(let job, let result, _):
            let checks = job.nodes?.compactMap(\.verdict) ?? []
            let structural = checks.filter { $0.evaluation == "structural" }.count
            let files = result.map { String($0.files.count) } ?? "unknown"
            return " IMD lists \(checks.count) \(checks.count == 1 ? "verdict" : "verdicts"), \(structural) structural. File count is \(files)."
        default: return ""
        }
    }

    var summary: String {
        switch self {
        case .workers(let health, _, _):
            return "Swarm · \(health.agentsOnline.formatted()) online · \(health.workingNow.formatted()) working"
        case .wallet(let seats):
            let devices = seats.compactMap(\.device)
            let online = devices.filter(\.online).count
            let total = "\(seats.count.formatted()) \(seats.count == 1 ? "seat" : "seats")"
            let offline = (devices.count - online).formatted()
            let unpaired = (seats.count - devices.count).formatted()
            return "Public wallet · \(total) · \(online.formatted()) online · \(offline) offline · \(unpaired) without a device"
        case .worker(_, let status):
            guard let status else { return "Worker status unknown" }
            let intake = status.intake.flatMap { $0 == status.state ? nil : " · \($0)" } ?? ""
            return "\(status.state) · \(status.standing.working.formatted()) running\(intake)"
        case .activity(let jobs):
            return "\(jobs.count) recent \(jobs.count == 1 ? "job" : "jobs") · \(jobs.filter { $0.state == "blocked" }.count) blocked"
        case .job(let job, let result, let records):
            let steps = job.nodes ?? []
            let accepted = steps.filter { $0.state == "accepted" }.count
            let output = result.map { $0.complete ? "Result complete" : "Result incomplete" } ?? "Result unknown"
            let chain = records.map { list in
                if list.records.isEmpty { return "No individual record" }
                let states = Set(list.records.map { imdStatus($0.status).lowercased() })
                return "Chain record \(states.sorted().joined(separator: ", "))"
            } ?? "Chain status unknown"
            let progress = steps.isEmpty ? "No steps listed" : "\(accepted.formatted())/\(steps.count.formatted()) \(steps.count == 1 ? "step" : "steps") accepted"
            let delivery = result?.delivery?.status ?? "Delivery unknown"
            return "\(imdStatus(job.state)) · \(progress) · \(output) · \(delivery) · \(chain)"
        case .goal(let goal):
            let items = goal.items
            let progress = items.total == 0 ? "No items listed" : "\(items.accepted.formatted())/\(items.total.formatted()) \(items.total == 1 ? "item" : "items") accepted"
            return "\(imdStatus(goal.state)) · \(progress) · \(items.running.formatted()) running · \(items.failed.formatted()) failed · \(items.waiting.formatted()) waiting"
        }
    }
}

func imdStatus(_ raw: String) -> String {
    switch raw {
    case "queued", "executing", "working", "running", "waiting", "pending", "submitted", "sent",
         "confirmed", "completed", "accepted", "failed", "rejected", "cancelled", "blocked":
        raw.capitalized
    default: "Unknown"
    }
}

@MainActor @Observable
final class IMDStore {
    private(set) var path: [IMDRoute] = [.workers]
    private var snapshots: [IMDRoute: IMDSnapshot] = [:]
    private var failures: [IMDRoute: String] = [:]
    private var protocolFailure: String?
    private(set) var version: IMDVersion?
    private(set) var capabilities: IMDCapabilities?
    private(set) var retryAfter: Date?
    private(set) var request: Task<Void, Never>?
    private let configuration: URLSessionConfiguration
    private var session: URLSession?

    init(configuration: URLSessionConfiguration = .ephemeral) {
        self.configuration = configuration
    }

    var route: IMDRoute { path.last ?? .workers }
    var snapshot: IMDSnapshot? { snapshots[route] }
    var failure: String? { protocolFailure ?? failures[route] }
    var loading: Bool { request != nil }
    var available: Bool { session != nil }
    func canRead(at now: Date) -> Bool { available && (retryAfter ?? .distantPast) <= now }
    func canInspect(at now: Date) -> Bool { canRead(at: now) && protocolFailure == nil }

    func connect(_ connection: IMDConnection) {
        cancel()
        session?.invalidateAndCancel()
        session = connection.session(configuration)
        if available && snapshot == nil && failure == nil && path.count == 1 { refresh() }
    }

    func show(_ next: IMDRoute) {
        cancel()
        if next == .workers || next == .activity {
            path = [next]
        } else if let index = path.firstIndex(of: next) {
            path = Array(path.prefix(through: index))
        } else {
            path.append(next)
        }
        // Keep the two lists and the current navigation path in memory.
        snapshots = snapshots.filter { $0.key == .workers || $0.key == .activity || path.contains($0.key) }
        failures = failures.filter { snapshots[$0.key] != nil }
        if snapshot == nil { refresh() }
    }

    func back() {
        if let parent = path.dropLast().last { show(parent) }
    }

    func cancel() {
        if let request {
            request.cancel()
            self.request = nil
            failures[route] = "Refresh cancelled."
        }
    }

    func refresh() {
        guard let session, !loading, canRead(at: .now) else { return }
        retryAfter = nil
        let client = IMDClient(session: session), target = route
        request = Task {
            defer { if !Task.isCancelled { request = nil } }
            do {
                let server = try await client.version()
                try Task.checkCancellation()
                protocolFailure = nil
                version = server
                capabilities = nil
                async let discovery = client.capabilities()
                let page = try await client.page(target)
                let received = Date.now
                let actions = try await discovery
                try Task.checkCancellation()
                let previous = snapshots[target]?.page.summary
                snapshots[target] = IMDSnapshot(page: page, received: received, previous: previous == page.summary ? nil : previous)
                failures[target] = nil
                capabilities = actions
            } catch {
                if Task.isCancelled { return }
                switch error {
                case IMDReadError.unsupported(let number):
                    version = nil
                    capabilities = nil
                    protocolFailure = "IMD advertises protocol \(number). Cloak reads protocol 1 only."
                case IMDReadError.limited(let date):
                    retryAfter = date
                    failures[target] = "IMD paused reads. Retry for a fresh snapshot."
                case IMDReadError.missing: failures[target] = "IMD couldn’t find this public record."
                case IMDReadError.http(let code): failures[target] = "IMD returned HTTP \(code). Try again later."
                case is DecodingError, IMDReadError.changed: failures[target] = "IMD returned an incomplete or incompatible record."
                default: failures[target] = "Can’t reach IMD. Check the connection and retry."
                }
            }
        }
    }
}
